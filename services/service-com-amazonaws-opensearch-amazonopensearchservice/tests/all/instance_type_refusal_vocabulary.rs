// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the VOCABULARY the `Invalid instance type: ` refusal names an
//! instance type in — which of the two spellings of one type a client parsing that
//! sentence is handed.
//!
//! Every case drives the real wire path — a `restJson1` HTTP request through the
//! multi-service router into the mounted service — so what is asserted is what a client
//! sees, not what a handler returns. The harness comes from [`super::domain_lifecycle`];
//! this suite adds no second copy of it.
//!
//! The rule under test: the service refuses an instance type it cannot provision a node on
//! with the modelled `InvalidTypeException` (`errorKind` client, `httpError` 409, from
//! `smithy_query(query="shape",shape="InvalidTypeException")`) and the fixed text
//! `Invalid instance type: `, and the SPELLING of the type in that sentence is decided by
//! WHICH rule refused it:
//!
//! * a type named for a TIER whose published `InstanceTypeDetails$InstanceRole` set does
//!   not carry the role that tier provisions its nodes in is a property of the NODE, and is
//!   stated in the legacy Elasticsearch vocabulary — `<family>.<size>.elasticsearch` — the
//!   vocabulary this service's other tier refusals name a type in (the warm-storage one,
//!   [`super::warm_storage_instance_family`], says "Warm storage is not available for the
//!   `<family>.<size>.elasticsearch` instance type");
//! * a type the engine RELEASE in play does not offer is not a property of a node, and is
//!   echoed exactly as the request spelled it.
//!
//! So the rows pair the two: the SAME instance type, named in the same `ClusterConfig`
//! member, refused once for its role and once for the release — so what the assertions pin
//! is the vocabulary each rule states, not one row's string. The rules themselves are
//! [`super::node_role_scope`]'s and [`super::instance_type_engine_refusal`]'s, which this
//! suite does not restate; it covers only which spelling each answers in, across
//! `CreateDomain`, `UpdateDomainConfig` and `DescribeInstanceTypeLimits`.

use serde_json::{json, Value};

use super::domain_lifecycle::{error_code, settled_domain, Answer, Emulator, PREFIX};

/// The trailing token this surface's own instance-type vocabulary spells a type with — the
/// one every value of `OpenSearchPartitionInstanceType` carries
/// (`smithy_query(query="shape",shape="OpenSearchPartitionInstanceType")`), and so the one
/// every request below names a type by.
const SURFACE_TOKEN: &str = ".search";

/// The trailing token the LEGACY Elasticsearch vocabulary spells the SAME type with — the
/// one `ESPartitionInstanceType` of the 2015-01-01 API carries. This suite's own statement
/// of it, so a change to the service's constant fails this suite rather than being
/// asserted against itself.
const LEGACY_TOKEN: &str = ".elasticsearch";

/// One row: the instance type both halves name, the `ClusterConfig` that names it for a
/// tier its published roles do not carry, the release that DOES offer the type (so the
/// first half's refusal is the tier's), and a release that does NOT offer it (so the second
/// half's refusal is the release's).
struct Row {
    case: &'static str,
    instance_type: &'static str,
    tier_cluster: Value,
    offering_release: &'static str,
    unoffered_release: &'static str,
}

/// The rows: one per `ClusterConfig` member that names an instance type and can be refused
/// for its role — the data nodes, the dedicated masters and a coordinator node option —
/// each across a different instance family, and each paired with a release of the
/// Elasticsearch line that does not offer that family at all.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "the warm family as the data nodes",
            instance_type: "ultrawarm1.medium.search",
            tier_cluster: json!({
                "InstanceType": "ultrawarm1.medium.search",
                "InstanceCount": 2,
            }),
            offering_release: "OpenSearch_2.11",
            unoffered_release: "Elasticsearch_6.7",
        },
        Row {
            case: "a data-only family as the dedicated master nodes",
            instance_type: "or1.medium.search",
            tier_cluster: json!({
                "InstanceType": "m5.large.search",
                "InstanceCount": 2,
                "DedicatedMasterEnabled": true,
                "DedicatedMasterType": "or1.medium.search",
                "DedicatedMasterCount": 3,
            }),
            offering_release: "OpenSearch_2.11",
            unoffered_release: "Elasticsearch_7.10",
        },
        Row {
            case: "a master-eligible family as a coordinator node option",
            instance_type: "t3.small.search",
            tier_cluster: json!({
                "InstanceType": "m5.large.search",
                "InstanceCount": 2,
                "NodeOptions": [{
                    "NodeType": "coordinator",
                    "NodeConfig": { "Enabled": true, "Type": "t3.small.search", "Count": 2 },
                }],
            }),
            offering_release: "OpenSearch_2.11",
            unoffered_release: "Elasticsearch_1.5",
        },
    ]
}

/// The one fixed text both halves state, with the type spelled as the caller is handed it.
fn expected_message(named: &str) -> String {
    format!("Invalid instance type: {named}")
}

/// `instance_type` in the legacy vocabulary: the same family and size, the legacy token.
fn legacy(instance_type: &str) -> String {
    let head = instance_type
        .strip_suffix(SURFACE_TOKEN)
        .unwrap_or_else(|| panic!("the rows name types of this surface's own vocabulary"));
    format!("{head}{LEGACY_TOKEN}")
}

/// The error message of an answer, with the case named on failure.
fn message(answer: &Answer, case: &str) -> String {
    answer.body["message"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case}: expected an error message, got {:?}", answer.body))
        .to_owned()
}

/// Assert one answer IS the modelled unsupported-type refusal stating `named`, and that it
/// states that spelling ALONE — the other vocabulary's token must not appear, so a client
/// parsing the offending value out of the sentence cannot read two answers from it.
fn assert_refused(answer: &Answer, named: &str, other_token: &str, case: &str) {
    assert_eq!(
        answer.status, 409,
        "case {case}: expected HTTP 409, got {} {:?}",
        answer.status, answer.body
    );
    assert_eq!(
        error_code(answer),
        "InvalidTypeException",
        "case {case}: expected the modelled unsupported-type refusal, got {:?}",
        answer.body
    );
    let actual = message(answer, case);
    assert_eq!(
        actual,
        expected_message(named),
        "case {case}: expected the type named {named:?}, got {actual:?}"
    );
    assert!(
        !actual.contains(other_token),
        "case {case}: expected the sentence to state one vocabulary only, but it carries \
         {other_token:?}: {actual:?}"
    );
}

/// A domain name of the modelled shape (`^[a-z][a-z0-9\-]+$`, 3..28) for one row.
fn domain_name(prefix: &str, row: usize) -> String {
    format!("{prefix}-{row}")
}

#[tokio::test]
async fn a_tier_refusal_names_the_type_in_the_legacy_vocabulary_on_create() {
    let emulator = Emulator::new();

    for (index, row) in rows().into_iter().enumerate() {
        let name = domain_name("tier-vocabulary", index);
        let case = format!("CreateDomain({name}, {})", row.case);
        let answer = emulator
            .create(json!({
                "DomainName": name,
                "EngineVersion": row.offering_release,
                "ClusterConfig": row.tier_cluster,
            }))
            .await;
        assert_refused(&answer, &legacy(row.instance_type), SURFACE_TOKEN, &case);
    }
}

#[tokio::test]
async fn a_tier_refusal_names_the_same_vocabulary_on_update() {
    let emulator = Emulator::new();

    for (index, row) in rows().into_iter().enumerate() {
        let name = domain_name("tier-vocabulary-update", index);
        let created = emulator
            .create(json!({
                "DomainName": name,
                "EngineVersion": row.offering_release,
                "ClusterConfig": { "InstanceType": "m5.large.search", "InstanceCount": 2 },
            }))
            .await;
        assert_eq!(
            created.status, 200,
            "case CreateDomain({name}): expected 200, got {} {:?}",
            created.status, created.body
        );
        // One change of a domain at a time: the change the create started has to have
        // landed before an update can start another. The case waits for THAT condition.
        settled_domain(&emulator, &name).await;

        let case = format!("UpdateDomainConfig({name}, {})", row.case);
        let answer = emulator
            .update_config(&name, json!({ "ClusterConfig": row.tier_cluster }))
            .await;
        assert_refused(&answer, &legacy(row.instance_type), SURFACE_TOKEN, &case);
    }
}

#[tokio::test]
async fn a_release_refusal_echoes_the_requests_own_spelling() {
    let emulator = Emulator::new();

    for (index, row) in rows().into_iter().enumerate() {
        // The same instance type, in the same member, on a release that does not offer it:
        // the release gate answers before the tier gate, so this is the release's refusal.
        let name = domain_name("release-vocabulary", index);
        let case = format!(
            "CreateDomain({name}, {}, {})",
            row.unoffered_release, row.instance_type
        );
        let answer = emulator
            .create(json!({
                "DomainName": name,
                "EngineVersion": row.unoffered_release,
                "ClusterConfig": { "InstanceType": row.instance_type, "InstanceCount": 2 },
            }))
            .await;
        assert_refused(&answer, row.instance_type, LEGACY_TOKEN, &case);

        // `DescribeInstanceTypeLimits` pairs the same two by URI label, so the release's
        // refusal is reached from a read as well as from a configuration.
        let case = format!(
            "DescribeInstanceTypeLimits({}, {})",
            row.unoffered_release, row.instance_type
        );
        let read = emulator
            .call(
                "GET",
                &format!(
                    "{PREFIX}/opensearch/instanceTypeLimits/{}/{}",
                    row.unoffered_release, row.instance_type
                ),
                None,
            )
            .await;
        assert_refused(&read, row.instance_type, LEGACY_TOKEN, &case);
    }
}
