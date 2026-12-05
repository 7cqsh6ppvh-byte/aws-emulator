// SPDX-License-Identifier: CC0-1.0

//! Which FORM of an expression a `@pattern` refusal of this service quotes, for the two
//! shapes of this model that declare the SAME expression text, end to end over HTTP.
//!
//! The wire harness is the configuration lifecycle suite's
//! ([`crate::media_insights_pipeline_configuration_lifecycle`]): one `MultiServiceRouter`
//! with this service mounted on one shared engine, so every assertion here is about the
//! emulator's HTTP behaviour rather than an internal helper.
//!
//! The RULE pinned here, one level above the recorded case (one member, one operation):
//!
//! > A `@pattern` clause quotes the expression the SERVICE PUBLISHES for the violated
//! > member's shape, which is reference data about that shape and not the modelled
//! > expression re-serialized. The form therefore cannot be read off the expression: two
//! > shapes of one model declaring the same text are published differently, so the form
//! > follows the MEMBER the value arrived at, holds for every value that member refuses, and
//! > changes nothing about WHICH values are refused — the check is the model's expression as
//! > written, so every value outside it is refused and every value inside it is served.
//!
//! The table spans what the rule generalises over: the OPERATION and the MEMBER (the two of
//! this model whose shapes declare that one expression, published in two different forms),
//! the FORM of the rejected value (which character outside the class, and where in the value
//! it sits), and, in the other direction, values the expression admits — including at both
//! published `@length` bounds of each shape.

use serde_json::{json, Value};

use crate::media_insights_pipeline_configuration_lifecycle::{
    Emulator, Response, ROLE_ARN, VALIDATION_EXCEPTION,
};

/// The ONE expression both shapes below declare. Source:
/// `smithy_query(query="shape",
/// shape="MediaInsightsPipelineConfigurationNameString,KinesisVideoStreamPoolName")` — both
/// `@pattern "^[0-9a-zA-Z._-]+$"`.
const DECLARED: &str = "^[0-9a-zA-Z._-]+$";

/// One name member of this model, the collection route it arrives on, and the expression
/// this service publishes for the shape it targets.
struct Named {
    operation: &'static str,
    /// The operation's collection URI, from `smithy_query(query="digest")`.
    path: &'static str,
    /// The member's lowerCamel wire path, as a clause names it.
    member: &'static str,
    /// The expression a clause quotes for that member's shape.
    published: &'static str,
    /// The `@length` bounds the member's shape declares, which the rows stay inside so that
    /// a refusal carries the `@pattern` clause alone.
    length: (usize, usize),
}

/// Both members of this model that target a shape declaring [`DECLARED`]
/// (`smithy_query(query="operation",
/// operation="CreateMediaInsightsPipelineConfiguration,
/// CreateMediaPipelineKinesisVideoStreamPool")`), with the form each is published in: the
/// configuration name's shape less the anchor that CLOSES the model's text, the pool name's
/// shape exactly as the model declares it.
const NAMED: &[Named] = &[
    Named {
        operation: "CreateMediaInsightsPipelineConfiguration",
        path: "/media-insights-pipeline-configurations",
        member: "mediaInsightsPipelineConfigurationName",
        published: "^[0-9a-zA-Z._-]+",
        length: (2, 64),
    },
    Named {
        operation: "CreateMediaPipelineKinesisVideoStreamPool",
        path: "/media-pipeline-kinesis-video-stream-pools",
        member: "poolName",
        published: "^[0-9a-zA-Z._-]+$",
        length: (1, 128),
    },
];

/// The status a create of either resource answers when it is served
/// (`smithy_query(query="operation", …)` — `http.code` 201 on both).
const CREATED: u16 = 201;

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

/// An otherwise valid create body for `row`, carrying `name` at its name member.
fn create_body(row: &Named, name: &str) -> Value {
    if row.member == "poolName" {
        return json!({
            "PoolName": name,
            "StreamConfiguration": { "Region": "us-west-2", "DataRetentionInHours": 2 },
        });
    }
    json!({
        "MediaInsightsPipelineConfigurationName": name,
        "ResourceAccessRoleArn": ROLE_ARN,
        "Elements": [{
            "Type": "AmazonTranscribeProcessor",
            "AmazonTranscribeProcessorConfiguration": { "LanguageCode": "en-US" },
        }],
    })
}

/// Names the one declared expression EXCLUDES, differing along the character that puts them
/// outside its class and where in the value that character sits. Each is within both shapes'
/// `@length` bounds, so the refusal carries the `@pattern` clause alone.
const REJECTED: &[&str] = &[
    "sim2real-invalid@name",
    "name with spaces",
    "name/with/slashes",
    "näme-with-non-ascii",
    "name+plus",
    "name:colon",
    "@opens-outside-the-class",
    "closes-outside-the-class@",
    "a@b",
];

/// RULE: every value outside the one declared expression is refused with the form published
/// for the MEMBER it arrived at — the two members declaring that one expression quoting two
/// different forms — under AWS's envelope, with the value and the member path taken from the
/// request.
#[tokio::test]
async fn a_name_outside_the_shared_expression_quotes_its_members_published_form() {
    let emulator = Emulator::new();
    for row in NAMED {
        for rejected in REJECTED {
            let case = format!("{} / {rejected}", row.operation);
            let refused = emulator
                .call("POST", row.path, Some(create_body(row, rejected)))
                .await;
            assert_eq!(
                refused.status, 400,
                "case {case:?}: expected 400, got {} body {:?}",
                refused.status, refused.body
            );
            assert_eq!(
                refused.error_code(),
                VALIDATION_EXCEPTION,
                "case {case:?}: expected the boundary's error code, got {:?}",
                refused.body
            );
            let message = message_of(&refused);
            assert_eq!(
                message,
                envelope(&[pattern_clause(rejected, row.member, row.published)]),
                "case {case:?}: expected the form published for that member, got {message:?}"
            );
        }
    }
}

/// RULE (what the form is NOT): the published form is per member and not the declared
/// expression re-serialized, so the two members quoting the same declared text differ in
/// exactly the anchor each publishes — and neither is the text the model declares for the
/// one that drops it.
#[tokio::test]
async fn the_published_form_differs_per_member_for_one_declared_expression() {
    let emulator = Emulator::new();
    for row in NAMED {
        let case = format!("{} / the quoted form", row.operation);
        let refused = emulator
            .call("POST", row.path, Some(create_body(row, "bad@name")))
            .await;
        let message = message_of(&refused);
        let quoted = message
            .rsplit("regular expression pattern: ")
            .next()
            .unwrap_or_default()
            .to_string();
        assert_eq!(
            quoted, row.published,
            "case {case:?}: expected {:?}, got {quoted:?}",
            row.published
        );
        assert!(
            quoted.starts_with('^'),
            "case {case:?}: every form published here keeps the model's opening anchor, got \
             {quoted:?}"
        );
        assert_eq!(
            quoted.ends_with('$'),
            row.published == DECLARED,
            "case {case:?}: the closing anchor must be quoted only where the member's shape \
             is published with it, got {quoted:?}"
        );
        assert!(
            DECLARED.starts_with(&quoted),
            "case {case:?}: a published form only drops anchors of the declared text \
             {DECLARED:?}, got {quoted:?}"
        );
    }
}

/// RULE (the other half): the published form changes only what a refusal QUOTES, never which
/// values are refused — a name the declared expression admits is served at both of its
/// shape's published `@length` bounds, and the one it does not is refused whatever its
/// length.
#[tokio::test]
async fn which_values_are_refused_is_still_the_declared_expression() {
    let emulator = Emulator::new();
    for row in NAMED {
        let (min, max) = row.length;
        // Values the class admits: the shortest and the longest the shape allows, and one
        // carrying every character class the expression names.
        for admitted in ["n".repeat(min), "n".repeat(max), "Name.1_x-2".to_string()] {
            let case = format!("{} / {} characters", row.operation, admitted.len());
            let served = emulator
                .call("POST", row.path, Some(create_body(row, &admitted)))
                .await;
            assert_eq!(
                served.status, CREATED,
                "case {case:?}: a name the declared expression admits must be served, got {} \
                 body {:?}",
                served.status, served.body
            );
        }
        // And one the class excludes at each of those lengths: still refused, and the clause
        // still quotes that member's published form.
        for rejected in [format!("@{}", "n".repeat(min - 1)), format!("@{}", "n".repeat(max - 1))] {
            let case = format!("{} / {} characters outside the class", row.operation, rejected.len());
            let refused = emulator
                .call("POST", row.path, Some(create_body(row, &rejected)))
                .await;
            let message = message_of(&refused);
            assert_eq!(
                refused.error_code(),
                VALIDATION_EXCEPTION,
                "case {case:?}: expected the boundary's error code, got {:?}",
                refused.body
            );
            assert!(
                message.ends_with(&format!("regular expression pattern: {}", row.published)),
                "case {case:?}: expected the clause to close with the published form, got \
                 {message:?}"
            );
        }
    }
}
