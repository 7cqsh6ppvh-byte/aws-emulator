// SPDX-License-Identifier: CC0-1.0

//! How the AUTOMATION plane words a request the boundary refused: which clauses state the
//! value the caller sent, which value set a filter key's clause lists, where a constraint
//! broken by one element of a filter's values is stated, and the one sentence a target
//! map's value is judged by.
//!
//! Every case goes through the front door a client uses — `POST /` with
//! `X-Amz-Target: AmazonSSM.<Operation>` and an `awsJson1_1` body, dispatched by the
//! multi-service router (`OPERATIONS.md`, "Wire protocol").
//!
//! The suites are TABLES: each row is one input along the axis the rule generalises over —
//! the operation, the member, the constraint class, which bound of a band was broken, the
//! length of the value — rather than the one request a recorded unit happened to make.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every request signs for.
const REGION: &str = "us-west-2";

/// The `X-Amz-Target` prefix from the crate's `OPERATIONS.md` wire-protocol section.
const TARGET_PREFIX: &str = "AmazonSSM";

/// The error code every refusal of a broken constraint travels with.
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// A well-formed `AutomationExecutionId` (the modelled length is exactly 36) no execution
/// was ever minted under, so a request that has to name one names something well formed.
const UNKNOWN_EXECUTION_ID: &str = "11111111-2222-3333-4444-555555555555";

/// The expression the service publishes for an idempotency token — the model's
/// `^[a-fA-F0-9]{8}-[a-fA-F0-9]{4}-[a-fA-F0-9]{4}-[a-fA-F0-9]{4}-[a-fA-F0-9]{12}$`
/// (`smithy_query(query="operation",operation="StartAutomationExecution")`) without the
/// whole-value pair the model wraps it in.
const CLIENT_TOKEN_PATTERN: &str =
    "[a-fA-F0-9]{8}-[a-fA-F0-9]{4}-[a-fA-F0-9]{4}-[a-fA-F0-9]{4}-[a-fA-F0-9]{12}";

/// `com.amazonaws.ssm#AutomationExecutionFilterValue` and
/// `com.amazonaws.ssm#StepExecutionFilterValue` are both `length 1..150`
/// (`smithy_query(query="shape",shape="AutomationExecutionFilterValue,StepExecutionFilterValue")`),
/// which is the band a clause stated at the VALUES member nests.
const FILTER_VALUE_MAX_LENGTH: usize = 150;

/// `com.amazonaws.ssm#TargetMapValue` is `length 1..50`
/// (`smithy_query(query="shape",shape="TargetMapValue")`).
const TARGET_MAP_VALUE_MAX_LENGTH: usize = 50;

/// The one sentence a `TargetMap` value outside that band is refused with, wherever the map
/// is carried.
const TARGET_MAP_VALUE_SENTENCE: &str =
    "Member of TargetMap value must have length less than or equal to 50 and greater than 0";

/// The value set a refusal of an `AutomationExecutionFilterKey` lists: the fourteen keys the
/// service accepts, in the order it lists them.
const AUTOMATION_EXECUTION_FILTER_KEY_SET: &str =
    "OpsItemId, TargetResourceGroup, ScheduledTimeAfter, AutomationSubtype, TagKey, \
     ParentExecutionId, ExecutionStatus, StartTimeAfter, StartTimeBefore, CurrentAction, \
     AutomationType, ExecutionId, DocumentNamePrefix, ScheduledTimeBefore";

/// A router with just this service mounted.
fn service() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // Signatures are not what these tests are about; the router still reads the SigV4
    // credential scope below, which is where the Region comes from.
    router.set_request_authentication(false);
    router.register_service(service_com_amazonaws_ssm_amazonssm::EmulatedService::new(engine));
    router
}

/// Call `operation`, returning `(status, body)`.
async fn call(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("{TARGET_PREFIX}.{operation}"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDTEST/20240101/{REGION}/ssm/aws4_request, \
                 SignedHeaders=host;x-amz-target, Signature=0000"
            ),
        )
        .body(Bytes::from(
            serde_json::to_vec(body).expect("the request body serializes"),
        ))
        .expect("a valid test request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let error_type = response
        .headers()
        .get("x-amzn-errortype")
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    let raw = response.into_body();
    let mut parsed: Value = if raw.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&raw)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&raw).to_string()))
    };
    if let (Some(error_type), Value::Object(map)) = (error_type, &mut parsed) {
        map.entry("__type")
            .or_insert_with(|| Value::String(error_type));
    }
    (status, parsed)
}

/// The wire error code of a failure body (`__type`, without its namespace).
fn error_code(body: &Value) -> String {
    let rendered = body["__type"].as_str().unwrap_or("<no __type>");
    rendered
        .split('#')
        .next_back()
        .unwrap_or(rendered)
        .to_string()
}

/// The refusal message of a failure body.
fn error_message(body: &Value) -> String {
    body["message"]
        .as_str()
        .or_else(|| body["Message"].as_str())
        .unwrap_or("<no message>")
        .to_string()
}

/// RULE: the three AUTOMATION entry points state the member a clause is about and the
/// requirement it broke, and NOTHING of what the caller sent — over every constraint class
/// recorded behaviour pins for them: a length band, an expression and an enumerated type.
///
/// The rows differ along the operation, the member, the constraint class and, for the token,
/// which bound of its fixed length was broken; none of the submitted values may appear in
/// the message.
#[tokio::test]
async fn an_automation_refusal_states_the_member_and_not_the_value() {
    let router = service();
    let short_token = "5a6b7c8d-9e0f-4a1b-8c2d-b2dd55defcf";
    let long_token = "5a6b7c8d-9e0f-4a1b-8c2d-b2dd55defcfab";
    let not_hexadecimal = "zzzzzzzz-9e0f-4a1b-8c2d-b2dd55defcfa";

    // (case, operation, body, the submitted value no clause may quote, the whole message)
    let rows: Vec<(&str, &str, Value, String, String)> = vec![
        (
            "a token one character short of the length its shape fixes",
            "StartAutomationExecution",
            json!({"DocumentName": "AWS-StartEC2Instance", "ClientToken": short_token}),
            short_token.to_string(),
            format!(
                "2 validation errors detected: Value at 'clientToken' failed to satisfy \
                 constraint: Member must have length greater than or equal to 36; Value at \
                 'clientToken' failed to satisfy constraint: Member must satisfy regular \
                 expression pattern: {CLIENT_TOKEN_PATTERN}"
            ),
        ),
        (
            "a token one character past it",
            "StartAutomationExecution",
            json!({"DocumentName": "AWS-StartEC2Instance", "ClientToken": long_token}),
            long_token.to_string(),
            format!(
                "2 validation errors detected: Value at 'clientToken' failed to satisfy \
                 constraint: Member must have length less than or equal to 36; Value at \
                 'clientToken' failed to satisfy constraint: Member must satisfy regular \
                 expression pattern: {CLIENT_TOKEN_PATTERN}"
            ),
        ),
        (
            "a token of the right length outside the UUID expression",
            "StartAutomationExecution",
            json!({"DocumentName": "AWS-StartEC2Instance", "ClientToken": not_hexadecimal}),
            not_hexadecimal.to_string(),
            format!(
                "1 validation error detected: Value at 'clientToken' failed to satisfy \
                 constraint: Member must satisfy regular expression pattern: \
                 {CLIENT_TOKEN_PATTERN}"
            ),
        ),
        (
            "a stop type outside its enumerated type",
            "StopAutomationExecution",
            json!({"AutomationExecutionId": UNKNOWN_EXECUTION_ID, "Type": "Pause"}),
            "Pause".to_string(),
            "1 validation error detected: Value at 'type' failed to satisfy constraint: \
             Member must satisfy enum value set: [Complete, Cancel]"
                .to_string(),
        ),
        (
            "another value outside the same type, which states the same set",
            "StopAutomationExecution",
            json!({"AutomationExecutionId": UNKNOWN_EXECUTION_ID, "Type": "complete"}),
            "complete".to_string(),
            "1 validation error detected: Value at 'type' failed to satisfy constraint: \
             Member must satisfy enum value set: [Complete, Cancel]"
                .to_string(),
        ),
        (
            "an execution filter key outside its enumerated type",
            "DescribeAutomationExecutions",
            json!({"Filters": [{"Key": "DocumentName", "Values": ["AWS-StartEC2Instance"]}]}),
            "DocumentName".to_string(),
            format!(
                "1 validation error detected: Value at 'filters.1.member.key' failed to \
                 satisfy constraint: Member must satisfy enum value set: \
                 [{AUTOMATION_EXECUTION_FILTER_KEY_SET}]"
            ),
        ),
        (
            "a filter key in a later list position, stated at that position",
            "DescribeAutomationExecutions",
            json!({
                "Filters": [
                    {"Key": "ExecutionId", "Values": [UNKNOWN_EXECUTION_ID]},
                    {"Key": "NotAFilterKey", "Values": ["anything"]},
                ],
            }),
            "NotAFilterKey".to_string(),
            format!(
                "1 validation error detected: Value at 'filters.2.member.key' failed to \
                 satisfy constraint: Member must satisfy enum value set: \
                 [{AUTOMATION_EXECUTION_FILTER_KEY_SET}]"
            ),
        ),
    ];

    for (case, operation, body, submitted, expected) in rows {
        let (status, refused) = call(&router, operation, &body).await;
        let stated = error_message(&refused);
        assert_eq!(
            (status, error_code(&refused).as_str()),
            (400, VALIDATION_EXCEPTION),
            "case {case:?}: expected a 400 {VALIDATION_EXCEPTION}, got {status} with {refused:?}"
        );
        assert_eq!(
            stated, expected,
            "case {case:?}: expected {expected:?}, got {stated:?}"
        );
        // The value half of a clause is `Value '<value>' at '<member>'`, so what must be
        // absent is the QUOTED value rather than the characters of it — a key the listed
        // value set itself spells is still part of the requirement.
        let quoted = format!("Value '{submitted}'");
        assert!(
            !stated.contains(&quoted),
            "case {case:?}: expected no clause to quote {submitted:?}, got {stated:?}"
        );
    }
}

/// RULE: the execution report ACCEPTS every key its filter type admits — including the two
/// scheduled-time keys the published snapshot does not declare — and a value of one of those
/// keys is held to what that key filters.
///
/// The rows differ along the key and, for the scheduled-time keys, whether the value is a
/// timestamp: a key the service accepts is served, and a value that is not one of its own is
/// refused in the service's own words.
#[tokio::test]
async fn the_execution_report_accepts_every_filter_key_its_type_admits() {
    let router = service();

    // (case, the filter, whether the report serves it)
    let rows: &[(&str, &str, &str, bool)] = &[
        (
            "the scheduled-time floor the snapshot does not declare",
            "ScheduledTimeAfter",
            "2024-07-07T00:00:00Z",
            true,
        ),
        (
            "the scheduled-time ceiling beside it",
            "ScheduledTimeBefore",
            "2024-07-07T00:00:00Z",
            true,
        ),
        (
            "the start-time key the snapshot does declare, for comparison",
            "StartTimeAfter",
            "2024-07-07T00:00:00Z",
            true,
        ),
        (
            "a scheduled-time value that is no timestamp at all",
            "ScheduledTimeAfter",
            "not-a-timestamp",
            false,
        ),
        (
            "the same value under the ceiling key",
            "ScheduledTimeBefore",
            "not-a-timestamp",
            false,
        ),
    ];

    for (case, key, value, served) in rows {
        let (status, answered) = call(
            &router,
            "DescribeAutomationExecutions",
            &json!({"Filters": [{"Key": key, "Values": [value]}]}),
        )
        .await;
        if *served {
            assert_eq!(
                status, 200,
                "case {case:?}: expected the key {key:?} to be served, got {status} with \
                 {answered:?}"
            );
            assert_eq!(
                answered["AutomationExecutionMetadataList"],
                json!([]),
                "case {case:?}: expected no execution to carry a scheduled time, got \
                 {answered:?}"
            );
            continue;
        }
        let expected = format!(
            "The following filter value is not valid: {value}. The {key} filter key takes a \
             timestamp, for example 2024-07-07T00:00:00Z."
        );
        let stated = error_message(&answered);
        assert_eq!(
            (status, stated.as_str()),
            (400, expected.as_str()),
            "case {case:?}: expected a 400 stating {expected:?}, got {status} with {answered:?}"
        );
    }
}

/// RULE: a constraint broken by one ELEMENT of an automation report's filter values is
/// stated once at the VALUES member that holds the elements, with the element shape's whole
/// band nested inside it — the ceiling before the floor — and a value INSIDE the band is not
/// refused at all.
///
/// The rows differ along the operation whose filters carry the elements, which bound was
/// broken, and the position of the offending element in the list.
#[tokio::test]
async fn a_filter_values_element_is_refused_at_the_values_member() {
    let router = service();
    let past_the_band = "v".repeat(FILTER_VALUE_MAX_LENGTH + 1);
    let at_the_ceiling = "v".repeat(FILTER_VALUE_MAX_LENGTH);
    let expected = format!(
        "1 validation error detected: Value at 'filters.1.member.values' failed to satisfy \
         constraint: Member must satisfy constraint: [Member must have length less than or \
         equal to {FILTER_VALUE_MAX_LENGTH}, Member must have length greater than or equal \
         to 1]"
    );

    // (case, operation, the filter key, the values the filter carries, whether the request
    // is refused with the clause above)
    let rows: Vec<(&str, &str, &str, Vec<String>, bool)> = vec![
        (
            "a step filter value one character past the band",
            "DescribeAutomationStepExecutions",
            "StepName",
            vec![past_the_band.clone()],
            true,
        ),
        (
            "a step filter value one character short of it",
            "DescribeAutomationStepExecutions",
            "StepName",
            vec![String::new()],
            true,
        ),
        (
            "the offending element in a later list position",
            "DescribeAutomationStepExecutions",
            "StepName",
            vec!["first".to_string(), past_the_band.clone()],
            true,
        ),
        (
            "an execution filter value past the same band",
            "DescribeAutomationExecutions",
            "DocumentNamePrefix",
            vec![past_the_band.clone()],
            true,
        ),
        (
            "an execution filter value short of it",
            "DescribeAutomationExecutions",
            "DocumentNamePrefix",
            vec![String::new()],
            true,
        ),
        (
            "a value AT the ceiling, which breaks nothing",
            "DescribeAutomationExecutions",
            "DocumentNamePrefix",
            vec![at_the_ceiling.clone()],
            false,
        ),
        (
            "the same value at the ceiling under the step report",
            "DescribeAutomationStepExecutions",
            "StepName",
            vec![at_the_ceiling.clone()],
            false,
        ),
    ];

    for (case, operation, key, values, refused) in rows {
        let mut body = json!({"Filters": [{"Key": key, "Values": values}]});
        if operation == "DescribeAutomationStepExecutions" {
            body["AutomationExecutionId"] = json!(UNKNOWN_EXECUTION_ID);
        }
        let (status, answered) = call(&router, operation, &body).await;
        let stated = error_message(&answered);
        if refused {
            assert_eq!(
                (status, stated.as_str()),
                (400, expected.as_str()),
                "case {case:?}: expected a 400 stating {expected:?}, got {status} with \
                 {answered:?}"
            );
            continue;
        }
        assert!(
            !stated.contains("failed to satisfy constraint"),
            "case {case:?}: expected a value inside the band to break no constraint, got \
             {status} with {answered:?}"
        );
    }
}

/// RULE: a `TargetMap` value outside the band its shape declares is refused with ONE
/// sentence naming the shape and both of its bounds — no member path, no position and no
/// value — wherever the map is carried, and a value inside the band is not refused at all.
///
/// The rows differ along the operation carrying the target maps, which bound was broken, the
/// key the map is keyed by and the position of the offending value.
#[tokio::test]
async fn a_target_map_value_outside_its_band_is_refused_by_its_shape() {
    let router = service();
    let past_the_band = "v".repeat(TARGET_MAP_VALUE_MAX_LENGTH + 1);
    let at_the_ceiling = "v".repeat(TARGET_MAP_VALUE_MAX_LENGTH);

    // (case, operation, the target maps, whether the sentence above refuses the request)
    let rows: Vec<(&str, &str, Value, bool)> = vec![
        (
            "a preview's target map value one character past the band",
            "StartExecutionPreview",
            json!([{"Node": [past_the_band.clone()]}]),
            true,
        ),
        (
            "a preview's target map value short of the floor",
            "StartExecutionPreview",
            json!([{"Node": [""]}]),
            true,
        ),
        (
            "the offending value in a later position of the same entry",
            "StartExecutionPreview",
            json!([{"Node": [at_the_ceiling.clone(), past_the_band.clone()]}]),
            true,
        ),
        (
            "a start's target map value past the same band",
            "StartAutomationExecution",
            json!([{"Node": [past_the_band.clone()]}]),
            true,
        ),
        (
            "a start's target map value under another key",
            "StartAutomationExecution",
            json!([{"AnotherParameter": [past_the_band.clone()]}]),
            true,
        ),
        (
            "a value AT the ceiling, which breaks nothing",
            "StartExecutionPreview",
            json!([{"Node": [at_the_ceiling.clone()]}]),
            false,
        ),
        (
            "the same value at the ceiling on a start",
            "StartAutomationExecution",
            json!([{"Node": [at_the_ceiling.clone()]}]),
            false,
        ),
    ];

    for (case, operation, target_maps, refused) in rows {
        // A document name no account holds: what the two operations then answer differs, and
        // neither answer is the sentence this rule is about, so a row that breaks no
        // constraint is told apart from one that does without any runbook being involved.
        let body = if operation == "StartExecutionPreview" {
            json!({
                "DocumentName": "NoRunbookOfThisName",
                "ExecutionInputs": {"Automation": {"TargetMaps": target_maps}},
            })
        } else {
            json!({"DocumentName": "NoRunbookOfThisName", "TargetMaps": target_maps})
        };
        let (status, answered) = call(&router, operation, &body).await;
        let stated = error_message(&answered);
        if refused {
            assert_eq!(
                (status, error_code(&answered).as_str(), stated.as_str()),
                (400, VALIDATION_EXCEPTION, TARGET_MAP_VALUE_SENTENCE),
                "case {case:?}: expected a 400 {VALIDATION_EXCEPTION} stating \
                 {TARGET_MAP_VALUE_SENTENCE:?}, got {status} with {answered:?}"
            );
            continue;
        }
        assert_ne!(
            stated.as_str(),
            TARGET_MAP_VALUE_SENTENCE,
            "case {case:?}: expected a value inside the band to break no constraint, got \
             {status} with {answered:?}"
        );
    }
}
