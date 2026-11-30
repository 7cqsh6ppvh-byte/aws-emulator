// SPDX-License-Identifier: CC0-1.0

//! The PLUGINS a pipeline configuration names, and whether OpenSearch Ingestion runs them.
//!
//! A Data Prepper sub-pipeline's `source` stanza is a single-key mapping whose key names the
//! plugin that accepts records (`source:\n  http:`). OpenSearch Ingestion runs a BOUNDED set
//! of those plugins — the managed service supports its own catalog of sources rather than
//! every plugin Data Prepper ships — so a configuration whose source names a plugin outside
//! that set describes a pipeline the service could never run, which is why the body is judged
//! before anything is created and reported with a validation message naming the plugin.
//!
//! The reading is the crate's one reading of a configuration document
//! ([`super::document_as_json`]) and the structure it walks is the one
//! [`super::pipeline_configuration`] walks for the ingest surface: the top-level members are
//! the sub-pipelines, beside the `version` key. A body that does not parse as one document
//! names no plugin; what such a body IS is settled where the body's own syntax is read, not
//! here.

use ::serde_json::Value;

/// The top-level key that names the Data Prepper configuration version rather than a
/// sub-pipeline.
const VERSION_KEY: &str = "version";

/// The key naming a sub-pipeline's source.
const SOURCE_KEY: &str = "source";

/// The source plugins OpenSearch Ingestion runs.
///
/// SERVICE-OWNED CATALOG, not a modelled value: the Smithy model carries no enumeration of
/// plugin names (`ValidatePipelineRequest$PipelineConfigurationBody` is a string, and no shape
/// of the model names a plugin), so the set is the one the OpenSearch Ingestion developer
/// guide publishes as the supported sources of a pipeline — the ingestion sources a managed
/// pipeline can read from — plus the `pipeline` source, which is how one sub-pipeline reads
/// the records another one wrote (the service's own trace-analytics blueprint is written that
/// way, see `BLUEPRINT_CATALOG`).
///
/// Sorted, so the catalog reads as a set rather than as an order.
pub const SUPPORTED_SOURCE_PLUGINS: &[&str] = &[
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

/// How many unsupported source plugins one configuration body is REPORTED for.
///
/// EMULATOR RESOURCE GUARD, not an AWS limit: `PipelineConfigurationBody` is
/// `@length(1, 100000)`, which bounds the document's size but not how many sub-pipelines it
/// declares, and each one could raise a message — so the messages one request can be answered
/// with are capped here rather than left to grow with the body. It is far past any Data
/// Prepper pipeline set, which declares a handful of sub-pipelines, and it is the bound the
/// role judgement beside it takes for the same reason ([`super::configuration_roles`]).
const MAX_REPORTED_SOURCES: usize = 32;

/// Whether `plugin` is a source OpenSearch Ingestion runs ([`SUPPORTED_SOURCE_PLUGINS`]).
///
/// A plugin name is a configuration key, so it is compared as written: Data Prepper resolves
/// a plugin by the name the document spells, and a differently cased spelling is a different
/// key.
pub fn source_plugin_is_supported(plugin: &str) -> bool {
    SUPPORTED_SOURCE_PLUGINS.contains(&plugin)
}

/// How the service states that a configuration's source names a plugin it does not run: the
/// plugin, as the document spelled it, and the JSON path of the node that names it.
///
/// The fixed text is the service's own; the variable parts are the rejected plugin name, taken
/// from the submitted document, and the path to the `source` node that carries it — so a
/// caller whose document declares several sub-pipelines can tell which one was refused.
pub fn unsupported_source_plugin(plugin: &str, source_path: &str) -> String {
    format!(
        "The source plugin '{plugin}' at {source_path} is not in the list of sources supported."
    )
}

/// The JSON path of the `source` node of the sub-pipeline `sub_pipeline`, in the bracketed
/// form a path names a member by its own text in.
fn source_path(sub_pipeline: &str) -> String {
    format!("$['{sub_pipeline}']['{SOURCE_KEY}']")
}

/// One validation message per sub-pipeline of `configuration_body` whose source names a plugin
/// OpenSearch Ingestion does not run, in the order the document declares its sub-pipelines, at
/// most [`MAX_REPORTED_SOURCES`] of them.
///
/// Empty for a body that names no such plugin — including one that does not parse as a single
/// YAML document, one that nests past what this emulator reads
/// ([`super::pipeline_configuration::MAX_CONFIGURATION_NESTING`]), and a sub-pipeline whose
/// `source` names no plugin at all: a stanza that names nothing names no UNSUPPORTED plugin
/// either, and what such a document is is not this judgement's question.
pub fn unsupported_source_messages(configuration_body: &str) -> Vec<String> {
    let nesting_bound = super::pipeline_configuration::MAX_CONFIGURATION_NESTING;
    if ::service_common::yaml_nesting::nesting_depth_bound(configuration_body, nesting_bound)
        > nesting_bound
    {
        return Vec::new();
    }
    let Ok(document) = super::document_as_json(configuration_body) else {
        return Vec::new();
    };
    let Some(members) = document.as_object() else {
        return Vec::new();
    };
    members
        .iter()
        .filter(|(name, _)| name.as_str() != VERSION_KEY)
        .filter_map(|(name, declared)| {
            let plugin = source_plugin_of(declared)?;
            (!source_plugin_is_supported(plugin))
                .then(|| unsupported_source_plugin(plugin, &source_path(name)))
        })
        .take(MAX_REPORTED_SOURCES)
        .collect()
}

/// The plugin one sub-pipeline's `source` names, or `None` where it names none.
///
/// Data Prepper writes the stanza as a single-key mapping whose key is the plugin, so the
/// plugin is that key; a stanza that is not a mapping, or an empty one (`source:` with nothing
/// under it), names no plugin.
fn source_plugin_of(declared: &Value) -> Option<&str> {
    declared
        .get(SOURCE_KEY)?
        .as_object()?
        .keys()
        .next()
        .map(String::as_str)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: the plugin a sub-pipeline's source names is the key of its stanza, and a plugin
    /// outside the supported catalog raises one message naming it and the path of the node.
    ///
    /// The rows differ along what the reading generalises over: which plugin the source names,
    /// how many sub-pipelines the document declares and how many of them name an unsupported
    /// plugin, the surface syntax the document is written in, and the stanzas that name no
    /// plugin at all.
    #[test]
    fn the_plugins_reported_are_the_source_plugins_the_document_names() {
        struct Row {
            case: &'static str,
            body: &'static str,
            reported: Vec<String>,
        }
        let rows = vec![
            Row {
                case: "a source naming a supported plugin",
                body: "version: \"2\"\nlog-pipeline:\n  source:\n    http:\n      path: \
                       \"/ingest\"\n",
                reported: Vec::new(),
            },
            Row {
                // An entry of the catalog the issue did not cite.
                case: "a source naming another supported plugin",
                body: "version: \"2\"\nddb-pipeline:\n  source:\n    dynamodb:\n      tables: \
                       []\n",
                reported: Vec::new(),
            },
            Row {
                case: "a source naming a plugin outside the catalog",
                body: "version: \"2\"\nlog-pipeline:\n  source:\n    \
                       not-a-real-source-plugin:\n      path: \"/ingest\"\n",
                reported: vec![unsupported_source_plugin(
                    "not-a-real-source-plugin",
                    "$['log-pipeline']['source']",
                )],
            },
            Row {
                // A Data Prepper plugin the managed service does not run.
                case: "a source naming a plugin Data Prepper ships but the service does not run",
                body: "version: \"2\"\nstdin-pipeline:\n  source:\n    stdin:\n",
                reported: vec![unsupported_source_plugin(
                    "stdin",
                    "$['stdin-pipeline']['source']",
                )],
            },
            Row {
                case: "the same plugin written in JSON syntax",
                body: "{\"version\": \"2\", \"p\": {\"source\": {\"file\": {\"path\": \
                       \"/tmp/in\"}}}}",
                reported: vec![unsupported_source_plugin("file", "$['p']['source']")],
            },
            Row {
                case: "two sub-pipelines, one supported and one not",
                body: "version: \"2\"\ngood:\n  source:\n    s3:\n      bucket: \"in\"\nbad:\n  \
                       source:\n    random:\n",
                reported: vec![unsupported_source_plugin("random", "$['bad']['source']")],
            },
            Row {
                case: "two sub-pipelines whose sources are both outside the catalog",
                body: "version: \"2\"\nfirst:\n  source:\n    nope-one:\nsecond:\n  source:\n    \
                       nope-two:\n",
                reported: vec![
                    unsupported_source_plugin("nope-one", "$['first']['source']"),
                    unsupported_source_plugin("nope-two", "$['second']['source']"),
                ],
            },
            Row {
                case: "a sub-pipeline whose source names no plugin",
                body: "version: \"2\"\nlog-pipeline:\n  source:\n",
                reported: Vec::new(),
            },
            Row {
                case: "a sub-pipeline declaring no source at all",
                body: "version: \"2\"\nlog-pipeline:\n  sink:\n    - s3:\n        bucket: \
                       \"records\"\n",
                reported: Vec::new(),
            },
            Row {
                case: "a body that is not a configuration document",
                body: "not: [a, pipeline\n",
                reported: Vec::new(),
            },
        ];
        for Row {
            case,
            body,
            reported,
        } in rows
        {
            let read = unsupported_source_messages(body);
            assert_eq!(
                read, reported,
                "case {case:?}: expected {reported:?}, got {read:?}"
            );
        }
    }

    /// RULE: however many sub-pipelines a document declares, the messages one body is reported
    /// for are bounded ([`MAX_REPORTED_SOURCES`]), so the answer one request can ask for does
    /// not grow with the body's size.
    #[test]
    fn the_messages_one_body_raises_are_bounded() {
        let mut body = String::from("version: \"2\"\n");
        for index in 0..(MAX_REPORTED_SOURCES * 3) {
            body.push_str(&format!("p{index}:\n  source:\n    nope-{index}:\n"));
        }
        let read = unsupported_source_messages(&body);
        assert_eq!(
            read.len(),
            MAX_REPORTED_SOURCES,
            "case \"a body declaring three times the bound\": expected \
             {MAX_REPORTED_SOURCES} messages, got {}",
            read.len()
        );
    }

    /// RULE: every entry of the published catalog is a source this judgement accepts, and the
    /// message names the plugin and the path for everything outside it.
    #[test]
    fn every_catalog_entry_is_accepted_and_the_message_names_the_plugin() {
        for plugin in SUPPORTED_SOURCE_PLUGINS {
            let body = format!("version: \"2\"\np:\n  source:\n    {plugin}:\n");
            let read = unsupported_source_messages(&body);
            assert!(
                read.is_empty(),
                "case {plugin:?}: a supported source raises nothing, got {read:?}"
            );
        }
        let message = unsupported_source_plugin("not-a-real-source-plugin", "$['p']['source']");
        assert_eq!(
            message,
            "The source plugin 'not-a-real-source-plugin' at $['p']['source'] is not in the \
             list of sources supported.",
            "case \"the refusal's wording\": got {message:?}"
        );
    }
}
