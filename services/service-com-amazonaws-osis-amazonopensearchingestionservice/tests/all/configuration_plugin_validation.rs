// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for the PLUGINS a submitted pipeline configuration names, driven over
//! this service's own wire through the multi-service router.
//!
//! THE RULE UNDER TEST: a Data Prepper sub-pipeline's `source` stanza names the plugin that
//! accepts its records, and OpenSearch Ingestion runs a bounded set of source plugins — so a
//! configuration whose source names a plugin outside that set is answered by
//! `ValidatePipeline` with HTTP 200, `isValid: false` and one `ValidationMessage` per
//! offending sub-pipeline naming the plugin the document spelled and the JSON path of the
//! `source` node that carries it, while a configuration whose sources are all plugins the
//! service runs is reported valid and carries no error list. It is the SAME judgement a
//! submit applies: `CreatePipeline` and `UpdatePipeline` refuse such a body 400
//! `ValidationException`, listing those messages, and persist nothing.
//!
//! The rows differ along what the rule generalises over: which plugin the source names
//! (every entry of the supported catalog, a plugin no Data Prepper distribution has, two
//! plugins Data Prepper ships that the managed service does not run, and a spelling that
//! differs only in case), how many sub-pipelines the document declares and how many of them
//! name an unsupported plugin, the name of the sub-pipeline the path reports, and the surface
//! syntax the document is written in.
//!
//! The harness — the router with IAM beside this service, and the calls — is the suite's
//! shared one, in [`crate::configuration_role_validation`].

use serde_json::json;
use smithy_server_runtime::MultiServiceRouter;

use crate::configuration_role_validation::{
    call, create_pipeline, get_pipeline, list_pipeline_names, new_router, Answer,
};

/// The source plugins OpenSearch Ingestion runs, as the service's developer guide publishes
/// them (its supported-sources list), plus `pipeline`, which is how one sub-pipeline reads
/// what another wrote. The Smithy model enumerates no plugin name at all
/// (`smithy_query(query="operation", operation="ValidatePipeline", model_path="services/service-com-amazonaws-osis-amazonopensearchingestionservice/smithy-model/com-amazonaws-osis-amazonopensearchingestionservice.json")`
/// shows `PipelineConfigurationBody` as a plain string), so the catalog is service-owned
/// data and it is spelled out HERE rather than read from the crate, so the set itself is
/// under test.
const SUPPORTED_SOURCES: &[&str] = &[
    "documentdb",
    "dynamodb",
    "http",
    "kafka",
    "opensearch",
    "otel_logs_source",
    "otel_metrics_source",
    "otel_trace_source",
    "pipeline",
    "rds",
    "s3",
];

/// The validation message an unsupported source plugin raises, spelled out here rather than
/// taken from the crate so the wording itself is under test: the text is fixed and its
/// variable parts are the rejected plugin name, copied from the submitted document, and the
/// JSON path of the `source` node that named it.
fn unsupported_source(plugin: &str, sub_pipeline: &str) -> String {
    format!(
        "The source plugin '{plugin}' at $['{sub_pipeline}']['source'] is not in the list of \
         sources supported."
    )
}

/// The refusal a SUBMIT of a configuration raising `messages` is answered with: the member
/// that did not validate, then one `ValidationMessage` per message.
fn expected_refusal(messages: &[String]) -> String {
    let listed = messages
        .iter()
        .map(|message| format!("ValidationMessage(message={message})"))
        .collect::<Vec<_>>()
        .join(", ");
    format!("pipelineConfigurationBody is invalid with the following errors: [{listed}]")
}

/// A one-sub-pipeline configuration whose source names `plugin` and whose sink is an Amazon
/// S3 bucket.
fn body_with_source(sub_pipeline: &str, plugin: &str) -> String {
    format!(
        "version: \"2\"\n{sub_pipeline}:\n  source:\n    {plugin}:\n      path: \"/ingest\"\n  \
         sink:\n    - s3:\n        bucket: \"records\"\n        codec:\n          ndjson:\n"
    )
}

async fn validate_pipeline(router: &MultiServiceRouter, configuration_body: &str) -> Answer {
    call(
        router,
        "POST",
        "/2022-01-01/osis/validatePipeline",
        Some(json!({ "PipelineConfigurationBody": configuration_body })),
    )
    .await
}

/// The messages a validation answered, in the order it reported them.
fn reported_messages(case: &str, answered: &Answer) -> Vec<String> {
    answered.body["Errors"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|reported| {
            reported["Message"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: no Message in {reported:?}"))
                .to_string()
        })
        .collect()
}

/// One row of the source-plugin table.
struct Row {
    case: &'static str,
    /// The sub-pipeline the document declares, which the reported path names.
    sub_pipeline: &'static str,
    /// The plugin its source names.
    plugin: &'static str,
    /// Whether the service runs that plugin.
    supported: bool,
}

/// A configuration is valid exactly where the plugins its sources name are ones the service
/// runs, and an unsupported one is reported with one message naming the plugin and its path.
#[tokio::test]
async fn a_source_naming_an_unsupported_plugin_is_reported_invalid() {
    let mut rows: Vec<Row> = SUPPORTED_SOURCES
        .iter()
        .map(|plugin| Row {
            case: "a source naming a plugin the service runs",
            sub_pipeline: "log-pipeline",
            plugin,
            supported: true,
        })
        .collect();
    rows.extend([
        Row {
            case: "a plugin no Data Prepper distribution has",
            sub_pipeline: "log-pipeline",
            plugin: "not-a-real-source-plugin",
            supported: false,
        },
        Row {
            case: "a Data Prepper source the managed service does not run",
            sub_pipeline: "from-stdin",
            plugin: "stdin",
            supported: false,
        },
        Row {
            case: "another Data Prepper source the managed service does not run",
            sub_pipeline: "from-disk",
            plugin: "file",
            supported: false,
        },
        Row {
            // A plugin is resolved by the key the document spells, so a differently cased
            // spelling is a different plugin.
            case: "a supported plugin's name in another case",
            sub_pipeline: "shouty",
            plugin: "HTTP",
            supported: false,
        },
    ]);

    let router = new_router();
    for Row {
        case,
        sub_pipeline,
        plugin,
        supported,
    } in rows
    {
        let case = format!("{case}: {plugin:?}");
        let reported = validate_pipeline(&router, &body_with_source(sub_pipeline, plugin)).await;
        assert_eq!(
            reported.status, 200,
            "case {case:?}: a validation is answered 200, got {} / {:?}",
            reported.status, reported.body
        );
        assert_eq!(
            reported.body["isValid"].as_bool(),
            Some(supported),
            "case {case:?}: expected isValid {supported}, got {:?}",
            reported.body
        );
        let messages = reported_messages(&case, &reported);
        let expected: Vec<String> = if supported {
            Vec::new()
        } else {
            vec![unsupported_source(plugin, sub_pipeline)]
        };
        assert_eq!(
            messages, expected,
            "case {case:?}: expected {expected:?}, got {messages:?}"
        );
        if supported {
            assert!(
                reported.body.get("Errors").is_none(),
                "case {case:?}: a valid configuration carries no error list, got {:?}",
                reported.body
            );
        }
    }
}

/// A document declaring SEVERAL sub-pipelines is reported for exactly the ones whose source
/// names a plugin the service does not run, in the order the document declares them.
#[tokio::test]
async fn a_document_of_several_sub_pipelines_reports_exactly_the_unsupported_ones() {
    let router = new_router();

    let case = "one supported source beside one that is not";
    let reported = validate_pipeline(
        &router,
        "version: \"2\"\ngood:\n  source:\n    http:\n      path: \"/ingest\"\nbad:\n  \
         source:\n    nowhere:\n",
    )
    .await;
    assert_eq!(
        reported.body["isValid"].as_bool(),
        Some(false),
        "case {case:?}: expected isValid false, got {:?}",
        reported.body
    );
    assert_eq!(
        reported_messages(case, &reported),
        vec![unsupported_source("nowhere", "bad")],
        "case {case:?}: only the unsupported source is reported, got {:?}",
        reported.body
    );

    let case = "two sources neither of which the service runs";
    let reported = validate_pipeline(
        &router,
        "version: \"2\"\nfirst:\n  source:\n    nope-one:\nsecond:\n  source:\n    nope-two:\n",
    )
    .await;
    assert_eq!(
        reported_messages(case, &reported),
        vec![
            unsupported_source("nope-one", "first"),
            unsupported_source("nope-two", "second"),
        ],
        "case {case:?}: both are reported in document order, got {:?}",
        reported.body
    );

    // The same document in JSON surface syntax, which Data Prepper reads as the same YAML.
    let case = "an unsupported source in a document written as JSON";
    let reported = validate_pipeline(
        &router,
        "{\"version\": \"2\", \"json-pipeline\": {\"source\": {\"random\": {}}}}",
    )
    .await;
    assert_eq!(
        reported_messages(case, &reported),
        vec![unsupported_source("random", "json-pipeline")],
        "case {case:?}: got {:?}",
        reported.body
    );

    // A stanza that names NO plugin names no unsupported one either: a document the reader
    // binds whose source stanza is empty raises nothing in THIS judgement. (A body that is no
    // configuration document at all is reported by the structural judgement beside this one,
    // in `validate_pipeline_structure`.)
    for (case, body) in [
        ("a source naming no plugin", "version: \"2\"\np:\n  source:\n"),
        ("a sub-pipeline with no source", "version: \"2\"\np:\n  sink:\n    - s3:\n"),
    ] {
        let reported = validate_pipeline(&router, body).await;
        assert_eq!(
            reported.body["isValid"].as_bool(),
            Some(true),
            "case {case:?}: the plugin judgement reports nothing, got {:?}",
            reported.body
        );
    }
}

/// The verdict a validation reports and the answer a SUBMIT of the same body gives are one
/// judgement: a body reported invalid is refused by the create and by the update, with the
/// same messages, and nothing is persisted.
#[tokio::test]
async fn the_create_and_the_update_refuse_the_body_the_validation_reported() {
    let router = new_router();
    let refused_body = body_with_source("log-pipeline", "not-a-real-source-plugin");
    let expected = expected_refusal(&[unsupported_source(
        "not-a-real-source-plugin",
        "log-pipeline",
    )]);

    let case = "a create of a body naming an unsupported source";
    let created = create_pipeline(&router, "plugin-refused-pipeline", &refused_body).await;
    assert_eq!(
        created.status, 400,
        "case {case:?}: expected 400, got {} / {:?}",
        created.status, created.body
    );
    assert_eq!(
        created.error_type, "ValidationException",
        "case {case:?}: expected ValidationException, got {:?}",
        created.error_type
    );
    assert_eq!(
        created.message(),
        expected,
        "case {case:?}: expected the configuration-body refusal, got {:?}",
        created.message()
    );
    let read = get_pipeline(&router, "plugin-refused-pipeline").await;
    assert_eq!(
        read.status, 404,
        "case {case:?}: a refused create persists nothing, GetPipeline answered {} / {:?}",
        read.status, read.body
    );
    let names = list_pipeline_names(&router).await;
    assert!(
        !names.iter().any(|name| name == "plugin-refused-pipeline"),
        "case {case:?}: a refused create persists nothing, ListPipelines reported {names:?}"
    );

    // A body whose source IS supported creates, and the update of that pipeline to the
    // refused body is refused with the same messages and leaves the stored body alone.
    let case = "a create of a body naming a supported source";
    let stored_body = body_with_source("log-pipeline", "otel_trace_source");
    let created = create_pipeline(&router, "plugin-accepted-pipeline", &stored_body).await;
    assert_eq!(
        created.status, 200,
        "case {case:?}: expected 200, got {} / {:?}",
        created.status, created.body
    );
    let read = get_pipeline(&router, "plugin-accepted-pipeline").await;
    assert_eq!(
        read.body["Pipeline"]["PipelineConfigurationBody"].as_str(),
        Some(stored_body.as_str()),
        "case {case:?}: the stored body must be the submitted one, got {:?}",
        read.body["Pipeline"]["PipelineConfigurationBody"]
    );

    let case = "an update to a body naming an unsupported source";
    let updated = call(
        &router,
        "PUT",
        "/2022-01-01/osis/updatePipeline/plugin-accepted-pipeline",
        Some(json!({ "PipelineConfigurationBody": refused_body })),
    )
    .await;
    assert_eq!(
        updated.status, 400,
        "case {case:?}: expected 400, got {} / {:?}",
        updated.status, updated.body
    );
    assert_eq!(
        updated.message(),
        expected,
        "case {case:?}: expected the configuration-body refusal, got {:?}",
        updated.message()
    );
    let read = get_pipeline(&router, "plugin-accepted-pipeline").await;
    assert_eq!(
        read.body["Pipeline"]["PipelineConfigurationBody"].as_str(),
        Some(stored_body.as_str()),
        "case {case:?}: a refused update changes nothing, got {:?}",
        read.body["Pipeline"]["PipelineConfigurationBody"]
    );
}
