// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for WHICH refusals of `CreateDomain` are worded as a schema-constraint
//! report, and which are worded in the service's own sentence.
//!
//! Every case drives the real wire path — a `restJson1` HTTP request through the
//! multi-service router into the mounted service — so what is asserted is what a client
//! sees, not what a handler returns. The harness comes from [`super::domain_lifecycle`];
//! this suite adds no second copy of it.
//!
//! The rule under test: the `1 validation error detected: Value '<v>' at '<member>' failed
//! to satisfy constraint: <requirement>` envelope reports a constraint the MODEL declares —
//! a `@length`, `@pattern` or `@range` trait the request boundary enforces. A bound the
//! service enforces ITSELF, on a member whose shape carries no such trait, is refused with
//! that member's OWN sentence instead: reporting it in the envelope would tell a caller its
//! value broke a schema constraint the schema does not carry, and a client matching on
//! AWS's sentence would not recognise the refusal.
//!
//! So the rows span the service-enforced bounds of a domain's configuration — the hour of
//! the daily snapshot, the number of data nodes, the number of warm nodes and a volume's
//! per-volume performance figure, across three error classes — each of which must answer
//! its own sentence and must NOT carry the envelope; and a CONTROL row whose member does
//! carry a modelled constraint, which must still answer the envelope. Each bound's own
//! VALUES are its own suite's business ([`super::snapshot_schedule_hour`],
//! [`super::warm_node_count_bound`], [`super::ebs_performance_bounds`]); what this suite
//! pins is which of the two forms each refusal takes.

use serde_json::{json, Value};

use super::domain_lifecycle::{error_code, Answer, Emulator};

/// The opening clause of the constraint-report envelope — the form a MODELLED constraint
/// violation is reported in. This suite's own statement of it.
const ENVELOPE_OPENING: &str = "validation error detected";

/// One row: what makes it differ from its siblings, the body to create with, the error
/// class the refusal falls in, and the opening of the sentence the service states it in.
struct Row {
    case: &'static str,
    body: Value,
    error: &'static str,
    sentence_opening: &'static str,
}

/// The bounds this service enforces itself, on members whose shapes declare no constraint
/// trait (`smithy_query(query="shape",shape="SnapshotOptions,ClusterConfig,EBSOptions")`):
/// the hour of the daily snapshot, the number of data nodes, the number of warm nodes and a
/// volume's baseline performance figure. Three error classes between them, so the rule is
/// about the WORDING rather than about one modelled error.
fn service_enforced_rows() -> Vec<Row> {
    vec![
        Row {
            case: "an hour no day has",
            body: json!({
                "DomainName": "own-sentence-hour",
                "SnapshotOptions": { "AutomatedSnapshotStartHour": 25 },
            }),
            error: "ValidationException",
            sentence_opening: "AutomatedSnapshotStartHour specified, 25, is not a valid hour",
        },
        Row {
            case: "a cluster with no data node",
            body: json!({
                "DomainName": "own-sentence-nodes",
                "ClusterConfig": { "InstanceType": "m5.large.search", "InstanceCount": 0 },
            }),
            error: "ValidationException",
            sentence_opening: "Instance Count should be greater than",
        },
        Row {
            case: "a warm tier below its node count",
            body: json!({
                "DomainName": "own-sentence-warm",
                "ClusterConfig": {
                    "InstanceType": "m5.large.search",
                    "InstanceCount": 2,
                    "DedicatedMasterEnabled": true,
                    "DedicatedMasterType": "m5.large.search",
                    "DedicatedMasterCount": 3,
                    "WarmEnabled": true,
                    "WarmType": "ultrawarm1.medium.search",
                    "WarmCount": 1,
                },
            }),
            error: "ValidationException",
            sentence_opening: "Warm storage node count must be between",
        },
        Row {
            case: "a volume below its published baseline performance",
            body: json!({
                "DomainName": "own-sentence-iops",
                "EngineVersion": "OpenSearch_2.11",
                "ClusterConfig": { "InstanceType": "t3.small.search", "InstanceCount": 1 },
                "EBSOptions": {
                    "EBSEnabled": true,
                    "VolumeType": "gp3",
                    "VolumeSize": 20,
                    "Iops": 100,
                },
            }),
            error: "LimitExceededException",
            sentence_opening: "IOPS must be between",
        },
    ]
}

/// The error message of an answer, with the case named on failure.
fn message(answer: &Answer, case: &str) -> String {
    answer.body["message"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case}: expected an error message, got {:?}", answer.body))
        .to_owned()
}

#[tokio::test]
async fn a_bound_the_service_enforces_itself_is_stated_in_its_own_sentence() {
    let emulator = Emulator::new();

    for row in service_enforced_rows() {
        let case = format!("CreateDomain({})", row.case);
        let answer = emulator.create(row.body).await;
        assert_eq!(
            error_code(&answer),
            row.error,
            "case {case}: expected {}, got {} {:?}",
            row.error,
            answer.status,
            answer.body
        );
        let actual = message(&answer, &case);
        assert!(
            actual.starts_with(row.sentence_opening),
            "case {case}: expected the sentence to open {:?}, got {actual:?}",
            row.sentence_opening
        );
        assert!(
            !actual.contains(ENVELOPE_OPENING),
            "case {case}: the member declares no modelled constraint, so the refusal must \
             not be reported as one, got {actual:?}"
        );
    }
}

#[tokio::test]
async fn a_modelled_constraint_is_still_reported_in_the_envelope() {
    let emulator = Emulator::new();

    // The control: `DomainName` DOES carry modelled constraints — `@length(3..28)` and
    // `@pattern("^[a-z][a-z0-9\\-]+$")`
    // (`smithy_query(query="shape",shape="DomainName")`) — so a value outside them is a
    // violation of the schema and is reported as one.
    for (case, name) in [
        ("shorter than the modelled minimum", "ab"),
        ("outside the modelled pattern", "Bad_Name"),
    ] {
        let case = format!("CreateDomain({case})");
        let answer = emulator.create(json!({ "DomainName": name })).await;
        assert_eq!(
            answer.status, 400,
            "case {case}: expected HTTP 400, got {} {:?}",
            answer.status, answer.body
        );
        assert_eq!(
            error_code(&answer),
            "ValidationException",
            "case {case}: expected the modelled validation refusal, got {:?}",
            answer.body
        );
        let actual = message(&answer, &case);
        assert!(
            actual.contains(ENVELOPE_OPENING) && actual.contains("domainName"),
            "case {case}: expected the modelled-constraint report naming the member, got \
             {actual:?}"
        );
    }
}
