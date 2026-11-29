// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for what a CLIENT sees when it pairs an engine release with an
//! instance type that release does not offer: the status, the announced error shape and
//! the message, on each path that pairs the two.
//!
//! Every case drives the real wire path — a `restJson1` HTTP request through the
//! multi-service router into the mounted service — so what is asserted is what a client
//! sees, not what a handler returns. The harness comes from [`super::domain_lifecycle`],
//! the listing reader from [`super::instance_type_catalog`] and the limits reader from
//! [`super::instance_type_limits`]; this suite adds no second copy of any of them.
//!
//! The rule under test: a request that pairs an engine release with an instance type the
//! service does not offer on that release names a cluster the service cannot provision,
//! so it is refused with the modelled `InvalidTypeException` — `errorKind` client,
//! `httpError` 409 (source:
//! `smithy_query(query="shape",shape="InvalidTypeException")`) — announced to the client
//! in the `x-amzn-errortype` response header, whose message is the fixed text
//! `Invalid instance type: ` followed by the instance type the request named and nothing
//! else; no limits are published for such a pairing, and the refusal is the pairing's, so
//! it does not depend on an optional member that merely narrows the read, and it is
//! worded identically whichever operation paired the two.
//!
//! What this suite pins beyond the sibling suites of the same rule
//! ([`super::instance_type_engine_refusal`], [`super::burstable_size_release_scope`],
//! which hold which releases offer which types): the WIRE announcement of the refusal —
//! the `x-amzn-errortype` header itself rather than the error body a reader may fall back
//! to — that a refused limits read publishes no `LimitsByRole` at all, that the optional
//! `domainName` of the limits read does not change the pairing's answer, and that the
//! limits read and `CreateDomain` answer one pairing with one status, one shape and one
//! sentence.
//!
//! So the assertions span SETS of inputs: a table of pairings covering a SIZE the service
//! withdrew after an early release (asked on a later release of that line and on two
//! OpenSearch releases), a family gated on a later release of the same line, the warm
//! tier's family before the release it arrived in, and an OpenSearch-only family before
//! the release it arrived in — each row's premise read off the catalog the service itself
//! publishes, and each paired with a release that DOES offer the same type, so a refusal
//! is the pairing's and not the type's.

use serde_json::json;

use super::domain_lifecycle::{error_code, Answer, Emulator};
use super::instance_type_catalog::{instance_types, whole_listing};
use super::instance_type_limits::describe_limits;

/// One row of the table: an instance type, an engine release that does not offer it, and
/// a release that does.
struct Pairing {
    /// The engine release the type is asked about on, which does not offer it.
    release: &'static str,
    /// The instance type the request names, in the spelling it names it.
    instance_type: &'static str,
    /// A release that DOES offer the same type, so the row's refusal is the pairing's
    /// rather than a type the service never offers.
    offered_on: &'static str,
}

/// The pairings every table below spans, one per way the published catalog scopes what a
/// release offers: a size the service withdrew after an early release — asked on a later
/// release of that same line and on two OpenSearch releases, since a withdrawal holds for
/// every later release of either line — a family the service introduced for a later
/// release of the same line, the warm tier's family before the release its hardware
/// arrived in, and a family published for the OpenSearch engine alone before the release
/// it arrived in.
///
/// Source of the rows: the catalog `ListInstanceTypeDetails` publishes, which
/// [`the_published_catalog_agrees_about_every_pairing`] reads for each row rather than
/// this suite asserting the service's gates against themselves. Every type named here is
/// a value of `OpenSearchPartitionInstanceType`
/// (`smithy_query(query="shape",shape="OpenSearchPartitionInstanceType")`), so a request
/// may carry it and the refusal is the service's rather than the request boundary's.
const PAIRINGS: [Pairing; 6] = [
    Pairing {
        release: "Elasticsearch_5.1",
        instance_type: "t2.micro.search",
        offered_on: "Elasticsearch_2.3",
    },
    Pairing {
        release: "OpenSearch_2.11",
        instance_type: "t2.micro.search",
        offered_on: "Elasticsearch_1.5",
    },
    Pairing {
        release: "OpenSearch_3.7",
        instance_type: "t2.micro.search",
        offered_on: "Elasticsearch_2.3",
    },
    Pairing {
        release: "Elasticsearch_7.8",
        instance_type: "t4g.small.search",
        offered_on: "Elasticsearch_7.10",
    },
    Pairing {
        release: "Elasticsearch_6.7",
        instance_type: "ultrawarm1.medium.search",
        offered_on: "Elasticsearch_6.8",
    },
    Pairing {
        release: "OpenSearch_2.3",
        instance_type: "or1.medium.search",
        offered_on: "OpenSearch_2.11",
    },
];

/// The shape the model declares for such a pairing, named here as the client reads it off
/// the wire.
const REFUSAL_SHAPE: &str = "InvalidTypeException";

/// The status the model gives that shape (`httpError` 409).
const REFUSAL_STATUS: u16 = 409;

/// This suite's OWN statement of the refusal text: the fixed sentence, whose single
/// variable part is the instance type the request named. Restated here rather than
/// imported from the service, so changing it in the service fails this suite instead of
/// being asserted against itself.
fn expected_message(instance_type: &str) -> String {
    format!("Invalid instance type: {instance_type}")
}

/// The error shape a response ANNOUNCES in `x-amzn-errortype`, read off the header
/// itself: the header carries the shape name, optionally qualified by its namespace or
/// followed by a URL, so the shape is the name that qualification brackets.
fn announced_shape(answer: &Answer, case: &str) -> String {
    let raw = answer
        .headers
        .get("x-amzn-errortype")
        .unwrap_or_else(|| {
            panic!(
                "case {case}: expected the refusal to be announced in x-amzn-errortype, got \
                 headers {:?} and body {:?}",
                answer.headers, answer.body
            )
        })
        .as_str();
    let shape = raw.split(':').next().unwrap_or(raw);
    shape.split('#').next_back().unwrap_or(shape).to_owned()
}

/// The error message of an answer, with the case named on failure.
fn message(answer: &Answer, case: &str) -> String {
    answer.body["message"]
        .as_str()
        .or_else(|| answer.body["Message"].as_str())
        .unwrap_or_else(|| panic!("case {case}: expected an error message, got {:?}", answer.body))
        .to_owned()
}

/// Assert one answer IS the refusal the rule prescribes, as a client reads it: the
/// modelled status, the shape announced on the wire, and the sentence naming the instance
/// type the request carried and nothing else.
fn assert_announced_refusal(answer: &Answer, release: &str, instance_type: &str, case: &str) {
    assert_eq!(
        answer.status, REFUSAL_STATUS,
        "case {case}: expected HTTP {REFUSAL_STATUS} for a pairing the release does not \
         offer, got {} {:?}",
        answer.status, answer.body
    );
    assert_eq!(
        announced_shape(answer, case),
        REFUSAL_SHAPE,
        "case {case}: expected the header to announce {REFUSAL_SHAPE}, got {:?}",
        answer.headers.get("x-amzn-errortype")
    );
    assert_eq!(
        error_code(answer),
        REFUSAL_SHAPE,
        "case {case}: expected the wire error code to be {REFUSAL_SHAPE}, got {:?}",
        answer.body
    );
    let actual = message(answer, case);
    assert_eq!(
        actual,
        expected_message(instance_type),
        "case {case}: expected the sentence to name the instance type alone, got {actual:?}"
    );
    assert!(
        !actual.contains(release),
        "case {case}: the release is what the pairing is refused for, not part of the \
         sentence, got {actual:?}"
    );
}

/// A domain name of the modelled shape (`^[a-z][a-z0-9\-]+$`, 3..28) for one row.
fn domain_name(prefix: &str, row: usize) -> String {
    format!("{prefix}-{row}")
}

#[tokio::test]
async fn the_published_catalog_agrees_about_every_pairing() {
    let emulator = Emulator::new();

    for pairing in &PAIRINGS {
        let unoffered = instance_types(&whole_listing(&emulator, pairing.release, "").await);
        assert!(
            !unoffered.contains(&pairing.instance_type.to_string()),
            "case {} {}: the row's premise is that the release does not offer the type, but \
             the published catalog lists it among {} entries",
            pairing.release,
            pairing.instance_type,
            unoffered.len()
        );

        let offered = instance_types(&whole_listing(&emulator, pairing.offered_on, "").await);
        assert!(
            offered.contains(&pairing.instance_type.to_string()),
            "case {} {}: the row's premise is that this release offers the type, but the \
             published catalog does not list it among {} entries",
            pairing.offered_on,
            pairing.instance_type,
            offered.len()
        );
    }
}

#[tokio::test]
async fn the_limits_read_announces_the_refusal_and_publishes_no_limits() {
    let emulator = Emulator::new();

    for pairing in &PAIRINGS {
        let case = format!(
            "DescribeInstanceTypeLimits({}, {})",
            pairing.release, pairing.instance_type
        );
        let answer = describe_limits(&emulator, pairing.release, pairing.instance_type, "").await;
        assert_announced_refusal(&answer, pairing.release, pairing.instance_type, &case);
        assert!(
            answer.body.get("LimitsByRole").is_none(),
            "case {case}: a pairing the release does not offer publishes no limits, got {:?}",
            answer.body
        );

        // The same type on a release that offers it answers normally, so the refusal is
        // the PAIRING's and the limits read is not refusing the type outright.
        let case = format!(
            "DescribeInstanceTypeLimits({}, {})",
            pairing.offered_on, pairing.instance_type
        );
        let answer = describe_limits(&emulator, pairing.offered_on, pairing.instance_type, "").await;
        assert_eq!(
            answer.status, 200,
            "case {case}: expected a release that offers the type to publish its limits, got \
             {} {:?}",
            answer.status, answer.body
        );
        assert!(
            answer.body["LimitsByRole"]
                .as_object()
                .is_some_and(|roles| !roles.is_empty()),
            "case {case}: expected the pairing's published limits, got {:?}",
            answer.body
        );
    }
}

#[tokio::test]
async fn the_refusal_does_not_depend_on_the_optional_domain_name() {
    let emulator = Emulator::new();

    // "The name of the domain. Only specify if you need the limits for an existing
    // domain" (source:
    // `smithy_query(query="doc",shape="DescribeInstanceTypeLimitsRequest",member="DomainName")`),
    // so that member narrows WHAT the limits are reported for; it cannot make a pairing
    // the release does not offer into one it does. A request that names an existing
    // domain is therefore refused exactly as one that names none.
    for (row, pairing) in PAIRINGS.iter().enumerate() {
        let name = domain_name("pairing-domain", row);
        let created = emulator
            .create(json!({
                "DomainName": name,
                "EngineVersion": pairing.release,
                "ClusterConfig": { "InstanceType": "m5.large.search", "InstanceCount": 2 },
            }))
            .await;
        assert_eq!(
            created.status, 200,
            "case CreateDomain({name}, {}): expected the sandbox domain to be created, got {} \
             {:?}",
            pairing.release, created.status, created.body
        );

        let without = describe_limits(&emulator, pairing.release, pairing.instance_type, "").await;
        let with = describe_limits(
            &emulator,
            pairing.release,
            pairing.instance_type,
            &format!("domainName={name}"),
        )
        .await;

        let case = format!(
            "DescribeInstanceTypeLimits({}, {}, domainName={name})",
            pairing.release, pairing.instance_type
        );
        assert_announced_refusal(&with, pairing.release, pairing.instance_type, &case);
        assert_eq!(
            (with.status, error_code(&with), message(&with, &case)),
            (
                without.status,
                error_code(&without),
                message(&without, &case)
            ),
            "case {case}: expected the same answer as the request that named no domain, got \
             {:?} against {:?}",
            with.body,
            without.body
        );
    }
}

#[tokio::test]
async fn the_create_path_answers_the_same_refusal_as_the_limits_read() {
    let emulator = Emulator::new();

    // A domain runs ONE engine release for every node it provisions, so a cluster whose
    // data nodes name a type that release does not offer is the same unoffered pairing the
    // limits read is asked about — and the service has one wording for it.
    for (row, pairing) in PAIRINGS.iter().enumerate() {
        let name = domain_name("pairing-create", row);
        let case = format!(
            "CreateDomain({name}, {}, {})",
            pairing.release, pairing.instance_type
        );
        let created = emulator
            .create(json!({
                "DomainName": name,
                "EngineVersion": pairing.release,
                "ClusterConfig": { "InstanceType": pairing.instance_type, "InstanceCount": 2 },
            }))
            .await;
        assert_announced_refusal(&created, pairing.release, pairing.instance_type, &case);

        let read = describe_limits(&emulator, pairing.release, pairing.instance_type, "").await;
        assert_eq!(
            (created.status, error_code(&created), message(&created, &case)),
            (read.status, error_code(&read), message(&read, &case)),
            "case {case}: expected the create and the limits read to answer one pairing with \
             one status, one shape and one sentence, got {:?} against {:?}",
            created.body,
            read.body
        );

        // A refused create mints nothing: the name is still free of any record.
        let stored = emulator.describe(&name).await;
        assert_eq!(
            error_code(&stored),
            "ResourceNotFoundException",
            "case {case}: a refused create stores no domain, got {} {:?}",
            stored.status,
            stored.body
        );
    }
}
