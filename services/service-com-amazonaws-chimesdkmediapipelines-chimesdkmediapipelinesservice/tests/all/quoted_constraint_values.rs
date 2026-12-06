// SPDX-License-Identifier: CC0-1.0

//! The VALUE half of a boundary constraint refusal's clause, end to end over HTTP.
//!
//! The wire harness is the pool lifecycle suite's ([`crate::kinesis_video_stream_pool_lifecycle`]):
//! one `MultiServiceRouter` with this service mounted on one shared engine, so every
//! assertion here is about the emulator's HTTP behaviour rather than an internal helper.
//!
//! The RULE pinned here, one level above the recorded case (one member, one operation):
//!
//! > A clause of a boundary constraint refusal states the value the request CARRIED for the
//! > member it is about — `Value '<value>' at '<member path>' failed to satisfy constraint:
//! > <requirement>` — whatever shape that member targets, including a shape the model marks
//! > `@sensitive`, whatever binding carried the value and whichever constraint class it
//! > broke. Where the request carried no value for the member at all the clause states the
//! > absence (`Value null at …`), because there is nothing to quote.
//!
//! The rows span what the rule generalises over: the SHAPE the member targets (the
//! `@sensitive` `Arn` and `ClientRequestToken`, and non-sensitive shapes beside them), the
//! OPERATION and the BINDING the value arrived in (a JSON body member, a URI path label), the
//! CONSTRAINT CLASS broken (a `@pattern`, both ends of a `@length`), the FORM of the rejected
//! value (an empty one, one past the framework's own 256-byte echo ceiling) and how many
//! constraints one value breaks at once.

use serde_json::{json, Value};

use crate::kinesis_video_stream_pool_lifecycle::{encode_label, Emulator, Response};

/// The routes the rows drive, from `smithy_query(query="digest")`.
const CONFIGURATIONS: &str = "/media-insights-pipeline-configurations";
const POOLS: &str = "/media-pipeline-kinesis-video-stream-pools";
const PIPELINES: &str = "/sdk-media-pipelines";

/// The pipeline a task route addresses. Its `Identifier` label targets `NonEmptyString`
/// (`@pattern` `\S`), which this value satisfies, so what a row exercises is the member under
/// test alone.
const PIPELINE_IDENTIFIER: &str = "any-media-insights-pipeline";

/// Where a speaker-search task is started and stopped
/// (`smithy_query(query="operation",operation="StartSpeakerSearchTask,StopSpeakerSearchTask")`).
fn start_speaker_search_task() -> String {
    format!("/media-insights-pipelines/{PIPELINE_IDENTIFIER}/speaker-search-tasks?operation=start")
}

/// The expression values of the `@sensitive` `Arn` shape must match, as this service quotes
/// it. Source: `smithy_query(query="shape",shape="Arn")` — `@length` 1..1024, `@pattern`
/// `^arn[\/\:\-\_\.a-zA-Z0-9]+$`, `@sensitive`.
const ARN_PATTERN: &str = r"^arn[\/\:\-\_\.a-zA-Z0-9]+$";

/// The same for the `@sensitive` `ClientRequestToken` shape
/// (`smithy_query(query="shape",shape="ClientRequestToken")` — `@length` 2..64, `@pattern`
/// `^[-_a-zA-Z0-9]*$`, `@sensitive`), and the requirements of both ends of its `@length`.
const TOKEN_PATTERN: &str = "^[-_a-zA-Z0-9]*$";
const TOKEN_AT_LEAST_2: &str = "Member must have length greater than or equal to 2";
const TOKEN_AT_MOST_64: &str = "Member must have length less than or equal to 64";

/// The expression `KinesisVideoStreamPoolName` values must match, a shape carrying no
/// `@sensitive` trait — the contrast row for the rule.
const POOL_NAME_PATTERN: &str = "^[0-9a-zA-Z._-]+$";

/// The expression this service publishes for its `GuidString` identifier shape (the bare
/// grammar, see `crate::published_pattern_message`), whose members are URI path labels.
const GUID_PATTERN: &str = r"[a-fA-F0-9]{8}(?:-[a-fA-F0-9]{4}){3}-[a-fA-F0-9]{12}";

/// The requirement a `@length` minimum of 1 is stated with, as `Arn` declares it.
const ARN_AT_LEAST_1: &str = "Member must have length greater than or equal to 1";

/// The wire error-shape name restJson1 resolves from `x-amzn-errortype` for a boundary
/// refusal.
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// How long a value has to be for the framework's own constraint walk to elide it as it
/// records a violation (`vendor/smithy-schema-server/src/constraints.rs`, `MAX_ECHOED_VALUE`
/// = 256 bytes): the rows below stay inside it, and one row past it has its own test.
const FRAMEWORK_ECHO_CEILING: usize = 256;

/// The tags a tagging call carries, valid so that the row exercises its ARN member alone.
fn one_tag() -> Value {
    json!([{ "Key": "owner", "Value": "sim2real" }])
}

/// AWS's envelope over the clauses of one refusal.
fn envelope(clauses: &[String]) -> String {
    match clauses {
        [single] => format!("1 validation error detected: {single}"),
        many => format!(
            "{} validation errors detected: {}",
            many.len(),
            many.join("; ")
        ),
    }
}

/// The clause a violation is stated with: the submitted value, the member's wire path and the
/// requirement it broke.
fn clause(value: &str, member: &str, requirement: &str) -> String {
    format!("Value '{value}' at '{member}' failed to satisfy constraint: {requirement}")
}

/// The requirement half of a `@pattern` clause.
fn pattern_requirement(pattern: &str) -> String {
    format!("Member must satisfy regular expression pattern: {pattern}")
}

/// The `message` of an error answer, whichever casing the layer that produced it spells.
fn message_of(response: &Response) -> String {
    response
        .body
        .pointer("/message")
        .or_else(|| response.body.pointer("/Message"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// Assert `response` is the boundary's refusal and hand back its message.
fn boundary_message(case: &str, response: &Response) -> String {
    assert_eq!(
        response.status, 400,
        "case {case:?}: expected 400, got {} body {:?}",
        response.status, response.body
    );
    assert_eq!(
        response.error_code(),
        VALIDATION_EXCEPTION,
        "case {case:?}: expected the boundary's error code, got {:?}",
        response.body
    );
    message_of(response)
}

/// An otherwise valid create body for a configuration, with `member` set to `value`.
fn configuration_with(member: &str, value: &str) -> Value {
    let mut body = json!({
        "MediaInsightsPipelineConfigurationName": "valid-name",
        "ResourceAccessRoleArn": "arn:aws:iam::000000000000:role/insights",
        "Elements": [{
            "Type": "AmazonTranscribeProcessor",
            "AmazonTranscribeProcessorConfiguration": { "LanguageCode": "en-US" },
        }],
    });
    body[member] = json!(value);
    body
}

/// The values the `Arn` expression excludes, differing along what the rule generalises over:
/// a space inside an otherwise well-formed ARN, a value that does not open with `arn`, a
/// character outside the admitted class, and a long value (inside the shape's
/// 1024-character `@length`, and inside the framework's echo ceiling).
fn rejected_arns() -> Vec<String> {
    vec![
        "arn:voice profile domain".to_string(),
        "not-an-arn".to_string(),
        "arn:aws:chime:us-west-2:000000000000:voice-profile-domain/with#hash".to_string(),
        format!("arn:{} trailing", "a".repeat(FRAMEWORK_ECHO_CEILING / 2)),
    ]
}

/// RULE: a clause about a member whose shape the model marks `@sensitive` quotes the value the
/// request carried, exactly as it does for every other member — for both `@sensitive` shapes
/// of this model, on more than one operation, and for every constraint class their members
/// can break.
#[tokio::test]
async fn a_sensitive_members_clause_quotes_the_submitted_value() {
    let emulator = Emulator::new();

    for value in rejected_arns() {
        let expected = envelope(&[clause(
            &value,
            "voiceProfileDomainArn",
            &pattern_requirement(ARN_PATTERN),
        )]);
        let case = format!("StartSpeakerSearchTask / {} characters", value.len());
        let refused = emulator
            .call(
                "POST",
                &start_speaker_search_task(),
                Some(json!({ "VoiceProfileDomainArn": value })),
            )
            .await;
        let message = boundary_message(&case, &refused);
        assert_eq!(
            message, expected,
            "case {case:?}: expected the submitted value quoted, got {message:?}"
        );

        // The same shape at another member, on another operation, in another body.
        let expected = envelope(&[clause(
            &value,
            "resourceAccessRoleArn",
            &pattern_requirement(ARN_PATTERN),
        )]);
        let case = format!(
            "CreateMediaInsightsPipelineConfiguration / {} characters",
            value.len()
        );
        let refused = emulator
            .call(
                "POST",
                CONFIGURATIONS,
                Some(configuration_with("ResourceAccessRoleArn", &value)),
            )
            .await;
        let message = boundary_message(&case, &refused);
        assert_eq!(
            message, expected,
            "case {case:?}: expected the submitted value quoted, got {message:?}"
        );
    }

    // The other `@sensitive` shape of this model, and both of the constraint classes its
    // members can break.
    for (case, token, requirement) in [
        (
            "a token outside its expression",
            "bad token".to_string(),
            pattern_requirement(TOKEN_PATTERN),
        ),
        (
            "a token under its length minimum",
            "a".to_string(),
            TOKEN_AT_LEAST_2.to_string(),
        ),
        (
            "a token over its length maximum",
            "a".repeat(65),
            TOKEN_AT_MOST_64.to_string(),
        ),
    ] {
        let refused = emulator
            .call(
                "POST",
                CONFIGURATIONS,
                Some(configuration_with("ClientRequestToken", &token)),
            )
            .await;
        let message = boundary_message(case, &refused);
        assert_eq!(
            message,
            envelope(&[clause(&token, "clientRequestToken", &requirement)]),
            "case {case:?}: expected the submitted value quoted, got {message:?}"
        );
    }
}

/// RULE: the value half is the same for a member whose shape carries no `@sensitive` trait and
/// whatever binding carried the value — a JSON body member, a URI path label — so one API
/// states one sentence.
#[tokio::test]
async fn the_same_value_half_is_stated_at_every_binding() {
    let emulator = Emulator::new();

    // A body member of a non-sensitive shape.
    let case = "a pool name outside its expression";
    let refused = emulator
        .call(
            "POST",
            POOLS,
            Some(json!({
                "PoolName": "pool name",
                "StreamConfiguration": { "Region": "us-west-2", "DataRetentionInHours": 2 },
            })),
        )
        .await;
    let message = boundary_message(case, &refused);
    assert_eq!(
        message,
        envelope(&[clause(
            "pool name",
            "poolName",
            &pattern_requirement(POOL_NAME_PATTERN)
        )]),
        "case {case:?}: expected the submitted value quoted, got {message:?}"
    );

    // A URI path label, on the operation the recorded refusal was taken from.
    let rejected = "sim2real-pipeline-id-that-is-no-guid";
    let case = "a pipeline id that is no GUID";
    let refused = emulator
        .call(
            "DELETE",
            &format!("{PIPELINES}/{}", encode_label(rejected)),
            None,
        )
        .await;
    let message = boundary_message(case, &refused);
    assert_eq!(
        message,
        envelope(&[clause(
            rejected,
            "mediaPipelineId",
            &pattern_requirement(GUID_PATTERN)
        )]),
        "case {case:?}: expected the submitted value quoted, got {message:?}"
    );
}

/// RULE (the length half of the same rule): a value the framework's own walk ELIDED as it
/// recorded the violation — one longer than its 256-byte echo ceiling — is quoted in full, the
/// elision marker being wire text the service never emits.
#[tokio::test]
async fn a_value_past_the_frameworks_echo_ceiling_is_quoted_in_full() {
    let emulator = Emulator::new();
    // `TagResource$ResourceARN` targets `AmazonResourceName`
    // (`smithy_query(query="operation",operation="TagResource")` — `@length` 1..1011, the
    // same expression as `Arn`), so a value well past the ceiling is still inside its
    // `@length` and breaks the expression alone.
    let rejected = format!("arn:{} trailing", "a".repeat(FRAMEWORK_ECHO_CEILING + 64));
    let case = "an over-long ARN at a tagging call";
    let refused = emulator
        .call(
            "POST",
            "/tags?operation=tag-resource",
            Some(json!({ "ResourceARN": rejected, "Tags": one_tag() })),
        )
        .await;
    let message = boundary_message(case, &refused);
    assert_eq!(
        message,
        envelope(&[clause(
            &rejected,
            "resourceARN",
            &pattern_requirement(ARN_PATTERN)
        )]),
        "case {case:?}: expected the whole submitted value quoted, got {message:?}"
    );
    assert!(
        !message.contains("bytes]"),
        "case {case:?}: expected no elision marker, got {message:?}"
    );
}

/// RULE (the edges of the same rule): a value with no content at all is quoted as the empty
/// value it was, once per constraint it broke, and a member the request carried NO value for
/// is stated as the absence it is — there being nothing submitted to quote.
#[tokio::test]
async fn an_empty_value_is_quoted_and_an_absent_one_is_not() {
    let emulator = Emulator::new();

    // An empty `@sensitive` ARN breaks both its `@length` minimum and its expression: two
    // clauses, each quoting the empty value the request carried.
    let case = "an empty ARN";
    let refused = emulator
        .call(
            "POST",
            &start_speaker_search_task(),
            Some(json!({ "VoiceProfileDomainArn": "" })),
        )
        .await;
    let message = boundary_message(case, &refused);
    assert!(
        message.starts_with("2 validation errors detected: "),
        "case {case:?}: expected AWS's plural envelope, got {message:?}"
    );
    for requirement in [
        ARN_AT_LEAST_1.to_string(),
        pattern_requirement(ARN_PATTERN),
    ] {
        let stated = clause("", "voiceProfileDomainArn", &requirement);
        assert!(
            message.contains(&stated),
            "case {case:?}: expected the clause {stated:?}, got {message:?}"
        );
    }

    // The same member left out entirely: the clause states the absence, not a value.
    let case = "an absent required ARN";
    let refused = emulator
        .call("POST", &start_speaker_search_task(), Some(json!({})))
        .await;
    let message = boundary_message(case, &refused);
    assert_eq!(
        message,
        envelope(&["Value null at 'voiceProfileDomainArn' failed to satisfy constraint: Member \
                    must not be null"
            .to_string()]),
        "case {case:?}: expected the absence stated, got {message:?}"
    );
}
