// SPDX-License-Identifier: CC0-1.0

//! What the zone's name servers answer where the answer depends on the health of what a record
//! set REFERENCES rather than on the record set itself, and where it depends on a draw.
//!
//! Two rules are pinned here, each over a table that spans what it generalises over:
//!
//! 1. An alias record set that evaluates its target's health INHERITS that target's health:
//!    "when `EvaluateTargetHealth` is `true`, an alias resource record set inherits the health of
//!    the referenced Amazon Web Services resource, such as an ELB load balancer or another
//!    resource record set in the hosted zone", and while the referenced resource is unhealthy
//!    "Route 53 routes queries to other available resources that are healthy, if any"
//!    (`AliasTarget$EvaluateTargetHealth`). So such an alias is answered only while the records
//!    it targets are ones Route 53 may answer with — one healthy record of the target is enough,
//!    which is the "record or a group of records" the same documentation describes — the name
//!    falls to the healthy siblings beside the alias when there are any, and the alias that
//!    evaluates NOTHING is answered whatever its target's health is.
//! 2. A multivalue answer group answers with "up to eight healthy records; if you have eight or
//!    fewer healthy records, Route 53 responds to all DNS queries with all the healthy records",
//!    and "if you have more than eight healthy records, Route 53 responds to different DNS
//!    resolvers with different combinations of healthy records"
//!    (`ResourceRecordSet$MultiValueAnswer`) — so a group larger than eight serves every one of
//!    its members over enough queries rather than a fixed eight of them.
//!
//! Every status below is fixed by the health check's own configuration rather than by waiting for
//! a probe (the sibling failover suite's `fixed_status_check`), so each row is decided and not
//! timed; the draw of rule 2 is polled for the condition it must reach and never for a duration.

use std::collections::BTreeSet;

use smithy_server_runtime::MultiServiceRouter;

use simple_dns::{QTYPE, RCODE, TYPE};

use crate::dnssec_wire_answers::{asked, delegated_zone, name_servers, Answered, Edns};
use crate::failover_health_answers::fixed_status_check;
use crate::hosted_zone_records::{call, change_batch_body, Reply};
use crate::key_signing_keys::emulator_with_store;

/// The zone every table below answers inside.
const ZONE: &str = "alias-health.example.com";

/// The TTL every non-alias record set below is written with.
const RECORD_TTL: i64 = 1;

/// The type code of the `SOA` record a NODATA answer carries in its authority section (RFC 2308
/// §2.2), which is what says the withheld answer is the zone's own.
const SOA_TYPE_CODE: u16 = 6;

/// One record set carrying its own record data, as the members a `<Change>` carries for it.
///
/// Written here rather than taken from the sibling change builder, which carries no
/// `HealthCheckId`: the target of an alias that inherits health is exactly a record set that
/// names one. The members appear in the order the model declares them.
fn record_change(
    name: &str,
    set_identifier: Option<&str>,
    routing: &str,
    value: &str,
    health_check_id: Option<&str>,
) -> String {
    acted_record_change(
        "UPSERT",
        name,
        set_identifier,
        routing,
        value,
        health_check_id,
    )
}

/// The same record set under a chosen `action`, which is how a target is taken AWAY again.
fn acted_record_change(
    action: &str,
    name: &str,
    set_identifier: Option<&str>,
    routing: &str,
    value: &str,
    health_check_id: Option<&str>,
) -> String {
    let identifier = set_identifier
        .map_or_else(String::new, |id| format!("<SetIdentifier>{id}</SetIdentifier>"));
    let health_check = health_check_id.map_or_else(String::new, |id| {
        format!("<HealthCheckId>{id}</HealthCheckId>")
    });
    format!(
        "<Change><Action>{action}</Action><ResourceRecordSet><Name>{name}</Name><Type>A</Type>\
         {identifier}{routing}<TTL>{RECORD_TTL}</TTL>\
         <ResourceRecords><ResourceRecord><Value>{value}</Value></ResourceRecord>\
         </ResourceRecords>{health_check}</ResourceRecordSet></Change>"
    )
}

/// One ALIAS record set, as the members a `<Change>` carries for it: the target it points at and
/// whether it evaluates that target's health.
fn alias_change(
    name: &str,
    set_identifier: Option<&str>,
    routing: &str,
    hosted_zone_id: &str,
    dns_name: &str,
    evaluate_target_health: bool,
) -> String {
    let identifier = set_identifier
        .map_or_else(String::new, |id| format!("<SetIdentifier>{id}</SetIdentifier>"));
    format!(
        "<Change><Action>UPSERT</Action><ResourceRecordSet><Name>{name}</Name><Type>A</Type>\
         {identifier}{routing}<AliasTarget><HostedZoneId>{hosted_zone_id}</HostedZoneId>\
         <DNSName>{dns_name}</DNSName>\
         <EvaluateTargetHealth>{evaluate_target_health}</EvaluateTargetHealth></AliasTarget>\
         </ResourceRecordSet></Change>"
    )
}

/// Submit already-rendered `<Change>` elements as one batch and require the batch to land.
async fn submit(router: &MultiServiceRouter, case: &str, zone_id: &str, changes: &str) -> Reply {
    let reply = call(
        router,
        "POST",
        &format!("/2013-04-01/hostedzone/{zone_id}/rrset"),
        &change_batch_body(changes, None),
    )
    .await;
    assert_eq!(
        reply.status, 200,
        "case {case:?}: the change batch must be accepted, got {} with body {}",
        reply.status, reply.body
    );
    reply
}

/// Ask the name server published under `host` about `name` for `A`, the way a client following
/// the zone's delegation does, and require an authoritative `NOERROR` reply.
fn answered(
    plane: &service_common::authoritative_dns::AuthoritativeDnsPlane,
    case: &str,
    host: &str,
    name: &str,
) -> Answered {
    let answered = asked(plane, case, host, name, QTYPE::TYPE(TYPE::A), Edns::None);
    assert_eq!(
        answered.code,
        RCODE::NoError,
        "case {case:?}: expected NOERROR, got {answered:?}"
    );
    assert!(
        answered.authoritative,
        "case {case:?}: the zone's own name server answers with authority, got {answered:?}"
    );
    answered
}

/// What one row of the alias table expects the aliased name to be answered with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Expected {
    /// The alias is answered, with this value.
    Value(&'static str),
    /// The alias is WITHHELD: no record at all, which is the NODATA answer the zone states with
    /// its own `SOA` in the authority section.
    Withheld,
}

/// The address the healthy target of every row answers with (RFC 5737's documentation range).
const HEALTHY_TARGET: &str = "203.0.113.10";

/// The address its unhealthy target answers with.
const UNHEALTHY_TARGET: &str = "203.0.113.11";

/// The address a healthy sibling BESIDE an alias answers with.
const SIBLING: &str = "203.0.113.12";

/// RULE 1: an alias that evaluates its target's health is answered only while the records it
/// targets are ones Route 53 may answer with; an alias that evaluates nothing is answered
/// whatever its target's health is.
///
/// The rows span what the rule generalises over: whether the alias evaluates the target's health
/// at all, the target's own health (a check that is healthy, a check that is unhealthy, no check),
/// how many records the target is (one, a group with one healthy member, a group with none), a
/// CHAIN of aliases that each evaluate health, a target the zone no longer holds, and a target
/// outside the hosted zones this service holds.
#[tokio::test]
async fn an_alias_inherits_the_health_of_what_it_targets() {
    let (router, engine) = emulator_with_store();
    let (zone_id, hosts) = delegated_zone(&router, ZONE, "alias-health-targets").await;
    let healthy = fixed_status_check(&router, "alias-health-healthy", true).await;
    let unhealthy = fixed_status_check(&router, "alias-health-unhealthy", false).await;
    let plane = name_servers(&engine);

    // The targets every row below aliases, each written once at a name of its own.
    let targets = format!(
        "{}{}{}{}{}{}",
        record_change(
            &format!("healthy-target.{ZONE}"),
            None,
            "",
            HEALTHY_TARGET,
            Some(&healthy)
        ),
        record_change(
            &format!("unhealthy-target.{ZONE}"),
            None,
            "",
            UNHEALTHY_TARGET,
            Some(&unhealthy)
        ),
        record_change(
            &format!("unchecked-target.{ZONE}"),
            None,
            "",
            HEALTHY_TARGET,
            None
        ),
        // A target that is a GROUP: one member healthy, one not.
        record_change(
            &format!("mixed-target.{ZONE}"),
            Some("up"),
            "<Weight>10</Weight>",
            HEALTHY_TARGET,
            Some(&healthy)
        ),
        record_change(
            &format!("mixed-target.{ZONE}"),
            Some("down"),
            "<Weight>10</Weight>",
            UNHEALTHY_TARGET,
            Some(&unhealthy)
        ),
        // A target group with no healthy member at all.
        record_change(
            &format!("down-target.{ZONE}"),
            Some("down"),
            "<Weight>10</Weight>",
            UNHEALTHY_TARGET,
            Some(&unhealthy)
        ),
    );
    // A target that will be TAKEN AWAY once an alias over it has been written, so the alias is
    // left referencing a resource the zone no longer holds.
    let departing = record_change(
        &format!("departing-target.{ZONE}"),
        None,
        "",
        HEALTHY_TARGET,
        None,
    );
    let targets = format!("{targets}{departing}");
    submit(&router, "the targets", &zone_id, &targets).await;

    // (case, the alias's name, the target it points at, whether it evaluates the target's
    //  health, what the aliased name must be answered with)
    let rows: &[(&str, &str, &str, bool, Expected)] = &[
        (
            "an alias that evaluates nothing, over an unhealthy target",
            "plain",
            "unhealthy-target",
            false,
            Expected::Value(UNHEALTHY_TARGET),
        ),
        (
            "an alias that evaluates a healthy target",
            "up",
            "healthy-target",
            true,
            Expected::Value(HEALTHY_TARGET),
        ),
        (
            "an alias that evaluates an unhealthy target",
            "down",
            "unhealthy-target",
            true,
            Expected::Withheld,
        ),
        (
            "an alias that evaluates a target naming no health check",
            "unchecked",
            "unchecked-target",
            true,
            Expected::Value(HEALTHY_TARGET),
        ),
        (
            "an alias that evaluates a target group with one healthy member",
            "mixed",
            "mixed-target",
            true,
            Expected::Value(HEALTHY_TARGET),
        ),
        (
            "an alias that evaluates a target group with no healthy member",
            "all-down",
            "down-target",
            true,
            Expected::Withheld,
        ),
        (
            "an alias that evaluates a target that is still there",
            "departing",
            "departing-target",
            true,
            Expected::Value(HEALTHY_TARGET),
        ),
    ];
    for (case, label, target, evaluate, expected) in rows.iter().copied() {
        let name = format!("{label}.{ZONE}");
        let change = alias_change(
            &name,
            None,
            "",
            &zone_id,
            &format!("{target}.{ZONE}"),
            evaluate,
        );
        submit(&router, case, &zone_id, &change).await;
        for host in &hosts {
            let case = format!("{case}, asked of {host}");
            assert_answer(&plane, &case, host, &name, expected);
        }
    }

    // A CHAIN: an alias that evaluates the health of an alias that evaluates an unhealthy
    // target inherits the same unhealth, and one over the healthy target inherits health.
    for (case, label, target, expected) in [
        (
            "an alias over an alias that evaluates an unhealthy target",
            "chain-down",
            "down",
            Expected::Withheld,
        ),
        (
            "an alias over an alias that evaluates a healthy target",
            "chain-up",
            "up",
            Expected::Value(HEALTHY_TARGET),
        ),
    ] {
        let name = format!("{label}.{ZONE}");
        let change = alias_change(
            &name,
            None,
            "",
            &zone_id,
            &format!("{target}.{ZONE}"),
            true,
        );
        submit(&router, case, &zone_id, &change).await;
        for host in &hosts {
            let case = format!("{case}, asked of {host}");
            assert_answer(&plane, &case, host, &name, expected);
        }
    }

    // The resource an alias references can also STOP being there: the target record set above
    // is deleted, and the alias that inherits its health is then answered with nothing — the
    // reference stands for no resource that could be healthy.
    submit(
        &router,
        "taking the target away",
        &zone_id,
        &acted_record_change(
            "DELETE",
            &format!("departing-target.{ZONE}"),
            None,
            "",
            HEALTHY_TARGET,
            None,
        ),
    )
    .await;
    for host in &hosts {
        let case = format!("an alias whose target the zone no longer holds, asked of {host}");
        assert_answer(
            &plane,
            &case,
            host,
            &format!("departing.{ZONE}"),
            Expected::Withheld,
        );
    }

    // A target in NO hosted zone this service holds is a resource whose health nothing here
    // assesses — there is no record set behind it to read a status off — so evaluating that
    // health withholds nothing: the same alias answers the same way whether it evaluates the
    // target's health or not.
    for (label, evaluate) in [("outside-evaluating", true), ("outside-plain", false)] {
        let name = format!("{label}.{ZONE}");
        let case = format!("an alias to a resource outside these zones, evaluating {evaluate}");
        submit(
            &router,
            &case,
            &zone_id,
            &alias_change(
                &name,
                None,
                "",
                "Z2FDTNDATAQYW2",
                "d111abcdef8.cloudfront.net",
                evaluate,
            ),
        )
        .await;
    }
    for host in &hosts {
        let case = format!("an alias to a resource outside these zones, asked of {host}");
        let read = |label: &str| {
            let reply = answered(&plane, &case, host, &format!("{label}.{ZONE}"));
            (
                reply.addresses(),
                reply.answers.len(),
                reply
                    .authority
                    .iter()
                    .any(|(_name, type_code)| *type_code == SOA_TYPE_CODE),
            )
        };
        let evaluating = read("outside-evaluating");
        let plain = read("outside-plain");
        assert_eq!(
            evaluating, plain,
            "case {case:?}: evaluating the health of a target nothing here assesses must change \
             nothing, got {evaluating:?} against {plain:?}"
        );
    }
}

/// Assert one row's outcome: the value the aliased name is answered with, or the NODATA answer a
/// withheld alias leaves — no record, under `NOERROR`, with the zone's own `SOA` in the authority
/// section.
fn assert_answer(
    plane: &service_common::authoritative_dns::AuthoritativeDnsPlane,
    case: &str,
    host: &str,
    name: &str,
    expected: Expected,
) {
    let reply = answered(plane, case, host, name);
    match expected {
        Expected::Value(value) => assert_eq!(
            reply.addresses(),
            vec![value.to_string()],
            "case {case:?}: expected the alias to answer with {value}, got {reply:?}"
        ),
        Expected::Withheld => {
            assert!(
                reply.answers.is_empty(),
                "case {case:?}: the alias answer must be withheld, got {reply:?}"
            );
            assert!(
                reply
                    .authority
                    .iter()
                    .any(|(_name, type_code)| *type_code == SOA_TYPE_CODE),
                "case {case:?}: a withheld answer carries the zone's own SOA, got {reply:?}"
            );
        }
    }
}

/// RULE 1, over a FAILOVER group: an alias whose target is unhealthy is no candidate, so the
/// name is answered from the other resource at it — "Route 53 routes queries to other available
/// resources that are healthy, if any".
#[tokio::test]
async fn an_unhealthy_alias_target_fails_the_group_over_to_its_sibling() {
    let (router, engine) = emulator_with_store();
    let (zone_id, hosts) = delegated_zone(&router, ZONE, "alias-health-failover").await;
    let unhealthy = fixed_status_check(&router, "alias-failover-unhealthy", false).await;
    let plane = name_servers(&engine);

    let target = format!("failover-target.{ZONE}");
    submit(
        &router,
        "the unhealthy target",
        &zone_id,
        &record_change(&target, None, "", UNHEALTHY_TARGET, Some(&unhealthy)),
    )
    .await;
    let name = format!("failover-alias.{ZONE}");
    let group = format!(
        "{}{}",
        alias_change(
            &name,
            Some("p"),
            "<Failover>PRIMARY</Failover>",
            &zone_id,
            &target,
            true
        ),
        record_change(
            &name,
            Some("s"),
            "<Failover>SECONDARY</Failover>",
            SIBLING,
            None
        ),
    );
    submit(&router, "the failover group", &zone_id, &group).await;
    for host in &hosts {
        let case = format!("a primary alias over an unhealthy target, asked of {host}");
        let reply = answered(&plane, &case, host, &name);
        assert_eq!(
            reply.addresses(),
            vec![SIBLING.to_string()],
            "case {case:?}: expected the healthy secondary {SIBLING}, got {reply:?}"
        );
    }
}

/// How many members of the weighted group below reference the UNHEALTHY target: several, so the
/// one reading of that target's health stands for all of them.
const ALIAS_MEMBERS_OVER_ONE_TARGET: usize = 4;

/// RULE 1, over a group whose members are ALL aliases: the health of a referenced group is the
/// same for every member that references it, so the members over the unhealthy target are no
/// candidates and the one over the healthy target is what the name answers with, on every query.
#[tokio::test]
async fn a_group_of_aliases_answers_from_the_member_whose_target_is_healthy() {
    let (router, engine) = emulator_with_store();
    let (zone_id, hosts) = delegated_zone(&router, ZONE, "alias-health-group").await;
    let healthy = fixed_status_check(&router, "alias-group-healthy", true).await;
    let unhealthy = fixed_status_check(&router, "alias-group-unhealthy", false).await;
    let plane = name_servers(&engine);

    let up = format!("group-up.{ZONE}");
    let down = format!("group-down.{ZONE}");
    submit(
        &router,
        "the two targets",
        &zone_id,
        &format!(
            "{}{}",
            record_change(&up, None, "", HEALTHY_TARGET, Some(&healthy)),
            record_change(&down, None, "", UNHEALTHY_TARGET, Some(&unhealthy)),
        ),
    )
    .await;
    let name = format!("alias-group.{ZONE}");
    let mut group = alias_change(
        &name,
        Some("up"),
        "<Weight>10</Weight>",
        &zone_id,
        &up,
        true,
    );
    for member in 0..ALIAS_MEMBERS_OVER_ONE_TARGET {
        group.push_str(&alias_change(
            &name,
            Some(&format!("down{member}")),
            "<Weight>10</Weight>",
            &zone_id,
            &down,
            true,
        ));
    }
    submit(&router, "the weighted group of aliases", &zone_id, &group).await;
    // Weighted routing draws per query, so the group is asked repeatedly: whichever member the
    // draw would fall to, only the one over the healthy target is a candidate at all.
    for host in &hosts {
        for attempt in 0..ALIAS_MEMBERS_OVER_ONE_TARGET * 4 {
            let case =
                format!("a weighted group of aliases, asked of {host}, query {attempt}");
            let reply = answered(&plane, &case, host, &name);
            assert_eq!(
                reply.addresses(),
                vec![HEALTHY_TARGET.to_string()],
                "case {case:?}: expected only the member over the healthy target \
                 {HEALTHY_TARGET}, got {reply:?}"
            );
        }
    }
}

/// How many values the multivalue group below holds: more than the eight one answer carries, so
/// the combination drawn per query is observable.
const MULTIVALUE_MEMBERS: usize = 10;

/// The most values one multivalue answer carries
/// (`ResourceRecordSet$MultiValueAnswer`: "up to eight healthy records").
const MULTIVALUE_BOUND: usize = 8;

/// How many queries the draw is given to reach every member of the group. Far above what it
/// needs — a member is left out of one answer with chance 2 in 10, so twenty queries already
/// make a member missed from all of them vanishingly unlikely — and a bound rather than a wait:
/// nothing here sleeps or reads a clock.
const DRAW_ATTEMPTS: usize = 200;

/// RULE 2: a multivalue answer group of eight or fewer answers with all of its members on every
/// query, and a LARGER group answers with a combination of eight drawn per query, so every member
/// is served over enough queries rather than a fixed eight.
///
/// The rows of the first half span the group sizes around the documented bound; the second half
/// is the invariant the bound implies for a larger group — the union of what repeated queries
/// observe is the whole group, and no single answer is.
#[tokio::test]
async fn a_multivalue_group_larger_than_eight_answers_with_a_drawn_combination() {
    let (router, engine) = emulator_with_store();
    let (zone_id, hosts) = delegated_zone(&router, ZONE, "alias-health-multivalue").await;
    let plane = name_servers(&engine);

    for size in [1usize, 7, 8, 9, MULTIVALUE_MEMBERS] {
        let name = format!("multi{size}.{ZONE}");
        let batch: String = (0..size)
            .map(|member| {
                record_change(
                    &name,
                    Some(&format!("m{member:02}")),
                    "<MultiValueAnswer>true</MultiValueAnswer>",
                    &member_value(member),
                    None,
                )
            })
            .collect();
        let case = format!("a multivalue group of {size}");
        submit(&router, &case, &zone_id, &batch).await;
        let configured: BTreeSet<String> = (0..size).map(member_value).collect();
        let mut union: BTreeSet<String> = BTreeSet::new();
        let host = hosts.first().expect("the zone is delegated to a host");
        for _attempt in 0..DRAW_ATTEMPTS {
            let case = format!("{case}, asked of {host}");
            let reply = answered(&plane, &case, host, &name);
            let addresses = reply.addresses();
            assert_eq!(
                addresses.len(),
                size.min(MULTIVALUE_BOUND),
                "case {case:?}: a group of {size} answers with {} value(s), got {reply:?}",
                size.min(MULTIVALUE_BOUND)
            );
            let distinct: BTreeSet<String> = addresses.iter().cloned().collect();
            assert_eq!(
                distinct.len(),
                addresses.len(),
                "case {case:?}: one answer names each member at most once, got {addresses:?}"
            );
            assert!(
                distinct.is_subset(&configured),
                "case {case:?}: every value answered is one of {configured:?}, got {addresses:?}"
            );
            union.extend(distinct);
            if union.len() == size {
                break;
            }
        }
        assert_eq!(
            union, configured,
            "case {case:?}: over repeated queries every member of the group must be served, \
             observed {union:?} of {configured:?}"
        );
    }
}

/// The value the `member`-th record set of a multivalue group answers with.
fn member_value(member: usize) -> String {
    format!("203.0.113.{}", 100 + member)
}
