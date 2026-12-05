// SPDX-License-Identifier: CC0-1.0

//! Which member of a routing group the zone's name servers ANSWER with, as a function of the
//! health checks those members name.
//!
//! RULE: a record set that names a health check is answered with only while that health check's
//! status is healthy — the status the API reports, which is the assessment with `Disabled` and
//! `Inverted` already applied to it ("whether you want Amazon Route 53 to invert the status of a
//! health check"), and a record set naming no health check is always healthy. Over a group:
//!
//! * for FAILOVER, the precedence `ResourceRecordSet$Failover` documents — the `PRIMARY` while
//!   it is healthy "regardless of the health of the secondary", the `SECONDARY` while the
//!   primary is unhealthy and it is healthy (and a secondary naming no health check "always"
//!   answers then), and the `PRIMARY` again when the secondary is unhealthy "regardless of the
//!   health of the primary";
//! * for every other policy, the choice is made among the healthy members — "if the health check
//!   status for a resource record set is unhealthy, Route 53 stops responding to DNS queries
//!   using the value for that resource record set", and "if the health check status for all
//!   resource record sets in the group is unhealthy, Route 53 considers all resource record sets
//!   in the group healthy" (`ResourceRecordSet$HealthCheckId`).
//!
//! So the answer is a function of the health checks' CURRENT status and of nothing else: moving
//! a check's `Inverted` flag, and touching no record set at all, moves which member the name
//! servers answer with — in both directions.
//!
//! The rows span what the rule generalises over: every combination of healthy, unhealthy and
//! no-health-check over the two failover roles; the other grouped policies (weighted,
//! multivalue answer) with one member unhealthy and with every member unhealthy; and the flip
//! driven by `UpdateHealthCheck` in both directions. Each health check's status is fixed by its
//! own configuration rather than by waiting for a probe: a `Disabled` check is one "Route 53
//! considers the status of … to always be healthy", so `Inverted` over a disabled check is the
//! status itself, which is what makes every row below decided rather than timed.

use smithy_server_runtime::MultiServiceRouter;

use simple_dns::{QTYPE, RCODE, TYPE};

use crate::dnssec_wire_answers::{asked, delegated_zone, name_servers, Answered, Edns};
use crate::health_check_updates::update_health_check;
use crate::health_checks::{create_health_check, get_health_check, health_check_id};
use crate::hosted_zone_records::{call, change_batch_body, Reply};
use crate::key_signing_keys::emulator_with_store;

/// The zone every table below answers inside.
const ZONE: &str = "failover.example.com";

/// The value the PRIMARY member of every failover group below answers with, from the
/// documentation range for examples (RFC 5737's 203.0.113.0/24).
const PRIMARY_VALUE: &str = "203.0.113.60";

/// The value its SECONDARY member answers with.
const SECONDARY_VALUE: &str = "203.0.113.61";

/// The TTL every record set below is written with: a group a client is watching for a flip is
/// written with a short one.
const RECORD_TTL: i64 = 1;

/// How one row's member names a health check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Health {
    /// The member names no health check at all, so it is always healthy.
    None,
    /// It names a check whose status is healthy.
    Healthy,
    /// It names a check whose status is unhealthy.
    Unhealthy,
}

/// A `HealthCheckConfig` for an HTTP health check whose status is FIXED by its own
/// configuration: checks are disabled, so "Route 53 considers the status of the health check to
/// always be healthy", and `Inverted` then decides the status the API reports for it.
fn fixed_status_config(inverted: bool) -> String {
    format!(
        "<Type>HTTP</Type><FullyQualifiedDomainName>probe.{ZONE}</FullyQualifiedDomainName>\
         <Port>80</Port><ResourcePath>/</ResourcePath><RequestInterval>10</RequestInterval>\
         <FailureThreshold>1</FailureThreshold><Disabled>true</Disabled>\
         <Inverted>{inverted}</Inverted>"
    )
}

/// Create one health check whose reported status is `healthy`, and answer its id.
///
/// `pub(crate)` so the sibling suite over the answer an ALIAS that inherits its target's health
/// gives fixes its statuses through the SAME configuration rather than growing a second copy of
/// it.
pub(crate) async fn fixed_status_check(
    router: &MultiServiceRouter,
    reference: &str,
    healthy: bool,
) -> String {
    let created = create_health_check(router, reference, &fixed_status_config(!healthy)).await;
    health_check_id(&created, reference)
}

/// One record set of a group, as the members a `<Change>` carries for it.
///
/// Written here rather than taken from the sibling change builder, which carries no
/// `HealthCheckId`: a member of a group whose answer depends on a health check is exactly a
/// record set that names one. The members appear in the order the model declares them (`Name`,
/// `Type`, `SetIdentifier`, the routing policy, `TTL`, `ResourceRecords`, `HealthCheckId`).
fn member_change(
    name: &str,
    set_identifier: &str,
    routing: &str,
    value: &str,
    health_check_id: Option<&str>,
) -> String {
    let health_check = health_check_id.map_or_else(String::new, |id| {
        format!("<HealthCheckId>{id}</HealthCheckId>")
    });
    format!(
        "<Change><Action>UPSERT</Action><ResourceRecordSet><Name>{name}</Name><Type>A</Type>\
         <SetIdentifier>{set_identifier}</SetIdentifier>{routing}<TTL>{RECORD_TTL}</TTL>\
         <ResourceRecords><ResourceRecord><Value>{value}</Value></ResourceRecord>\
         </ResourceRecords>{health_check}</ResourceRecordSet></Change>"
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

/// The addresses the zone's own name server answers for `name`, asked as a client following the
/// delegation does.
fn answered_addresses(
    plane: &service_common::authoritative_dns::AuthoritativeDnsPlane,
    case: &str,
    host: &str,
    name: &str,
) -> (Answered, Vec<String>) {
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
    let addresses = answered.addresses();
    (answered, addresses)
}

/// RULE: a failover group is answered by the precedence `Failover` documents over the CURRENT
/// status of the two roles' health checks.
///
/// The rows are every combination of the three things a member can say about its health over the
/// two roles, each written at a name of its own so one group's answer cannot depend on another's.
#[tokio::test]
async fn a_failover_group_is_answered_by_the_health_of_its_two_roles() {
    let (router, engine) = emulator_with_store();
    let (zone_id, hosts) = delegated_zone(&router, ZONE, "failover-health").await;
    let healthy = fixed_status_check(&router, "failover-healthy", true).await;
    let unhealthy = fixed_status_check(&router, "failover-unhealthy", false).await;
    let plane = name_servers(&engine);

    // (case, the primary's health, the secondary's health, the value answered)
    let rows: &[(&str, Health, Health, &str)] = &[
        (
            "neither role names a health check",
            Health::None,
            Health::None,
            PRIMARY_VALUE,
        ),
        (
            "a healthy primary beside a healthy secondary",
            Health::Healthy,
            Health::Healthy,
            PRIMARY_VALUE,
        ),
        (
            "a healthy primary beside an unhealthy secondary",
            Health::Healthy,
            Health::Unhealthy,
            PRIMARY_VALUE,
        ),
        (
            "an unhealthy primary beside a healthy secondary",
            Health::Unhealthy,
            Health::Healthy,
            SECONDARY_VALUE,
        ),
        (
            "an unhealthy primary beside a secondary naming no check",
            Health::Unhealthy,
            Health::None,
            SECONDARY_VALUE,
        ),
        (
            "both roles unhealthy",
            Health::Unhealthy,
            Health::Unhealthy,
            PRIMARY_VALUE,
        ),
        (
            "a primary naming no check beside an unhealthy secondary",
            Health::None,
            Health::Unhealthy,
            PRIMARY_VALUE,
        ),
    ];
    let check_for = |health: Health| match health {
        Health::None => None,
        Health::Healthy => Some(healthy.as_str()),
        Health::Unhealthy => Some(unhealthy.as_str()),
    };
    for (index, (case, primary, secondary, expected)) in rows.iter().enumerate() {
        let name = format!("flip{index}.{ZONE}");
        let batch = format!(
            "{}{}",
            member_change(
                &name,
                "p",
                "<Failover>PRIMARY</Failover>",
                PRIMARY_VALUE,
                check_for(*primary)
            ),
            member_change(
                &name,
                "s",
                "<Failover>SECONDARY</Failover>",
                SECONDARY_VALUE,
                check_for(*secondary)
            ),
        );
        submit(&router, case, &zone_id, &batch).await;
        for host in &hosts {
            let case = format!("{case}, asked of {host}");
            let (answered, addresses) = answered_addresses(&plane, &case, host, &name);
            assert_eq!(
                addresses,
                vec![(*expected).to_string()],
                "case {case:?}: expected the group to answer with {expected}, got {answered:?}"
            );
        }
    }
}

/// RULE: the answer follows the health check's status as it is NOW, so flipping only the
/// `Inverted` flag — touching no record set — moves which member the name servers answer with,
/// and flipping it back moves the answer back. The update also reports the new configuration
/// and a bumped `HealthCheckVersion`.
#[tokio::test]
async fn flipping_a_health_checks_inverted_flag_moves_the_failover_answer() {
    let (router, engine) = emulator_with_store();
    let (zone_id, hosts) = delegated_zone(&router, ZONE, "failover-inverted").await;
    // The check starts INVERTED, which over a disabled check is the unhealthy status: the
    // primary it is attached to is then the member Route 53 stops answering with.
    let check = fixed_status_check(&router, "failover-flip", false).await;
    let name = format!("inverted.{ZONE}");
    let batch = format!(
        "{}{}",
        member_change(
            &name,
            "p",
            "<Failover>PRIMARY</Failover>",
            PRIMARY_VALUE,
            Some(check.as_str())
        ),
        member_change(
            &name,
            "s",
            "<Failover>SECONDARY</Failover>",
            SECONDARY_VALUE,
            None
        ),
    );
    submit(&router, "the group as written", &zone_id, &batch).await;
    let plane = name_servers(&engine);

    // (case, the flag the update sets, the value the group answers with afterwards)
    let phases: &[(&str, Option<bool>, &str)] = &[
        ("as written, with the check inverted", None, SECONDARY_VALUE),
        ("once the inversion is taken off", Some(false), PRIMARY_VALUE),
        ("and once it is put back", Some(true), SECONDARY_VALUE),
    ];
    let mut version = read_version(&router, "as written", &check).await;
    for (case, inverted, expected) in phases {
        if let Some(inverted) = inverted {
            let updated = update_health_check(
                &router,
                &check,
                &format!(
                    "<HealthCheckVersion>{version}</HealthCheckVersion>\
                     <Inverted>{inverted}</Inverted>"
                ),
            )
            .await;
            assert_eq!(
                updated.status, 200,
                "case {case:?}: the update must be served, got {} with body {}",
                updated.status, updated.body
            );
            let reported = updated
                .first("HealthCheckConfig/Inverted")
                .unwrap_or_else(|| {
                    panic!(
                        "case {case:?}: the update must report Inverted; body {}",
                        updated.body
                    )
                });
            assert_eq!(
                reported,
                inverted.to_string(),
                "case {case:?}: the update must report the flag it set, body {}",
                updated.body
            );
            let bumped = read_version(&router, case, &check).await;
            assert!(
                bumped > version,
                "case {case:?}: the update must bump the version, got {bumped} after {version}"
            );
            version = bumped;
        }
        for host in &hosts {
            let case = format!("{case}, asked of {host}");
            let (answered, addresses) = answered_addresses(&plane, &case, host, &name);
            assert_eq!(
                addresses,
                vec![(*expected).to_string()],
                "case {case:?}: expected the group to answer with {expected}, got {answered:?}"
            );
        }
    }
}

/// The `HealthCheckVersion` the health check `id` reports now.
async fn read_version(router: &MultiServiceRouter, case: &str, id: &str) -> i64 {
    let reply = get_health_check(router, id).await;
    assert_eq!(
        reply.status, 200,
        "case {case:?}: expected 200 from GetHealthCheck, got {} with body {}",
        reply.status, reply.body
    );
    let reported = reply.first("HealthCheckVersion").unwrap_or_else(|| {
        panic!(
            "case {case:?}: the reply must carry HealthCheckVersion; body {}",
            reply.body
        )
    });
    reported
        .parse()
        .unwrap_or_else(|_| panic!("case {case:?}: the version must be a number, got {reported:?}"))
}

/// RULE: the same health reading applies to the OTHER grouped policies — an unhealthy member is
/// left out of the answer, and a group whose every member is unhealthy is answered as if all of
/// them were healthy.
///
/// The rows span the two policies that answer from a group without naming a role (weighted, one
/// member per answer; multivalue answer, up to eight), each with one member unhealthy and with
/// every member unhealthy.
#[tokio::test]
async fn an_unhealthy_member_is_left_out_of_the_other_grouped_policies() {
    let (router, engine) = emulator_with_store();
    let (zone_id, hosts) = delegated_zone(&router, ZONE, "failover-other-policies").await;
    let healthy = fixed_status_check(&router, "others-healthy", true).await;
    let unhealthy = fixed_status_check(&router, "others-unhealthy", false).await;
    let plane = name_servers(&engine);

    // (case, the routing element each member carries, the health of each member, the values the
    // group may answer with)
    let rows: &[(&str, &str, &[Health], &[&str])] = &[
        (
            "a weighted group with one member unhealthy",
            "<Weight>10</Weight>",
            &[Health::Healthy, Health::Unhealthy],
            &[PRIMARY_VALUE],
        ),
        (
            "a weighted group with every member unhealthy",
            "<Weight>10</Weight>",
            &[Health::Unhealthy, Health::Unhealthy],
            &[PRIMARY_VALUE, SECONDARY_VALUE],
        ),
        (
            "a multivalue group with one member unhealthy",
            "<MultiValueAnswer>true</MultiValueAnswer>",
            &[Health::Healthy, Health::Unhealthy],
            &[PRIMARY_VALUE],
        ),
        (
            "a multivalue group with every member unhealthy",
            "<MultiValueAnswer>true</MultiValueAnswer>",
            &[Health::Unhealthy, Health::Unhealthy],
            &[PRIMARY_VALUE, SECONDARY_VALUE],
        ),
    ];
    let check_for = |health: Health| match health {
        Health::None => None,
        Health::Healthy => Some(healthy.as_str()),
        Health::Unhealthy => Some(unhealthy.as_str()),
    };
    let values = [PRIMARY_VALUE, SECONDARY_VALUE];
    for (index, (case, routing, health, admissible)) in rows.iter().enumerate() {
        let name = format!("group{index}.{ZONE}");
        let batch: String = health
            .iter()
            .enumerate()
            .map(|(member, health)| {
                member_change(
                    &name,
                    &format!("m{member}"),
                    routing,
                    values[member],
                    check_for(*health),
                )
            })
            .collect();
        submit(&router, case, &zone_id, &batch).await;
        for host in &hosts {
            let case = format!("{case}, asked of {host}");
            let (answered, addresses) = answered_addresses(&plane, &case, host, &name);
            assert!(
                !addresses.is_empty(),
                "case {case:?}: the group must answer with something, got {answered:?}"
            );
            for address in &addresses {
                assert!(
                    admissible.contains(&address.as_str()),
                    "case {case:?}: expected one of {admissible:?}, got {answered:?}"
                );
            }
            // A group with a healthy member answers from the healthy members alone, so the
            // unhealthy one's value is not among the answers.
            if admissible.len() == 1 {
                assert_eq!(
                    addresses,
                    vec![admissible[0].to_string()],
                    "case {case:?}: expected only the healthy member's value, got {answered:?}"
                );
            }
        }
    }
}
