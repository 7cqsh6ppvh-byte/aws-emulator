// SPDX-License-Identifier: CC0-1.0

//! The FORM of the identifier Config assigns a resource evaluation's execution, and
//! that the identifier is a key rather than a format.
//!
//! Three rules are pinned here, each over a table of inputs rather than one case:
//!
//! 1. the `ResourceEvaluationId` a started execution is reported under is a uuid in the
//!    canonical hyphenated `8-4-4-4-12` lowercase-hexadecimal form AWS publishes a uuid
//!    in, inside the modelled 1..128 length, whatever the start request carried;
//! 2. that exact text is what keys the execution: every read of the evaluation echoes
//!    it character for character, and a retry under the same `ClientToken` answers with
//!    the same id rather than a second one;
//! 3. the id is DRAWN per execution — two executions started with identical parameters
//!    are reported under different ids, and an id of the right form that no execution
//!    was started under names no evaluation.
//!
//! The harness (`Emulator`) is the one `config_setup_and_rule_loop` already builds;
//! every case drives the emulator the way a client does, through the
//! `MultiServiceRouter`.

use std::collections::BTreeSet;

use serde_json::{json, Value};
use service_com_amazonaws_configservice_starlingdoveservice::state::UUID_GROUPS;

use crate::config_setup_and_rule_loop::Emulator;

/// The only `EvaluationMode` this operation runs an evaluation in, from
/// `smithy_query(query="operation", operation="StartResourceEvaluation")`.
const PROACTIVE: &str = "PROACTIVE";

/// The modelled maximum length of `ResourceEvaluationId`
/// (`smithy_query(query="operation", operation="StartResourceEvaluation")`: length
/// 1..128, no pattern).
const RESOURCE_EVALUATION_ID_MAX_LENGTH: usize = 128;

/// A `ClientToken` at the modelled minimum width (`ClientToken` is 64..256 characters,
/// from the same query), seeded so no two rows share one token.
fn client_token(seed: &str) -> String {
    format!("{seed:0<64}")
}

/// Refuse `id` unless it is written in the canonical hyphenated uuid form: the
/// [`UUID_GROUPS`] widths of lowercase hexadecimal digits, no whitespace, and inside the
/// length the model bounds the member by — naming `case` and the `member` it was read
/// from.
fn assert_uuid_form(case: &str, member: &str, id: &str) {
    let widths: Vec<usize> = id.split('-').map(|group| group.chars().count()).collect();
    assert_eq!(
        widths.as_slice(),
        UUID_GROUPS.as_slice(),
        "case {case:?}: expected {member} written in the uuid groups {UUID_GROUPS:?}, \
         got {id:?}"
    );
    assert!(
        id.chars().all(|character| character == '-'
            || (character.is_ascii_hexdigit() && !character.is_ascii_uppercase())),
        "case {case:?}: expected {member} spelled in lowercase hexadecimal and hyphens, \
         got {id:?}"
    );
    assert!(
        (1..=RESOURCE_EVALUATION_ID_MAX_LENGTH).contains(&id.chars().count()),
        "case {case:?}: expected {member} inside the modelled \
         1..{RESOURCE_EVALUATION_ID_MAX_LENGTH} length, got {id:?}"
    );
    assert!(
        !id.chars().any(char::is_whitespace),
        "case {case:?}: expected {member} to carry no whitespace, got {id:?}"
    );
}

/// The `ResourceEvaluationId` a `StartResourceEvaluation` of `request` is reported
/// under.
async fn start(emulator: &Emulator, case: &str, request: &Value) -> String {
    let started = emulator.ok("StartResourceEvaluation", request).await;
    started["ResourceEvaluationId"]
        .as_str()
        .unwrap_or_else(|| {
            panic!("case {case:?}: expected a ResourceEvaluationId, got {started}")
        })
        .to_string()
}

#[tokio::test]
async fn a_started_resource_evaluation_is_reported_under_a_canonical_uuid() {
    // Rows differ along the shape of the START request — the resource type and the size
    // and nesting of its configuration document, whether a deployment context is named,
    // the timeout (unset, the default-selecting zero, and an explicit span), whether a
    // schema type is named and whether a client token is carried — because the form of
    // the id Config assigns is a property of the service, not of the request.
    let cases: [(&str, Value); 6] = [
        (
            "a bare resource definition",
            json!({
                "EvaluationMode": PROACTIVE,
                "ResourceDetails": {
                    "ResourceId": "id-form-bare",
                    "ResourceType": "AWS::S3::Bucket",
                    "ResourceConfiguration": "{}",
                },
            }),
        ),
        (
            "a nested configuration document",
            json!({
                "EvaluationMode": PROACTIVE,
                "ResourceDetails": {
                    "ResourceId": "id-form-nested",
                    "ResourceType": "AWS::DynamoDB::Table",
                    "ResourceConfiguration": "{\"TableName\":\"t\",\"KeySchema\":[{\"AttributeName\":\"pk\",\"KeyType\":\"HASH\"}]}",
                },
            }),
        ),
        (
            "an evaluation inside a deployment context",
            json!({
                "EvaluationMode": PROACTIVE,
                "ResourceDetails": {
                    "ResourceId": "id-form-context",
                    "ResourceType": "AWS::EC2::Volume",
                    "ResourceConfiguration": "{\"Size\":8}",
                },
                "EvaluationContext": { "EvaluationContextIdentifier": "deployment-7" },
            }),
        ),
        (
            "an evaluation whose timeout selects the default",
            json!({
                "EvaluationMode": PROACTIVE,
                "ResourceDetails": {
                    "ResourceId": "id-form-default-timeout",
                    "ResourceType": "AWS::S3::Bucket",
                    "ResourceConfiguration": "{\"VersioningConfiguration\":{\"Status\":\"Enabled\"}}",
                },
                "EvaluationTimeout": 0,
            }),
        ),
        (
            "an evaluation with an explicit timeout and schema type",
            json!({
                "EvaluationMode": PROACTIVE,
                "ResourceDetails": {
                    "ResourceId": "id-form-explicit-timeout",
                    "ResourceType": "AWS::S3::Bucket",
                    "ResourceConfiguration": "{}",
                    "ResourceConfigurationSchemaType": "CFN_RESOURCE_SCHEMA",
                },
                "EvaluationTimeout": 3600,
            }),
        ),
        (
            "an evaluation of a third-party resource type under a client token",
            json!({
                "EvaluationMode": PROACTIVE,
                "ResourceDetails": {
                    "ResourceId": "id-form-extension",
                    "ResourceType": "MyOrg::MyService::MyResource",
                    "ResourceConfiguration": "{\"Property\":\"value\"}",
                },
                "ClientToken": client_token("id-form-token"),
            }),
        ),
    ];

    for (case, request) in cases {
        let emulator = Emulator::new();
        let id = start(&emulator, case, &request).await;
        assert_uuid_form(case, "ResourceEvaluationId", &id);

        // The evaluation is KEYED by that exact text: every read of it echoes the same
        // characters back.
        let summary = emulator
            .ok(
                "GetResourceEvaluationSummary",
                &json!({ "ResourceEvaluationId": id }),
            )
            .await;
        assert_eq!(
            summary["ResourceEvaluationId"].as_str(),
            Some(id.as_str()),
            "case {case:?}: expected the summary to echo the assigned id, got {summary}"
        );
        let listed = emulator.ok("ListResourceEvaluations", &json!({})).await;
        let ids: Vec<&str> = listed["ResourceEvaluations"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: expected a listing, got {listed}"))
            .iter()
            .filter_map(|entry| entry["ResourceEvaluationId"].as_str())
            .collect();
        assert_eq!(
            ids,
            vec![id.as_str()],
            "case {case:?}: expected the listing to report the assigned id, got {listed}"
        );
        // The compliance report keyed by the execution resolves the same id, so the id
        // a client round-trips is the one every path accepts.
        let details = emulator
            .ok(
                "GetComplianceDetailsByResource",
                &json!({ "ResourceEvaluationId": id }),
            )
            .await;
        assert!(
            details.is_object(),
            "case {case:?}: expected a compliance report for the assigned id, got {details}"
        );

        // A retry under the token the evaluation was started with performs no further
        // actions: the SAME id comes back, and nothing new is listed.
        if request.get("ClientToken").is_some() {
            let again = start(&emulator, case, &request).await;
            assert_eq!(
                again, id,
                "case {case:?}: expected the retry to answer with the started id, got \
                 {again:?}"
            );
            let listed_again = emulator.ok("ListResourceEvaluations", &json!({})).await;
            assert_eq!(
                listed_again, listed,
                "case {case:?}: expected the retry to start no second evaluation, got \
                 {listed_again}"
            );
        }
    }
}

#[tokio::test]
async fn a_resource_evaluation_id_is_drawn_for_every_execution_and_keys_only_it() {
    // One account, several executions started with IDENTICAL parameters apart from the
    // client token that makes each a new request: the ids differ, so none of them is
    // derived from the request or from how many have been started.
    const EXECUTIONS: usize = 8;

    let emulator = Emulator::new();
    let mut ids: Vec<String> = Vec::new();
    for ordinal in 0..EXECUTIONS {
        let case = format!("execution {ordinal}");
        let id = start(
            &emulator,
            &case,
            &json!({
                "EvaluationMode": PROACTIVE,
                "ResourceDetails": {
                    "ResourceId": "id-draw-probe",
                    "ResourceType": "AWS::S3::Bucket",
                    "ResourceConfiguration": "{}",
                },
                "ClientToken": client_token(&format!("id-draw-{ordinal}-")),
            }),
        )
        .await;
        assert_uuid_form(&case, "ResourceEvaluationId", &id);
        ids.push(id);
    }

    let distinct: BTreeSet<&String> = ids.iter().collect();
    assert_eq!(
        distinct.len(),
        EXECUTIONS,
        "expected {EXECUTIONS} distinct ids across executions started with the same \
         parameters, got {ids:?}"
    );
    // A counter-derived id of a fixed width shares its leading characters across a run
    // of draws; a drawn one does not.
    let leading: BTreeSet<char> = ids.iter().filter_map(|id| id.chars().next()).collect();
    assert!(
        leading.len() > 1,
        "expected the assigned ids to vary from their first character, got {ids:?}"
    );

    // An id of the right form that no execution was started under names no evaluation:
    // the id is a KEY the service assigned, not merely a shape it accepts. Neither probe
    // is a uuid a draw can produce (a drawn one carries its version and variant digits),
    // so neither can collide with an id this account holds.
    for (case, unknown) in [
        (
            "an all-zero id of the same form",
            "00000000-0000-0000-0000-000000000000",
        ),
        (
            "an all-f id of the same form",
            "ffffffff-ffff-ffff-ffff-ffffffffffff",
        ),
    ] {
        assert_uuid_form(case, "the probe id", unknown);
        assert!(
            !ids.iter().any(|id| id == unknown),
            "case {case:?}: the probe must name no started execution, got {unknown:?}"
        );
        let (status, code) = emulator
            .refused(
                "GetResourceEvaluationSummary",
                &json!({ "ResourceEvaluationId": unknown }),
            )
            .await;
        assert_eq!(
            (status, code.as_str()),
            (400, "ResourceNotFoundException"),
            "case {case:?}: expected the unknown id to be refused as not found, got \
             {status} and {code:?}"
        );
    }
}
