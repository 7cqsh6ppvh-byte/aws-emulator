// SPDX-License-Identifier: CC0-1.0

//! The two Converse members a `ListFoundationModels` summary publishes PER MODEL: where a
//! model's extended REASONING arrives, and which DOCUMENT formats a turn may carry to it.
//!
//! The rule under test, asserted over a SET of rows rather than over one recorded listing:
//! **each of these members is a fact of the model's own published data, so the catalogue
//! reports `converse.reasoningSupported` for a model whose line publishes extended reasoning
//! and for no other — naming WHERE that reasoning arrives, inside the answer text or in a
//! block of its own — and reports under `converse.userDocumentTypesSupported` the formats
//! that model's own published entry parses, falling back to its provider line and to the
//! empty list for a model no document block reaches.** Two models of one provider, and two
//! models of one generation, therefore answer differently where the catalogue publishes
//! different facts for them.
//!
//! Both members are RECORDED behaviour: the on-disk model declares the ten members
//! `FoundationModelSummary` carries and neither of them
//! (`smithy_query(query="shape",shape="FoundationModelSummary")` lists modelArn/modelId/
//! modelName/providerName/inputModalities/outputModalities/responseStreamingSupported/
//! customizationsSupported/inferenceTypesSupported/modelLifecycle), so the expectation here
//! is the rule above, stated per row and checked end to end through the operation.
//!
//! The rows span what the rule generalises over: a line that publishes reasoning answered in
//! its own block, two THINKING lines that publish it inside the answer text, lines of the
//! same provider that publish none, a model published with full document understanding
//! beside siblings of its own provider published with none, a provider line published with
//! PDF for every model it carries, a model that answers by SPEAKING and an embedding model
//! (neither of which carries a Converse record at all). Each row is also read back through
//! `GetFoundationModel`, so a listing and a read cannot disagree about a model.

use serde_json::Value;

use bedrock::state::{FoundationModel, FOUNDATION_MODELS};
use service_com_amazonaws_bedrock_amazonbedrockcontrolplaneservice as bedrock;

use crate::support::{
    emulator, expected_reasoning_embedded, expected_reasoning_supported,
    expected_user_document_formats, label, Emulator, Reply, REGION,
};

/// The path `ListFoundationModels` is bound to, and the prefix `GetFoundationModel` reads one
/// model under (`smithy_query(query="operation",operation="ListFoundationModels")`).
const PATH: &str = "/foundation-models";

/// Every document format a turn may carry to a model published with FULL document
/// understanding: the `DocumentFormat` values of the Amazon Bedrock Runtime model
/// (`smithy_query(query="shape",shape="DocumentFormat",
/// model_path="services/service-com-amazonaws-bedrockruntime-amazonbedrockfrontendservice/\
/// smithy-model/com-amazonaws-bedrockruntime-amazonbedrockfrontendservice.json")`), in the
/// order that shape declares them.
const EVERY_DOCUMENT_FORMAT: &[&str] = &[
    "pdf", "csv", "doc", "docx", "xls", "xlsx", "html", "txt", "md",
];

/// `DocumentFormat` — the one format a provider line published with document input for its
/// whole line parses.
const PDF_ONLY: &[&str] = &["pdf"];

/// One row of the table: a published model, what it stands for, where its reasoning arrives
/// (`None` for a model whose line publishes none) and the document formats a turn may carry
/// to it (`None` for a model that carries no Converse record at all).
struct Case {
    model_id: &'static str,
    note: &'static str,
    reasoning: Option<bool>,
    documents: Option<&'static [&'static str]>,
}

const CASES: &[Case] = &[
    Case {
        model_id: "openai.gpt-6-astra",
        note: "a line that publishes reasoning answered in a block of its own",
        reasoning: Some(false),
        documents: Some(&[]),
    },
    Case {
        model_id: "zai.glm-5.3",
        note: "another provider's line, whose reasoning arrives inside the answer text",
        reasoning: Some(true),
        documents: Some(&[]),
    },
    Case {
        model_id: "mistral.magistral-small-2509",
        note: "a THINKING line, which publishes its reasoning inside the answer text",
        reasoning: Some(true),
        documents: Some(&[]),
    },
    Case {
        model_id: "moonshot.kimi-k2-thinking",
        note: "another thinking line of another provider",
        reasoning: Some(true),
        documents: Some(&[]),
    },
    Case {
        model_id: "mistral.ministral-3-8b-instruct",
        note: "a model of the thinking line's own provider that publishes no reasoning",
        reasoning: None,
        documents: Some(&[]),
    },
    Case {
        model_id: "nvidia.nemotron-nano-3-30b",
        note: "a Nemotron line that publishes reasoning",
        reasoning: Some(false),
        documents: Some(&[]),
    },
    Case {
        model_id: "nvidia.nemotron-nano-12b-v2",
        note: "a Nemotron line of that same provider that publishes none",
        reasoning: None,
        documents: Some(&[]),
    },
    Case {
        model_id: "anthropic.claude-sonnet-5-5",
        note: "a reasoning model of the provider line published with PDF for its whole line",
        reasoning: Some(false),
        documents: Some(PDF_ONLY),
    },
    Case {
        model_id: "amazon.nova-2-lite-v1:0",
        note: "a model published with full document understanding, and with reasoning",
        reasoning: Some(false),
        documents: Some(EVERY_DOCUMENT_FORMAT),
    },
    Case {
        model_id: "amazon.nova-pro-v1:0",
        note: "another model published with full document understanding, and no reasoning",
        reasoning: None,
        documents: Some(EVERY_DOCUMENT_FORMAT),
    },
    Case {
        model_id: "amazon.nova-lite-v1:0",
        note: "a sibling of that provider published with neither",
        reasoning: None,
        documents: Some(&[]),
    },
    Case {
        model_id: "meta.llama3-3-70b-instruct-v1:0",
        note: "a provider line published with neither",
        reasoning: None,
        documents: Some(&[]),
    },
    Case {
        model_id: "amazon.nova-2-sonic-v1:0",
        note: "a model that answers by SPEAKING, so no Converse record is published for it",
        reasoning: None,
        documents: None,
    },
    Case {
        model_id: "amazon.titan-embed-text-v2:0",
        note: "an embedding model, whose answer is no turn of a conversation",
        reasoning: None,
        documents: None,
    },
];

async fn list(emu: &Emulator) -> Reply {
    emu.call_in_region(REGION, "GET", PATH, None).await
}

async fn read(emu: &Emulator, model_id: &str) -> Reply {
    emu.call_in_region(REGION, "GET", &format!("{PATH}/{}", label(model_id)), None)
        .await
}

/// Every summary the listing carries.
fn summaries(reply: &Reply) -> Vec<Value> {
    assert_eq!(
        reply.status, 200,
        "case \"the whole catalogue\": a listing must answer 200, got {} {:?}",
        reply.status, reply.body
    );
    reply
        .get("modelSummaries")
        .as_array()
        .unwrap_or_else(|| {
            panic!(
                "case \"the whole catalogue\": modelSummaries must be a present array, got {:?}",
                reply.body
            )
        })
        .clone()
}

/// The summary `model_id` is reported under.
fn summary_of(case: &str, listed: &[Value], model_id: &str) -> Value {
    listed
        .iter()
        .find(|row| row.get("modelId").and_then(Value::as_str) == Some(model_id))
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: the listing must carry {model_id:?}"))
}

/// The catalogue row `model_id` names.
fn row(case: &str, model_id: &str) -> &'static FoundationModel {
    FOUNDATION_MODELS
        .iter()
        .find(|model| model.model_id == model_id)
        .unwrap_or_else(|| panic!("case {case:?}: the catalogue must publish {model_id:?}"))
}

/// The string list `member` carries, or `None` when the member is absent.
fn string_list(value: &Value, member: &str) -> Option<Vec<String>> {
    value.get(member).map(|list| {
        list.as_array()
            .unwrap_or_else(|| panic!("member {member} must be a list, got {list:?}"))
            .iter()
            .map(|entry| {
                entry
                    .as_str()
                    .unwrap_or_else(|| panic!("member {member} must carry strings, got {entry:?}"))
                    .to_string()
            })
            .collect()
    })
}

#[tokio::test]
async fn the_reasoning_record_is_reported_for_the_lines_that_publish_reasoning() {
    let emu = emulator();
    let listed = summaries(&list(&emu).await);

    for case in CASES {
        let name = case.model_id;
        let note = case.note;
        let model = row(name, name);
        let summary = summary_of(name, &listed, name);
        let converse = summary.get("converse");
        assert_eq!(
            converse.is_some(),
            case.documents.is_some(),
            "case {name:?} ({note}): expected a Converse record to be reported {:?}, got \
             {summary:?}",
            case.documents.is_some()
        );
        let Some(converse) = converse else {
            continue;
        };

        let reasoning = converse.get("reasoningSupported");
        assert_eq!(
            reasoning.is_some(),
            case.reasoning.is_some(),
            "case {name:?} ({note}): converse.reasoningSupported is reported for a model whose \
             line publishes extended reasoning, so expected it reported {:?}, got {converse:?}",
            case.reasoning.is_some()
        );
        // The published tables the suites state independently of the handler answer the same
        // way, so a wrong row in either is caught here rather than agreed with.
        assert_eq!(
            expected_reasoning_embedded(model),
            case.reasoning,
            "case {name:?} ({note}): expected the published reasoning entry {:?}, got {:?}",
            case.reasoning,
            expected_reasoning_embedded(model)
        );
        if let (Some(reasoning), Some(embedded)) = (reasoning, case.reasoning) {
            assert_eq!(
                (
                    reasoning.get("isSupported").and_then(Value::as_bool),
                    reasoning.get("embedded").and_then(Value::as_bool),
                ),
                (Some(true), Some(embedded)),
                "case {name:?} ({note}): expected converse.reasoningSupported to report a \
                 supported reasoning arriving embedded {embedded:?}, got {reasoning:?}"
            );
        }
    }
}

#[tokio::test]
async fn the_document_formats_are_the_ones_published_for_that_model() {
    let emu = emulator();
    let listed = summaries(&list(&emu).await);

    for case in CASES {
        let name = case.model_id;
        let note = case.note;
        let model = row(name, name);
        let summary = summary_of(name, &listed, name);
        let Some(expected_formats) = case.documents else {
            assert!(
                summary.get("converse").is_none(),
                "case {name:?} ({note}): a model that answers no written turn carries no \
                 Converse record, got {summary:?}"
            );
            continue;
        };
        let converse = summary.get("converse").unwrap_or_else(|| {
            panic!("case {name:?} ({note}): a written-turn model carries a Converse record, got {summary:?}")
        });
        let expected: Vec<String> = expected_formats
            .iter()
            .map(|format| (*format).to_string())
            .collect();
        let documents = string_list(converse, "userDocumentTypesSupported");
        assert_eq!(
            documents,
            Some(expected.clone()),
            "case {name:?} ({note}): converse.userDocumentTypesSupported carries what the \
             catalogue publishes for this model, so expected {expected:?}, got {documents:?}"
        );
        // Stated independently of the handler, as the reasoning entry is.
        assert_eq!(
            expected_user_document_formats(model),
            expected_formats,
            "case {name:?} ({note}): expected the published document formats {expected_formats:?}, \
             got {:?}",
            expected_user_document_formats(model)
        );

        // A read of that one model answers what the listing carries for it.
        let reply = read(&emu, name).await;
        assert_eq!(
            reply.status, 200,
            "case {name:?} ({note}): a read of a published model must answer 200, got {} {:?}",
            reply.status, reply.body
        );
        assert_eq!(
            reply.get("modelDetails"),
            summary,
            "case {name:?} ({note}): expected the read to report the listed projection \
             {summary:?}, got {:?}",
            reply.get("modelDetails")
        );
    }
}

#[tokio::test]
async fn every_row_this_suite_names_is_a_row_the_catalogue_publishes() {
    let emu = emulator();
    let listed = summaries(&list(&emu).await);

    // A stale id in the table above would assert nothing at all, so each one is resolved
    // against the catalogue and against the listing it must appear in.
    for case in CASES {
        let name = case.model_id;
        let note = case.note;
        let model = row(name, name);
        assert_eq!(
            model.model_id, name,
            "case {name:?} ({note}): the catalogue row must be the one this case names"
        );
        let summary = summary_of(name, &listed, name);
        assert_eq!(
            summary.get("modelId").and_then(Value::as_str),
            Some(name),
            "case {name:?} ({note}): the listing must report the row under its own id, got \
             {summary:?}"
        );
        // And the reasoning entry the suites state independently names a published row too,
        // so the two tables cannot drift apart unnoticed.
        assert_eq!(
            expected_reasoning_supported(model),
            case.reasoning.is_some(),
            "case {name:?} ({note}): expected the published reasoning entry to be present {:?}",
            case.reasoning.is_some()
        );
    }
}
