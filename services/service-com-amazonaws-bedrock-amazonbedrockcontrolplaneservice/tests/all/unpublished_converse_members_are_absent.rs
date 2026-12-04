// SPDX-License-Identifier: CC0-1.0

//! A Converse member the catalogue publishes NO value for is ABSENT from the summary.
//!
//! # The rule under test
//!
//! The Converse record of a model summary reports what the model's own published LINE
//! contributes to a request — the schema of the provider-specific fields a request may carry
//! and the stop sequences the line halts at by default — only where that line publishes it.
//! For a line that publishes neither, the member is left out of the response altogether: an
//! empty JSON object is a schema and an empty list is a default stop-sequence set, so
//! reporting one states a published fact the catalogue does not carry, and a client cannot
//! tell it from a line that really documents no extra field.
//!
//! The members that answer what a turn may ATTACH are NOT such a case: the empty list there
//! is the published answer — "no attachment of this kind reaches this model" — so those
//! members stay present for every model the API reaches. This suite pins both halves, so the
//! omission cannot spread to them.
//!
//! The capability members are RECORDED behaviour: the on-disk model declares none of them
//! (`smithy_query(query="shape", shape="com.amazonaws.bedrock#FoundationModelSummary")`
//! lists modelArn/modelId/modelName/providerName/inputModalities/outputModalities/
//! responseStreamingSupported/customizationsSupported/inferenceTypesSupported/
//! modelLifecycle), and the recorded `ListFoundationModels` body carries no
//! `additionalRequestFieldsSchema` and no `stopSequencesDefault` for a model whose line
//! publishes none.
//!
//! # What the tables below generalise over
//!
//! The rows span the line that publishes a provider-specific field and lines of five other
//! providers that publish none, across a model with an image modality and models without,
//! across models offered on demand and with reserved capacity, and across a provider line
//! published with document input and lines published without; the second test then holds the
//! rule over EVERY row of the published catalogue, and the third reads one model back
//! through `GetFoundationModel` so the listing and the read cannot disagree.
//!
//! `foundation_model_capability_member_shapes.rs` pins the VALUE each of these members
//! carries where the line does publish one; this suite is about which members are there at
//! all.

use serde_json::Value;
use service_com_amazonaws_bedrock_amazonbedrockcontrolplaneservice as bedrock;

use bedrock::state::FOUNDATION_MODELS;

use crate::support::{emulator, label, Emulator, Reply, REGION};

/// The path `ListFoundationModels` is bound to, and the prefix `GetFoundationModel` reads
/// one model under (`smithy_query(query="operation",operation="ListFoundationModels")`).
const PATH: &str = "/foundation-models";

/// The two members that report what the model's published LINE contributes to a request.
const LINE_MEMBERS: &[&str] = &["additionalRequestFieldsSchema", "stopSequencesDefault"];

/// The members that report what a TURN may attach, whose empty list is the published answer
/// for a model no attachment of that kind reaches.
const ATTACHMENT_MEMBERS: &[&str] = &[
    "userDocumentTypesSupported",
    "userImageTypesSupported",
    "userVideoTypesSupported",
];

/// One row of the table: a published model, and whether its line publishes a
/// provider-specific request field.
struct LineCase {
    /// The `modelId` the listing carries the summary under.
    model_id: &'static str,
    /// What this row contributes.
    note: &'static str,
    /// Whether the catalogue publishes a provider-specific field schema for the model's
    /// line.
    publishes_a_schema: bool,
}

const LINE_CASES: &[LineCase] = &[
    LineCase {
        model_id: "openai.gpt-6-astra",
        note: "the one line this catalogue publishes a provider-specific request field for",
        publishes_a_schema: true,
    },
    LineCase {
        model_id: "openai.gpt-6-sol",
        note: "a second model of that same line",
        publishes_a_schema: true,
    },
    LineCase {
        model_id: "anthropic.claude-sonnet-4-20250514-v1:0",
        note: "a line published with document input and no extra request field",
        publishes_a_schema: false,
    },
    LineCase {
        model_id: "amazon.nova-pro-v1:0",
        note: "a model AWS publishes itself, offered with reserved capacity, taking an image",
        publishes_a_schema: false,
    },
    LineCase {
        model_id: "meta.llama3-1-8b-instruct-v1:0",
        note: "a text-only line of a third party",
        publishes_a_schema: false,
    },
    LineCase {
        model_id: "mistral.mistral-7b-instruct-v0:2",
        note: "another third-party line, with a ceiling published per model",
        publishes_a_schema: false,
    },
    LineCase {
        model_id: "qwen.qwen3-32b-v1:0",
        note: "a line whose provider publishes no ceiling at all",
        publishes_a_schema: false,
    },
];

async fn list(emu: &Emulator) -> Reply {
    emu.call_in_region(REGION, "GET", PATH, None).await
}

async fn read(emu: &Emulator, model_id: &str) -> Reply {
    emu.call_in_region(
        REGION,
        "GET",
        &format!("{PATH}/{}", label(model_id)),
        None,
    )
    .await
}

fn summaries(listing: &Reply) -> Vec<Value> {
    assert_eq!(
        listing.status, 200,
        "ListFoundationModels must answer 200, got {} {:?}",
        listing.status, listing.body
    );
    listing
        .get("modelSummaries")
        .as_array()
        .cloned()
        .unwrap_or_else(|| {
            panic!(
                "modelSummaries must be a present array, got {:?}",
                listing.body
            )
        })
}

/// The summary of `model_id`, or a panic naming the model that is missing.
fn summary_of<'rows>(rows: &'rows [Value], model_id: &str) -> &'rows Value {
    rows.iter()
        .find(|row| row.get("modelId").and_then(Value::as_str) == Some(model_id))
        .unwrap_or_else(|| panic!("the listing must carry the published model {model_id:?}"))
}

/// The Converse record of `summary`, or `None` for a model the API does not reach.
fn converse_of(summary: &Value) -> Option<&serde_json::Map<String, Value>> {
    summary.get("converse").and_then(Value::as_object)
}

#[tokio::test]
async fn a_line_member_is_reported_only_where_the_line_publishes_it() {
    let emu = emulator();
    let listed = summaries(&list(&emu).await);

    for row in LINE_CASES {
        let case = row.model_id;
        let note = row.note;
        let summary = summary_of(&listed, case);
        let converse = converse_of(summary).unwrap_or_else(|| {
            panic!("case {case:?} ({note}): a conversational model carries a Converse record, got {summary:?}")
        });

        // The member is PRESENT exactly where the line publishes a schema — and it is the
        // key itself that is absent otherwise, not a key carrying an empty value.
        assert_eq!(
            converse.contains_key("additionalRequestFieldsSchema"),
            row.publishes_a_schema,
            "case {case:?} ({note}): converse.additionalRequestFieldsSchema is reported for a \
             line that publishes one ({:?}) and for no other, got {converse:?}",
            row.publishes_a_schema
        );
        if row.publishes_a_schema {
            let schema = converse
                .get("additionalRequestFieldsSchema")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let parsed: Value = serde_json::from_str(schema).unwrap_or_else(|error| {
                panic!(
                    "case {case:?} ({note}): the schema must be JSON, and {schema:?} does not \
                     parse: {error}"
                )
            });
            assert!(
                parsed.get("reasoning_config").is_some(),
                "case {case:?} ({note}): the published schema names the provider-specific field \
                 the line documents, got {parsed:?}"
            );
        }

        // No line this catalogue carries publishes a default stop-sequence set.
        assert!(
            !converse.contains_key("stopSequencesDefault"),
            "case {case:?} ({note}): a line that publishes no default stop sequence carries no \
             converse.stopSequencesDefault, got {converse:?}"
        );

        // And what a turn may attach keeps its published answer, empty or not.
        for member in ATTACHMENT_MEMBERS {
            assert!(
                converse.get(*member).is_some_and(Value::is_array),
                "case {case:?} ({note}): converse.{member} reports what a turn may attach, as a \
                 list that is empty where nothing of that kind reaches the model, got \
                 {converse:?}"
            );
        }
    }
}

#[tokio::test]
async fn no_catalogued_model_reports_a_line_member_its_line_does_not_publish() {
    let emu = emulator();
    let listed = summaries(&list(&emu).await);
    let mut reported_a_schema = 0_usize;

    for model in FOUNDATION_MODELS {
        let case = model.model_id;
        let summary = summary_of(&listed, case);
        let Some(converse) = converse_of(summary) else {
            // A model the Converse API does not reach carries no Converse record at all,
            // which `foundation_model_capability_member_shapes.rs` is the suite for.
            continue;
        };
        let published = bedrock::state::model_additional_request_fields_schema(model);
        assert_eq!(
            converse
                .get("additionalRequestFieldsSchema")
                .and_then(Value::as_str)
                .map(str::to_string),
            published,
            "case {case:?}: the member reports what the model's line publishes, and nothing \
             where it publishes nothing, got {converse:?}"
        );
        if published.is_some() {
            reported_a_schema += 1;
        }
        assert!(
            !converse.contains_key("stopSequencesDefault"),
            "case {case:?}: no line publishes a default stop-sequence set, so no model reports \
             one, got {converse:?}"
        );
    }

    assert!(
        reported_a_schema > 0,
        "the catalogue must publish a provider-specific field schema for at least one line, or \
         this suite only pins absences"
    );
}

#[tokio::test]
async fn a_read_reports_the_same_members_as_the_listing() {
    let emu = emulator();
    let listed = summaries(&list(&emu).await);

    for row in LINE_CASES {
        let case = row.model_id;
        let summary = summary_of(&listed, case);
        let reply = read(&emu, case).await;
        assert_eq!(
            reply.status, 200,
            "case {case:?}: a read of a published model must answer 200, got {} {:?}",
            reply.status, reply.body
        );
        let details = reply.get("modelDetails");
        let read_converse = details.get("converse").cloned().unwrap_or(Value::Null);
        assert_eq!(
            read_converse,
            summary.get("converse").cloned().unwrap_or(Value::Null),
            "case {case:?}: the read must report the Converse record the listing does, got \
             {read_converse:?}"
        );
        for member in LINE_MEMBERS {
            let in_read = read_converse
                .as_object()
                .is_some_and(|record| record.contains_key(*member));
            let in_listing = converse_of(summary).is_some_and(|record| record.contains_key(*member));
            assert_eq!(
                in_read, in_listing,
                "case {case:?} / {member}: a listing and a read agree about whether the member \
                 is reported at all, got {in_read:?} against {in_listing:?}"
            );
        }
    }
}
