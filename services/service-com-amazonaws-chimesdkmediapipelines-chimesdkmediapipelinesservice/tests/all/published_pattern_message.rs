// SPDX-License-Identifier: CC0-1.0

//! The EXPRESSION a `@pattern` constraint refusal of this service quotes back, end to end
//! over HTTP.
//!
//! The wire harness is the sibling suite's ([`crate::kinesis_video_stream_pool_lifecycle`]):
//! one `MultiServiceRouter` with this service mounted on one shared engine, so every
//! assertion here is about the emulator's HTTP behaviour rather than an internal helper.
//!
//! The RULE pinned here, one level above the recorded case (one member, one operation):
//!
//! > A clause of a boundary constraint refusal quotes the expression the SERVICE PUBLISHES
//! > for the violated member's shape — reference data about the shape rather than the
//! > modelled expression re-serialized, and not readable off the text, so where two shapes
//! > of one model declare the SAME expression the form follows the member the value arrived
//! > at: the bare grammar without either of the anchors the model wraps it in for this
//! > service's `GuidString` identifier shape, that text less the anchor that CLOSES it for
//! > its media-insights configuration name, and the model's own text for every other — with
//! > the rejected value and the member's lowerCamel wire path taken from the request. A value
//! > breaking SEVERAL constraints at once carries one clause per violation under AWS's plural
//! > envelope.
//!
//! The tables span what the rule generalises over: the SHAPE whose expression is quoted, the
//! OPERATION and the BINDING the value arrived in (a URI path label, a JSON body member),
//! the FORM of the rejected value, and how many constraints one value breaks at once.

use serde_json::{json, Value};

use crate::kinesis_video_stream_pool_lifecycle::{encode_label, Emulator, Response};

/// The expression this service publishes for `GuidString`
/// (`smithy_query(query="shape",shape="GuidString")` declares
/// `^[a-fA-F0-9]{8}(?:-[a-fA-F0-9]{4}){3}-[a-fA-F0-9]{12}$`): the bare grammar a value of
/// the shape has to be made of, without either anchor.
const GUID_PATTERN: &str = r"[a-fA-F0-9]{8}(?:-[a-fA-F0-9]{4}){3}-[a-fA-F0-9]{12}";

/// The expression this service publishes for `MediaInsightsPipelineConfigurationNameString`
/// (declared `^[0-9a-zA-Z._-]+$`): the model's text less the anchor that CLOSES it.
const CONFIGURATION_NAME_PATTERN: &str = "^[0-9a-zA-Z._-]+";

/// The expression this service publishes for `KinesisVideoStreamPoolName`, which the model
/// declares with the very SAME text (`smithy_query(query="shape",
/// shape="MediaInsightsPipelineConfigurationNameString,KinesisVideoStreamPoolName")`, both
/// `^[0-9a-zA-Z._-]+$`) and which is published as the model declares it, anchors and all.
const POOL_NAME_PATTERN: &str = "^[0-9a-zA-Z._-]+$";

/// The expression this service publishes for `Arn`
/// (`smithy_query(query="shape",shape="Arn")`), quoted the same way.
const ARN_PATTERN: &str = r"^arn[\/\:\-\_\.a-zA-Z0-9]+$";

/// The wire error-shape name restJson1 resolves from `x-amzn-errortype` for a boundary
/// refusal.
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// The requirement half of a `@length` minimum clause and of a `@length` maximum one, as the
/// boundary words them for `GuidString`'s 36..36.
const AT_LEAST_36: &str = "Member must have length greater than or equal to 36";
const AT_MOST_36: &str = "Member must have length less than or equal to 36";

/// One request whose `GuidString` path label the row fills with a rejected value.
struct Labelled {
    operation: &'static str,
    method: &'static str,
    /// The path, with `{id}` standing for the task or pipeline id.
    path: &'static str,
    /// The member's lowerCamel wire path, as a clause names it.
    member: &'static str,
}

/// Every operation of this service whose `@httpLabel` targets `GuidString`, from
/// `smithy_query(query="digest")`. The `Identifier` label the task routes also carry is a
/// `NonEmptyString` and is filled with a value that satisfies it, so what the row exercises
/// is the task id alone.
const LABELLED: &[Labelled] = &[
    Labelled {
        operation: "DeleteMediaPipeline",
        method: "DELETE",
        path: "/sdk-media-pipelines/{id}",
        member: "mediaPipelineId",
    },
    Labelled {
        operation: "GetMediaPipeline",
        method: "GET",
        path: "/sdk-media-pipelines/{id}",
        member: "mediaPipelineId",
    },
    Labelled {
        operation: "GetMediaCapturePipeline",
        method: "GET",
        path: "/sdk-media-capture-pipelines/{id}",
        member: "mediaPipelineId",
    },
    Labelled {
        operation: "DeleteMediaCapturePipeline",
        method: "DELETE",
        path: "/sdk-media-capture-pipelines/{id}",
        member: "mediaPipelineId",
    },
    Labelled {
        operation: "GetSpeakerSearchTask",
        method: "GET",
        path: "/media-insights-pipelines/any-pipeline/speaker-search-tasks/{id}",
        member: "speakerSearchTaskId",
    },
    Labelled {
        operation: "StopSpeakerSearchTask",
        method: "POST",
        path: "/media-insights-pipelines/any-pipeline/speaker-search-tasks/{id}?operation=stop",
        member: "speakerSearchTaskId",
    },
    Labelled {
        operation: "GetVoiceToneAnalysisTask",
        method: "GET",
        path: "/media-insights-pipelines/any-pipeline/voice-tone-analysis-tasks/{id}",
        member: "voiceToneAnalysisTaskId",
    },
    Labelled {
        operation: "StopVoiceToneAnalysisTask",
        method: "POST",
        path: "/media-insights-pipelines/any-pipeline/voice-tone-analysis-tasks/{id}?operation=stop",
        member: "voiceToneAnalysisTaskId",
    },
];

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

/// The clause a `@pattern` violation is stated with: the submitted value, the member's wire
/// path and the expression the service publishes for its shape.
fn pattern_clause(value: &str, member: &str, pattern: &str) -> String {
    format!(
        "Value '{value}' at '{member}' failed to satisfy constraint: Member must satisfy \
         regular expression pattern: {pattern}"
    )
}

/// The clause another requirement about the same member is stated with.
fn requirement_clause(value: &str, member: &str, requirement: &str) -> String {
    format!("Value '{value}' at '{member}' failed to satisfy constraint: {requirement}")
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

/// Drive `row` with `id` in its path label.
async fn call_labelled(emulator: &Emulator, row: &Labelled, id: &str) -> Response {
    emulator
        .call(
            row.method,
            &row.path.replace("{id}", &encode_label(id)),
            None,
        )
        .await
}

/// RULE: a `GuidString` label outside its `@pattern` is refused at the boundary with the
/// BARE grammar quoted — no anchor the model wraps it in — for every operation that takes
/// one, and before any resource lookup.
#[tokio::test]
async fn a_guid_label_quotes_the_published_bare_grammar() {
    let emulator = Emulator::new();
    // 36-character values the expression excludes, differing along what it generalises over:
    // a wholly non-hexadecimal value, one hexadecimal character out of place, the right
    // characters with the group separators misplaced, and a value with no separators at all.
    let rejected = [
        "qqqqqqqq-qqqq-qqqq-qqqq-qqqqqqqqqqqq",
        "abcdef01-2345-6789-abcd-ef01234567zz",
        "abcdef012-345-6789-abcd-ef0123456789",
        "abcdef0123456789abcdef0123456789abcd",
    ];
    for row in LABELLED {
        for value in rejected {
            let case = format!("{} / {value}", row.operation);
            let refused = call_labelled(&emulator, row, value).await;
            let message = boundary_message(&case, &refused);
            assert_eq!(
                message,
                envelope(&[pattern_clause(value, row.member, GUID_PATTERN)]),
                "case {case:?}: expected the published expression, got {message:?}"
            );
            assert!(
                !message.contains(&format!("pattern: ^{GUID_PATTERN}")),
                "case {case:?}: the quoted expression must carry no anchor, got {message:?}"
            );
        }
    }
}

/// RULE: a value breaking SEVERAL constraints at once carries one clause per violation under
/// AWS's plural envelope — the published expression beside the `@length` requirement — in
/// either order.
#[tokio::test]
async fn a_label_breaking_two_constraints_carries_both_clauses() {
    let emulator = Emulator::new();
    // One character short of the modelled 36, and one past it: each breaks the pattern and
    // one end of the `@length` at once.
    for (value, requirement) in [
        ("abcdef01-2345-6789-abcd-ef012345678", AT_LEAST_36),
        ("abcdef01-2345-6789-abcd-ef01234567890", AT_MOST_36),
    ] {
        for row in LABELLED {
            let case = format!("{} / {value}", row.operation);
            let refused = call_labelled(&emulator, row, value).await;
            let message = boundary_message(&case, &refused);
            assert!(
                message.starts_with("2 validation errors detected: "),
                "case {case:?}: expected AWS's plural envelope, got {message:?}"
            );
            for clause in [
                pattern_clause(value, row.member, GUID_PATTERN),
                requirement_clause(value, row.member, requirement),
            ] {
                assert!(
                    message.contains(&clause),
                    "case {case:?}: expected the clause {clause:?}, got {message:?}"
                );
            }
            assert!(
                message.contains("; "),
                "case {case:?}: expected AWS's clause separator, got {message:?}"
            );
        }
    }
}

/// RULE (the other half): a shape this service does NOT publish the bare grammar of is
/// quoted in the form published for THAT shape — the model's text less its closing anchor for
/// the configuration name, and the model's text as declared for every other — so one API
/// quotes several forms, two shapes declaring one expression take different ones, and which
/// form a member takes follows its shape whatever binding carried the value.
#[tokio::test]
async fn every_other_shape_is_quoted_in_the_form_published_for_it() {
    let emulator = Emulator::new();

    // A body member on one operation, and another operation's, both targeting a name shape.
    let refused = emulator
        .call(
            "POST",
            "/media-insights-pipeline-configurations",
            Some(json!({
                "MediaInsightsPipelineConfigurationName": "bad@name",
                "ResourceAccessRoleArn": "arn:aws:iam::000000000000:role/insights",
                "Elements": [{
                    "Type": "AmazonTranscribeProcessor",
                    "AmazonTranscribeProcessorConfiguration": { "LanguageCode": "en-US" },
                }],
            })),
        )
        .await;
    let case = "a configuration name outside its expression";
    let message = boundary_message(case, &refused);
    assert_eq!(
        message,
        envelope(&[pattern_clause(
            "bad@name",
            "mediaInsightsPipelineConfigurationName",
            CONFIGURATION_NAME_PATTERN,
        )]),
        "case {case:?}: expected the form published for that shape, got {message:?}"
    );

    let refused = emulator
        .call(
            "POST",
            "/media-pipeline-kinesis-video-stream-pools",
            Some(json!({
                "PoolName": "pool name",
                "StreamConfiguration": { "Region": "us-west-2", "DataRetentionInHours": 2 },
            })),
        )
        .await;
    let case = "a pool name outside the same expression";
    let message = boundary_message(case, &refused);
    assert_eq!(
        message,
        envelope(&[pattern_clause("pool name", "poolName", POOL_NAME_PATTERN)]),
        "case {case:?}: expected the model's own text, got {message:?}"
    );

    // And an ARN member, whose expression is a different one. The `Arn` shape is
    // `@sensitive`, so the clause states the requirement and not the value — the expression
    // it quotes is still the model's own text.
    let refused = emulator
        .call(
            "POST",
            "/media-insights-pipeline-configurations",
            Some(json!({
                "MediaInsightsPipelineConfigurationName": "valid-name",
                "ResourceAccessRoleArn": "not an arn",
                "Elements": [{
                    "Type": "AmazonTranscribeProcessor",
                    "AmazonTranscribeProcessorConfiguration": { "LanguageCode": "en-US" },
                }],
            })),
        )
        .await;
    let case = "an ARN outside its expression";
    let message = boundary_message(case, &refused);
    assert!(
        message.ends_with(&format!(
            "at 'resourceAccessRoleArn' failed to satisfy constraint: Member must satisfy \
             regular expression pattern: {ARN_PATTERN}"
        )),
        "case {case:?}: expected the model's own text, got {message:?}"
    );
}
