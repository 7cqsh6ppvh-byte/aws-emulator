// SPDX-License-Identifier: CC0-1.0

//! How a hosted zone SYNTHESISES the answer to a query for a name it holds no
//! record set of its own at, and which of its record sets are its answer-section
//! data at all.
//!
//! Three rules, each asserted over a table that spans what it generalises over
//! rather than the one request that exposed it. All three are read through
//! `TestDNSAnswer`, which answers "information similar to what you would expect
//! from the answer section of the dig command" out of the zone's own record
//! sets:
//!
//! 1. A WILDCARD record set — one whose leftmost label is `*` — answers for the
//!    names below its own parent that the zone holds no record set at, however
//!    many labels deeper they are; a record set at a covered name takes
//!    precedence at that name, the closest wildcard answers when several cover
//!    one name, and no `NS` answer is synthesised from a wildcard
//!    (`ResourceRecordSet$Name`: "you can't use the * wildcard for resource
//!    records sets that have a type of NS").
//! 2. An `NS` record set at a name other than the zone's apex is a DELEGATION:
//!    the name servers it names are authoritative for that name and everything
//!    below it, so neither the delegated `NS` record set nor any name below the
//!    cut is this zone's answer-section data — `TestDNSAnswer`'s own
//!    documentation is that "if you query for the name servers of a subdomain
//!    that point to the parent name servers, those will not be returned" —
//!    while the zone's own apex `NS` record set is answered.
//! 3. The record sets a TRAFFIC POLICY INSTANCE materialises answer with the
//!    record data the policy document's graph routes to: the entry point is
//!    followed through the document's rules to its endpoints, and the endpoints'
//!    own values are the record data, which `ListResourceRecordSets` reports and
//!    an update to another policy version replaces.
//!
//! The harness (`router`, `call`, `Reply`), the record-set builders and the
//! answer helpers come from the suites that already own them, so these cases
//! drive the service through the same router a socket-served request goes
//! through.

use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_route53_awsdnsv20130401::state::TRAFFIC_POLICY_FORMAT_VERSION;

use crate::dns_answers::{assert_served, ask_for, record_data, response_code, seed};
use crate::hosted_zone_records::{call, create_zone_ok, router};
use crate::record_set_validation::{list, Rrset};
use crate::traffic_policies::{
    create_policy, document_with_start_endpoint, document_with_start_rule, policy_of,
};
use crate::traffic_policy_instance_updates::update_instance;
use crate::traffic_policy_instances::{create_instance, instance_of};
use crate::traffic_policy_versions::create_version;

/// The response code of a query the zone answers, and of a name it holds but
/// holds no record of the queried type at.
const NOERROR: &str = "NOERROR";

/// The response code of a query for a name the zone holds no record at and no
/// wildcard of it covers.
const NXDOMAIN: &str = "NXDOMAIN";

/// The TTL every seeded record set is cached for. Immaterial to which record set
/// answers; a record set needs one.
const TTL: i64 = 60;

/// Ask one question and assert the response code and the record data it was
/// answered with.
async fn assert_answer(
    router: &MultiServiceRouter,
    case: &str,
    zone_id: &str,
    name: &str,
    rr_type: &str,
    expected_code: &str,
    expected_data: &[&str],
) {
    let reply = ask_for(router, zone_id, name, rr_type).await;
    assert_served(case, &reply);
    assert_eq!(
        response_code(&reply),
        expected_code,
        "case {case:?}: expected {expected_code}, got {} with body {}",
        response_code(&reply),
        reply.body
    );
    assert_eq!(
        record_data(&reply),
        expected_data,
        "case {case:?}: expected the record data {expected_data:?}, got {:?}",
        record_data(&reply)
    );
}

// ---------------------------------------------------------------------------
// 1. A wildcard record set answers for the names it covers
// ---------------------------------------------------------------------------

/// One query the wildcard table asks, and the answer the zone's record sets
/// require.
struct CoverCase {
    label: &'static str,
    name: &'static str,
    rr_type: &'static str,
    code: &'static str,
    data: &'static [&'static str],
}

/// The zone the wildcard table queries inside.
const WILDCARD_ZONE: &str = "covered.example.com";

#[tokio::test]
async fn a_wildcard_record_set_answers_for_the_names_it_covers() {
    // The rows span what the rule generalises over: how many labels below the
    // wildcard's parent the queried name is, the record type asked for, whether
    // the name holds a record set of its own (of the queried type or of another
    // one), how many wildcards cover the name, and the one type a wildcard is
    // never a source of synthesis for.
    let cases = &[
        CoverCase {
            label: "a name one label below the wildcard's parent",
            name: "anything.covered.example.com",
            rr_type: "A",
            code: NOERROR,
            data: &["203.0.113.9"],
        },
        CoverCase {
            label: "a name several labels below it",
            name: "deep.below.covered.example.com",
            rr_type: "A",
            code: NOERROR,
            data: &["203.0.113.9"],
        },
        CoverCase {
            label: "another type the covering wildcard holds",
            name: "anything.covered.example.com",
            rr_type: "TXT",
            code: NOERROR,
            data: &["\"covered\""],
        },
        CoverCase {
            label: "a type the covering wildcard holds no record set of",
            name: "anything.covered.example.com",
            rr_type: "AAAA",
            code: NOERROR,
            data: &[],
        },
        CoverCase {
            label: "a name with a record set of its own, which takes precedence",
            name: "www.covered.example.com",
            rr_type: "A",
            code: NOERROR,
            data: &["203.0.113.1"],
        },
        CoverCase {
            label: "a name holding another type only, which exists and is not synthesised",
            name: "mail.covered.example.com",
            rr_type: "A",
            code: NOERROR,
            data: &[],
        },
        CoverCase {
            label: "a name two wildcards cover, answered by the closest",
            name: "host.sub.covered.example.com",
            rr_type: "A",
            code: NOERROR,
            data: &["203.0.113.70"],
        },
        CoverCase {
            label: "a deeper name under that closer wildcard",
            name: "a.b.sub.covered.example.com",
            rr_type: "A",
            code: NOERROR,
            data: &["203.0.113.70"],
        },
        CoverCase {
            label: "the apex, which no wildcard below it covers",
            name: WILDCARD_ZONE,
            rr_type: "TXT",
            code: NOERROR,
            data: &[],
        },
        CoverCase {
            label: "an NS query, which a wildcard is never a source of synthesis for",
            name: "anything.covered.example.com",
            rr_type: "NS",
            code: NXDOMAIN,
            data: &[],
        },
    ];

    let router = router();
    let zone_id = create_zone_ok(&router, WILDCARD_ZONE, "ref-covered").await;
    // The wildcard at the zone's own top, a second one deeper in the zone, a
    // record set at a name the first wildcard covers, and a name holding a type
    // other than the one the queries ask for.
    for record in [
        Rrset::new("*.covered.example.com", "A")
            .ttl(TTL)
            .values(&["203.0.113.9"]),
        Rrset::new("*.covered.example.com", "TXT")
            .ttl(TTL)
            .values(&["\"covered\""]),
        Rrset::new("*.sub.covered.example.com", "A")
            .ttl(TTL)
            .values(&["203.0.113.70"]),
        Rrset::new("www.covered.example.com", "A")
            .ttl(TTL)
            .values(&["203.0.113.1"]),
        Rrset::new("mail.covered.example.com", "MX")
            .ttl(TTL)
            .values(&["10 mail.example.net."]),
    ] {
        seed(&router, &zone_id, &record).await;
    }

    for case in cases {
        assert_answer(
            &router,
            case.label,
            &zone_id,
            case.name,
            case.rr_type,
            case.code,
            case.data,
        )
        .await;
    }
}

#[tokio::test]
async fn a_zone_with_no_wildcard_still_answers_that_a_name_does_not_exist() {
    // The other side of the same rule: synthesis happens only where the zone
    // holds a wildcard that covers the name, so a zone without one answers an
    // absent name exactly as before, and one wildcard does not cover the names
    // of another zone.
    let router = router();
    let bare = create_zone_ok(&router, "bare.example.com", "ref-bare").await;
    let wild = create_zone_ok(&router, "wild.example.com", "ref-wild").await;
    seed(
        &router,
        &wild,
        &Rrset::new("*.wild.example.com", "A")
            .ttl(TTL)
            .values(&["203.0.113.80"]),
    )
    .await;

    for (case, zone_id, name, code, data) in [
        (
            "a name in a zone holding no wildcard",
            &bare,
            "anything.bare.example.com",
            NXDOMAIN,
            &[][..],
        ),
        (
            "a name below a sibling zone's wildcard, asked of the zone without one",
            &bare,
            "anything.wild.example.com",
            NXDOMAIN,
            &[][..],
        ),
        (
            "that same name, asked of the zone that does hold the wildcard",
            &wild,
            "anything.wild.example.com",
            NOERROR,
            &["203.0.113.80"][..],
        ),
    ] {
        assert_answer(&router, case, zone_id, name, "A", code, data).await;
    }
}

// ---------------------------------------------------------------------------
// 2. The zone's authority ends at a delegation inside it
// ---------------------------------------------------------------------------

/// The zone the delegation table queries inside.
const DELEGATING_ZONE: &str = "delegating.example.com";

#[tokio::test]
async fn a_delegation_inside_the_zone_is_not_answered_from_it() {
    // The rows span the rule: the delegated NS record set itself, another type
    // at the delegated name, a name below the cut (one whose record set the zone
    // really holds, and one only a wildcard would cover), a cut deeper inside
    // the zone, and the names outside the cut that are answered as before.
    let router = router();
    let zone_id = create_zone_ok(&router, DELEGATING_ZONE, "ref-delegating").await;
    for record in [
        // The delegation itself, and a second one deeper in the zone.
        Rrset::new("sub.delegating.example.com", "NS")
            .ttl(300)
            .values(&["ns1.example.net.", "ns2.example.net."]),
        Rrset::new("a.b.delegating.example.com", "NS")
            .ttl(300)
            .values(&["ns3.example.net."]),
        // A record set BELOW the cut, which the delegated zone's servers answer
        // for and this zone therefore does not.
        Rrset::new("host.sub.delegating.example.com", "A")
            .ttl(TTL)
            .values(&["192.0.2.50"]),
        // A name beside the cut, and a wildcard covering the whole zone: the
        // wildcard does not reach below the cut either.
        Rrset::new("www.delegating.example.com", "A")
            .ttl(TTL)
            .values(&["203.0.113.1"]),
        Rrset::new("*.delegating.example.com", "A")
            .ttl(TTL)
            .values(&["203.0.113.9"]),
    ] {
        seed(&router, &zone_id, &record).await;
    }

    for (case, name, rr_type, data) in [
        (
            "the delegated NS record set itself",
            "sub.delegating.example.com",
            "NS",
            &[][..],
        ),
        (
            "another type at the delegated name",
            "sub.delegating.example.com",
            "A",
            &[][..],
        ),
        (
            "a name below the cut the zone holds a record set at",
            "host.sub.delegating.example.com",
            "A",
            &[][..],
        ),
        (
            "a name below the cut that only the wildcard would cover",
            "nothing.sub.delegating.example.com",
            "A",
            &[][..],
        ),
        (
            "a name below a cut deeper inside the zone",
            "x.a.b.delegating.example.com",
            "A",
            &[][..],
        ),
        (
            "a name beside the cut",
            "www.delegating.example.com",
            "A",
            &["203.0.113.1"][..],
        ),
        (
            "a wildcard-covered name outside the cut",
            "anything.delegating.example.com",
            "A",
            &["203.0.113.9"][..],
        ),
    ] {
        // Every one of these names exists in the zone's own tree, so the code is
        // NOERROR whether the data is the zone's or the delegated zone's.
        assert_answer(&router, case, &zone_id, name, rr_type, NOERROR, data).await;
    }

    // The zone's OWN delegation, at its apex, is not a cut: it is answered with
    // the name servers the zone publishes.
    let zone = call(
        &router,
        "GET",
        &format!("/2013-04-01/hostedzone/{zone_id}"),
        "",
    )
    .await;
    let published: Vec<&str> = zone.all("NameServers/NameServer");
    assert!(
        !published.is_empty(),
        "the zone must publish the name servers it is delegated to; body {}",
        zone.body
    );
    let apex = ask_for(&router, &zone_id, DELEGATING_ZONE, "NS").await;
    assert_served("the zone's own apex delegation", &apex);
    let mut answered = record_data(&apex);
    answered.sort_unstable();
    // The record DATA of an NS record set is a fully qualified name, which is
    // the published host with the root dot the delegation list reports it
    // without.
    let mut delegated: Vec<String> = published
        .iter()
        .map(|host| format!("{}.", host.trim_end_matches('.')))
        .collect();
    delegated.sort_unstable();
    assert_eq!(
        answered, delegated,
        "case {:?}: expected the zone's own name servers {delegated:?}, got {answered:?}",
        "the zone's own apex delegation"
    );
}

// ---------------------------------------------------------------------------
// 3. A traffic policy instance's record sets answer with the policy's endpoints
// ---------------------------------------------------------------------------

/// The zone the traffic-policy table creates its instances in.
const POLICY_ZONE: &str = "policies.example.com";

/// A traffic policy document whose entry point is a rule routing to several
/// endpoints at once, and to another rule.
///
/// Built here rather than taken from the policy suite's builders because the
/// rows below span the forms of rule those two do not: a `multivalue` rule,
/// which routes one query to every target it lists, and a target that names
/// another rule (`RuleReference`) rather than an endpoint.
fn document_with_multivalue_rule(record_type: &str, first: &str, second: &str) -> String {
    format!(
        "{{\"AWSPolicyFormatVersion\":\"{TRAFFIC_POLICY_FORMAT_VERSION}\",\
         \"RecordType\":\"{record_type}\",\"StartRule\":\"spread\",\
         \"Endpoints\":{{\"one\":{{\"Type\":\"value\",\"Value\":\"{first}\"}},\
         \"two\":{{\"Type\":\"value\",\"Value\":\"{second}\"}}}},\
         \"Rules\":{{\"spread\":{{\"RuleType\":\"multivalue\",\
         \"Items\":[{{\"EndpointReference\":\"one\"}},{{\"EndpointReference\":\"two\"}}]}}}}}}"
    )
}

/// A traffic policy document whose entry point is a rule that routes to ANOTHER
/// rule, which routes to the endpoint that answers.
fn document_with_nested_rule(record_type: &str, value: &str) -> String {
    format!(
        "{{\"AWSPolicyFormatVersion\":\"{TRAFFIC_POLICY_FORMAT_VERSION}\",\
         \"RecordType\":\"{record_type}\",\"StartRule\":\"outer\",\
         \"Endpoints\":{{\"only\":{{\"Type\":\"value\",\"Value\":\"{value}\"}}}},\
         \"Rules\":{{\"outer\":{{\"RuleType\":\"weighted\",\
         \"Items\":[{{\"Weight\":\"1\",\"RuleReference\":\"inner\"}}]}},\
         \"inner\":{{\"RuleType\":\"failover\",\
         \"Primary\":{{\"EndpointReference\":\"only\"}}}}}}}}"
    )
}

/// Create a traffic policy carrying `document` as its first version and return
/// its id.
async fn policy_holding(router: &MultiServiceRouter, name: &str, document: &str) -> String {
    let created = create_policy(router, name, document, None).await;
    assert_eq!(
        created.status, 201,
        "creating the policy {name:?}: expected 201, got {} with body {}",
        created.status, created.body
    );
    policy_of(&created, name).id
}

/// Create one instance of `policy_id` and return the instance's id.
async fn instance_holding(
    router: &MultiServiceRouter,
    case: &str,
    zone_id: &str,
    name: &str,
    policy_id: &str,
    version: i32,
) -> String {
    let created = create_instance(router, zone_id, name, TTL, policy_id, version).await;
    assert_eq!(
        created.status, 201,
        "case {case:?}: expected 201 from CreateTrafficPolicyInstance, got {} with body {}",
        created.status, created.body
    );
    instance_of(&created, case).id
}

#[tokio::test]
async fn a_traffic_policy_instance_answers_with_the_policys_endpoints() {
    // The rows span the forms a document's graph takes: a single endpoint as the
    // entry point, a rule choosing between two endpoints, a rule routing to
    // several at once, a rule routing to another rule, and the record type the
    // document declares (which fixes the type of the record sets the instance
    // creates).
    let router = router();
    let zone_id = create_zone_ok(&router, POLICY_ZONE, "ref-policies").await;

    // (case, document, the instance's name, the type the document declares, the
    //  record data the policy's graph routes to)
    let rows: Vec<(&str, String, &str, &str, Vec<&str>)> = vec![
        (
            "a document whose entry point is one endpoint",
            document_with_start_endpoint("A", "203.0.113.30"),
            "tp.policies.example.com",
            "A",
            vec!["203.0.113.30"],
        ),
        (
            "a document whose entry point is a failover rule",
            document_with_start_rule("A", "203.0.113.31", "203.0.113.32"),
            "failover.policies.example.com",
            "A",
            vec!["203.0.113.31"],
        ),
        (
            "a document routing one query to several endpoints",
            document_with_multivalue_rule("A", "203.0.113.33", "203.0.113.34"),
            "multi.policies.example.com",
            "A",
            vec!["203.0.113.33", "203.0.113.34"],
        ),
        (
            "a document whose rule routes to another rule",
            document_with_nested_rule("A", "203.0.113.35"),
            "nested.policies.example.com",
            "A",
            vec!["203.0.113.35"],
        ),
        (
            "an AAAA document",
            document_with_start_endpoint("AAAA", "2001:db8::30"),
            "six.policies.example.com",
            "AAAA",
            vec!["2001:db8::30"],
        ),
        (
            "a CNAME document, whose endpoint value is a domain name",
            document_with_start_endpoint("CNAME", "target.example.net."),
            "alias.policies.example.com",
            "CNAME",
            vec!["target.example.net."],
        ),
    ];

    for (index, (case, document, name, rr_type, expected)) in rows.iter().enumerate() {
        let policy = policy_holding(&router, &format!("policy-{index}"), document).await;
        let instance = instance_holding(&router, case, &zone_id, name, &policy, 1).await;

        // The record set the instance materialised is in the zone, owned by the
        // instance and carrying the record data the document's graph routes
        // to...
        let listed = list(&router, &zone_id).await;
        assert_eq!(
            listed.status, 200,
            "case {case:?}: expected 200 from ListResourceRecordSets, got {} with body {}",
            listed.status, listed.body
        );
        assert!(
            listed
                .all("ResourceRecordSet/TrafficPolicyInstanceId")
                .contains(&instance.as_str()),
            "case {case:?}: the zone must hold a record set naming the instance {instance:?}; \
             body {}",
            listed.body
        );
        let reported = listed.all("ResourceRecord/Value");
        for value in expected {
            assert!(
                reported.contains(value),
                "case {case:?}: the listing must report the endpoint value {value:?}, \
                 got {reported:?}"
            );
        }
        // ...so a simulated query for that name and type is answered with it.
        assert_answer(
            &router,
            case,
            &zone_id,
            name,
            rr_type,
            NOERROR,
            expected.as_slice(),
        )
        .await;
    }
}

#[tokio::test]
async fn an_updated_instance_answers_with_the_new_versions_endpoints() {
    // The same rule through the UPDATE: "Route 53 creates a new group of
    // resource record sets based on the specified traffic policy", so the
    // instance's record sets answer with the endpoints of the version the update
    // named, and the old version's value is gone.
    let router = router();
    let zone_id = create_zone_ok(&router, POLICY_ZONE, "ref-policy-updates").await;
    let policy = policy_holding(
        &router,
        "updated-policy",
        &document_with_start_endpoint("A", "203.0.113.40"),
    )
    .await;
    let name = "moving.policies.example.com";
    let instance = instance_holding(&router, "the first version", &zone_id, name, &policy, 1).await;
    assert_answer(
        &router,
        "the first version",
        &zone_id,
        name,
        "A",
        NOERROR,
        &["203.0.113.40"],
    )
    .await;

    let second = create_version(
        &router,
        &policy,
        &document_with_start_endpoint("A", "203.0.113.41"),
        None,
    )
    .await;
    assert_eq!(
        second.status, 201,
        "creating the second policy version: expected 201, got {} with body {}",
        second.status, second.body
    );
    let updated = update_instance(&router, &instance, TTL, &policy, 2).await;
    assert_eq!(
        updated.status, 200,
        "expected 200 from UpdateTrafficPolicyInstance, got {} with body {}",
        updated.status, updated.body
    );
    assert_answer(
        &router,
        "the version the update named",
        &zone_id,
        name,
        "A",
        NOERROR,
        &["203.0.113.41"],
    )
    .await;
}
