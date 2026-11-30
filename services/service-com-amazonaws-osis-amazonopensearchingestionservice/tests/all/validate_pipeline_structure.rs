// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for whether a submitted `PipelineConfigurationBody` READS as a Data
//! Prepper pipeline set at all — the structural half of `ValidatePipeline`'s verdict.
//!
//! The RULE asserted below: `PipelineConfigurationBody` is "the pipeline configuration in YAML
//! format", and a pipeline set has one shape — a mapping whose members other than `version`
//! each name a sub-pipeline and carry that sub-pipeline's own mapping. A body that states
//! anything else is not a configuration, so `ValidatePipeline` answers 200 with
//! `isValid: false` and ONE `ValidationMessage` naming the type the service's reader was
//! binding, the kind of value the document stated instead with the reader token it opens
//! with, where in the submitted text that node begins, and the top-level member it was
//! reached through. The status stays 200: an unreadable body is a reported verdict, not a
//! modelled error. A body that does read as a pipeline set is reported valid and carries no
//! error list, and the same judgement refuses a SUBMIT of the unreadable body, so a caller
//! that validates and then creates gets one verdict twice.
//!
//! The rows differ along what the rule generalises over: the KIND of value a top-level member
//! states, the kind the whole document states, the surface syntax the document is written in
//! (block and flow), where in the text the offending node sits, which of several members is
//! the offending one, what follows the first document of the text, and the bodies that do read
//! as a pipeline set.
//!
//! The harness — the router with IAM beside this service, and the refusal envelope a submit
//! wraps a validation message in — is the suite's shared one, in
//! [`crate::configuration_role_validation`]; the call itself is
//! [`crate::validate_pipeline_report::validate_pipeline`], so the two halves of the verdict
//! are asked the same way.

use crate::configuration_role_validation::{
    create_pipeline, get_pipeline, invalid_configuration_body, new_router,
};
use crate::validate_pipeline_report::{reported_messages, validate_pipeline};

/// The type the service's reader binds a whole pipeline set to, as the report names it.
const PIPELINES_DATA_FLOW_MODEL: &str =
    "org.opensearch.dataprepper.model.configuration.PipelinesDataFlowModel";

/// The type the service's reader binds ONE named sub-pipeline to.
const PIPELINE_MODEL: &str = "org.opensearch.dataprepper.model.configuration.PipelineModel";

/// The message a body the reader could not bind is reported with.
///
/// Spelled out here rather than taken from the crate, so the wording itself is under test: the
/// text is fixed and the variable parts are the type being bound, the kind of value and its
/// reader token, the line and column of the offending node and the top-level member it was
/// reached through — all taken from the submitted document.
fn unbindable(
    type_name: &str,
    kind: &str,
    token: &str,
    line: usize,
    column: usize,
    member: Option<&str>,
) -> String {
    let chain = match member {
        Some(member) => format!(
            " (through reference chain: {PIPELINES_DATA_FLOW_MODEL}[\"{member}\"])"
        ),
        None => String::new(),
    };
    format!(
        "pipelineConfigurationBody structure is invalid: Cannot deserialize value of type \
         `{type_name}` from {kind} value (token `JsonToken.{token}`)\n at [Source: \
         (StringReader); line: {line}, column: {column}]{chain}"
    )
}

/// A configuration body that DOES read as a pipeline set, for the rows that need one.
const READABLE_BODY: &str = "version: \"2\"\nlog-pipeline:\n  source:\n    http:\n      \
                             path: \"/ingest\"\n  sink:\n    - s3:\n        bucket: \"records\"\n";

/// One row of the structural table.
struct Row {
    case: &'static str,
    body: &'static str,
    /// The one message the body is expected to be reported with, or `None` for a body that
    /// reads as a pipeline set.
    reported: Option<String>,
}

/// A body is reported valid exactly where it reads as a Data Prepper pipeline set, and an
/// unreadable one is answered 200 with one message naming the reading that failed.
#[tokio::test]
async fn a_body_is_reported_invalid_where_it_does_not_read_as_a_pipeline_set() {
    let rows = vec![
        Row {
            case: "a well-formed pipeline set",
            body: READABLE_BODY,
            reported: None,
        },
        Row {
            case: "the same set written in flow syntax",
            body: "{\"version\": \"2\", \"p\": {\"source\": {\"http\": {}}}}",
            reported: None,
        },
        Row {
            case: "a member stating no sub-pipeline at all, which the reader still binds",
            body: "version: \"2\"\nlog-pipeline:\n",
            reported: None,
        },
        Row {
            // The sequence opens at the `[`, which is column 17 of the only line.
            case: "a top-level member whose value is a sequence",
            body: "not-a-pipeline: [\"one\", \"two\"]\n",
            reported: Some(unbindable(
                PIPELINE_MODEL,
                "Array",
                "START_ARRAY",
                1,
                17,
                Some("not-a-pipeline"),
            )),
        },
        Row {
            // A reader that binds as it streams stops on the member, and never has to say
            // anything about what the sequence holds or about a second document after it.
            case: "a sequence holding a mapping that repeats a key",
            body: "not-a-pipeline: [{\"a\": 1, \"a\": 2}]\n",
            reported: Some(unbindable(
                PIPELINE_MODEL,
                "Array",
                "START_ARRAY",
                1,
                17,
                Some("not-a-pipeline"),
            )),
        },
        Row {
            case: "a second document after the one that does not read as a pipeline set",
            body: "not-a-pipeline: [\"one\"]\n---\np:\n  source:\n    http:\n",
            reported: Some(unbindable(
                PIPELINE_MODEL,
                "Array",
                "START_ARRAY",
                1,
                17,
                Some("not-a-pipeline"),
            )),
        },
        Row {
            case: "a first document that DOES read as a pipeline set, followed by another",
            body: "p:\n  source:\n    http:\n---\nnot-a-pipeline: [\"one\"]\n",
            reported: None,
        },
        Row {
            case: "the same sequence written in block syntax on a later line",
            body: "version: \"2\"\nnot-a-pipeline:\n  - one\n  - two\n",
            reported: Some(unbindable(
                PIPELINE_MODEL,
                "Array",
                "START_ARRAY",
                3,
                3,
                Some("not-a-pipeline"),
            )),
        },
        Row {
            case: "a top-level member whose value is a string",
            body: "version: \"2\"\nmine: \"a pipeline, honestly\"\n",
            reported: Some(unbindable(
                PIPELINE_MODEL,
                "String",
                "VALUE_STRING",
                2,
                7,
                Some("mine"),
            )),
        },
        Row {
            case: "a top-level member whose value is a whole number",
            body: "mine: 7\n",
            reported: Some(unbindable(
                PIPELINE_MODEL,
                "Integer",
                "VALUE_NUMBER_INT",
                1,
                7,
                Some("mine"),
            )),
        },
        Row {
            case: "a top-level member whose value is a fractional number",
            body: "mine: 7.5\n",
            reported: Some(unbindable(
                PIPELINE_MODEL,
                "Floating-point",
                "VALUE_NUMBER_FLOAT",
                1,
                7,
                Some("mine"),
            )),
        },
        Row {
            case: "a top-level member whose value is true",
            body: "mine: true\n",
            reported: Some(unbindable(
                PIPELINE_MODEL,
                "Boolean",
                "VALUE_TRUE",
                1,
                7,
                Some("mine"),
            )),
        },
        Row {
            case: "a top-level member whose value is false",
            body: "mine: false\n",
            reported: Some(unbindable(
                PIPELINE_MODEL,
                "Boolean",
                "VALUE_FALSE",
                1,
                7,
                Some("mine"),
            )),
        },
        Row {
            case: "the FIRST offending member of several is the one reported",
            body: "version: \"2\"\nfirst:\n  source:\n    http:\n  sink:\n    - s3:\n        \
                   bucket: \"records\"\nsecond: [1]\nthird: [2]\n",
            reported: Some(unbindable(
                PIPELINE_MODEL,
                "Array",
                "START_ARRAY",
                8,
                9,
                Some("second"),
            )),
        },
        Row {
            case: "a whole document that is a sequence rather than a mapping",
            body: "- one\n- two\n",
            reported: Some(unbindable(
                PIPELINES_DATA_FLOW_MODEL,
                "Array",
                "START_ARRAY",
                1,
                1,
                None,
            )),
        },
        Row {
            case: "a whole document that is a scalar",
            body: "just-a-string\n",
            reported: Some(unbindable(
                PIPELINES_DATA_FLOW_MODEL,
                "String",
                "VALUE_STRING",
                1,
                1,
                None,
            )),
        },
    ];

    let router = new_router();
    for Row {
        case,
        body,
        reported,
    } in rows
    {
        let answered = validate_pipeline(&router, body).await;
        assert_eq!(
            answered.status, 200,
            "case {case:?}: a verdict is reported, not refused, got {} / {:?}",
            answered.status, answered.body
        );
        assert_eq!(
            answered.body["isValid"].as_bool(),
            Some(reported.is_none()),
            "case {case:?}: expected isValid {}, got {:?}",
            reported.is_none(),
            answered.body
        );
        let messages = reported_messages(case, &answered);
        let expected: Vec<String> = reported.clone().into_iter().collect();
        assert_eq!(
            messages, expected,
            "case {case:?}: expected {expected:?}, got {messages:?}"
        );
        if reported.is_none() {
            assert!(
                answered.body.get("Errors").is_none(),
                "case {case:?}: a valid configuration carries no error list, got {:?}",
                answered.body
            );
        }
    }
}

/// A text the reader cannot get through states no pipeline set either, so it is reported
/// invalid under the same envelope — a body a client submits expecting a verdict never comes
/// back as "nothing wrong with it".
#[tokio::test]
async fn a_body_the_reader_cannot_get_through_is_reported_invalid() {
    let router = new_router();
    for (case, body) in [
        ("an unterminated flow sequence", "not: [a, pipeline\n"),
        ("text that is not YAML at all", "{{{\n"),
        ("a text holding no document at all", "# only a comment\n"),
        ("a body holding nothing but a space", " "),
    ] {
        let answered = validate_pipeline(&router, body).await;
        assert_eq!(
            answered.status, 200,
            "case {case:?}: a verdict is reported, got {} / {:?}",
            answered.status, answered.body
        );
        assert_eq!(
            answered.body["isValid"].as_bool(),
            Some(false),
            "case {case:?}: expected isValid false, got {:?}",
            answered.body
        );
        let messages = reported_messages(case, &answered);
        assert_eq!(
            messages.len(),
            1,
            "case {case:?}: expected one validation message, got {messages:?}"
        );
        assert!(
            messages[0].starts_with("pipelineConfigurationBody structure is invalid: "),
            "case {case:?}: the message states the member and that the structure is at \
             fault, got {:?}",
            messages[0]
        );
    }
}

/// The verdict a validation reports and the answer a create of the same body gives are ONE
/// judgement: a body the reader cannot bind is refused 400 by the create, carrying the message
/// the report listed, and nothing is persisted under the name; a body it can bind is created.
#[tokio::test]
async fn the_structural_verdict_and_the_create_agree_on_the_same_body() {
    let router = new_router();

    let case = "a top-level member whose value is a sequence";
    let body = "not-a-pipeline: [\"one\", \"two\"]\n";
    let reported = validate_pipeline(&router, body).await;
    let messages = reported_messages(case, &reported);
    assert_eq!(
        messages.len(),
        1,
        "case {case:?}: expected one validation message, got {messages:?}"
    );

    let refused = create_pipeline(&router, "unreadable-body-pipeline", body).await;
    assert_eq!(
        refused.status, 400,
        "case {case:?}: a body reported invalid is refused, got {} / {:?}",
        refused.status, refused.body
    );
    assert_eq!(
        refused.error_type, "ValidationException",
        "case {case:?}: expected ValidationException, got {:?}",
        refused.error_type
    );
    assert_eq!(
        refused.message(),
        invalid_configuration_body(&messages),
        "case {case:?}: the create must refuse with the reported message, got {:?}",
        refused.message()
    );
    let read = get_pipeline(&router, "unreadable-body-pipeline").await;
    assert_eq!(
        read.status, 404,
        "case {case:?}: a refused create persists nothing, GetPipeline answered {} / {:?}",
        read.status, read.body
    );

    let case = "a well-formed pipeline set";
    let reported = validate_pipeline(&router, READABLE_BODY).await;
    assert_eq!(
        reported.body["isValid"].as_bool(),
        Some(true),
        "case {case:?}: expected isValid true, got {:?}",
        reported.body
    );
    let created = create_pipeline(&router, "readable-body-pipeline", READABLE_BODY).await;
    assert_eq!(
        created.status, 200,
        "case {case:?}: a body reported valid is created, got {} / {:?}",
        created.status, created.body
    );
    let read = get_pipeline(&router, "readable-body-pipeline").await;
    assert_eq!(
        read.body["Pipeline"]["PipelineConfigurationBody"].as_str(),
        Some(READABLE_BODY),
        "case {case:?}: the stored body must be the submitted one, got {:?}",
        read.body["Pipeline"]["PipelineConfigurationBody"]
    );
}
