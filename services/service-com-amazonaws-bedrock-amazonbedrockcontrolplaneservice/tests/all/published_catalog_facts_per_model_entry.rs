// SPDX-License-Identifier: CC0-1.0

//! Every capability `ListFoundationModels` publishes for a foundation model is read off THAT
//! MODEL's own published entry.
//!
//! The rule under test, asserted over a SET of rows rather than over one recorded listing:
//! **the catalogue is a per-model fact table, so each attribute it publishes for a model is
//! an independent published fact of that model — it is never derived from another published
//! attribute of the same model, from the model's provider, or from the line the model belongs
//! to.** Two models that share their provider, their line, their modalities and their
//! streaming therefore report different capabilities whenever the catalogue publishes
//! different facts for them.
//!
//! The members this suite covers, each of which was derived from something other than the
//! model's own entry before:
//!
//! 1. `featuresSupported.countTokens` — a count is the MODEL's own tokenizer's, so the models
//!    a count is answered for are published model by model and not for a whole provider.
//! 2. `featuresSupported.promptCaching` and `explicitPromptCaching.isSupported` — prompt
//!    caching has a supported-models table of its own, so two models of one provider differ.
//! 3. `converse.additionalRequestFieldsSchema` — which VALUES of a provider-specific field a
//!    model accepts is published with that model's own entry, so two models of ONE line
//!    publish two effort sets, and a model whose entry publishes no such field reports no
//!    such member at all.
//! 4. `converse.reasoningSupported.embedded` — where a model's reasoning arrives is published
//!    per model, so two models of one provider differ on it.
//! 5. `featuresSupported.batchInference` and `batchSupported` — batch inference publishes one
//!    supported-models table per REGION SCOPE, and the feature's table for a scope is
//!    published apart from the models a model-invocation JOB accepts in that scope, so a
//!    model the feature's table lists is not thereby a model a job accepts.
//! 6. `inferenceTypesSupported` and `modelFamily` — a model Amazon Bedrock offers only
//!    through a cross-region inference profile publishes that rather than an on-demand
//!    offering, and the family is the branded LINE the provider publishes the model under,
//!    which for a line branded per minor version carries that version.
//! 7. `converse.userImageTypesSupported` — the formats a turn may carry TO the model follow
//!    the modalities the model's own row takes, so a vision model of a provider reports them
//!    where a text-only model of the same provider reports none.
//!
//! The ten members the on-disk shape declares are modelled
//! (`smithy_query(query="shape",shape="FoundationModelSummary")` lists modelArn/modelId/
//! modelName/providerName/inputModalities/outputModalities/responseStreamingSupported/
//! customizationsSupported/inferenceTypesSupported/modelLifecycle); every capability member
//! beside them is RECORDED behaviour, so the expectations below are the published per-model
//! facts this catalogue carries, stated row by row rather than read back off the handler.

use serde_json::Value;

use service_com_amazonaws_bedrock_amazonbedrockcontrolplaneservice as bedrock;

use crate::support::{emulator, label, Emulator, Reply, REGION};

/// The path `ListFoundationModels` is bound to, and the prefix `GetFoundationModel` reads one
/// model under (`smithy_query(query="operation",operation="ListFoundationModels")`).
const PATH: &str = "/foundation-models";

/// The graded reasoning efforts a model whose published entry carries the reasoning-effort
/// field may be asked for.
const REASONING_EFFORT: &str = concat!(
    r#"{"reasoning_config":{"type":"enum","default":"medium","#,
    r#""enum":["low","medium","high","xhigh","max"]}}"#
);

/// The same field for a model whose entry also lets a caller ask for NO reasoning at all.
const REASONING_EFFORT_WITH_NONE: &str = concat!(
    r#"{"reasoning_config":{"type":"enum","default":"medium","#,
    r#""enum":["none","low","medium","high","xhigh","max"]}}"#
);

/// `InferenceType` as the catalogue publishes it for a model offered on demand.
const ON_DEMAND: &[&str] = &["ON_DEMAND"];
/// The same beside the reserved capacity AWS sells over the model.
const ON_DEMAND_AND_PROVISIONED: &[&str] = &["ON_DEMAND", "PROVISIONED"];
/// What the catalogue publishes for a model reached through a cross-region inference profile
/// alone, which is neither an on-demand nor a reserved-capacity offering.
const INFERENCE_PROFILE: &[&str] = &["INFERENCE_PROFILE"];

/// One row: a published model and every per-model fact this suite asserts the summary reports
/// for it.
struct Case {
    model_id: &'static str,
    /// What the row stands for — which published answer makes it differ from its siblings.
    note: &'static str,
    model_family: &'static str,
    inference_types: &'static [&'static str],
    /// Whether each region scope's own batch-inference FEATURE table lists the model.
    feature_in_region: bool,
    feature_cross_region: bool,
    /// Whether a model-invocation JOB accepts the model in that scope, which the feature's
    /// own table is no statement about.
    job_in_region: bool,
    job_cross_region: bool,
    count_tokens: bool,
    prompt_caching: bool,
    /// Where the model's reasoning arrives, or `None` for a model whose entry publishes none.
    reasoning_embedded: Option<bool>,
    /// The provider-specific request fields the model's own entry publishes, if any.
    request_fields_schema: Option<&'static str>,
    /// Whether a turn may carry an IMAGE to the model, which its row's modalities decide.
    takes_an_image: bool,
}

/// The table. Every flag it asserts is answered BOTH ways by some row, and the rows that
/// differ on a flag are chosen to AGREE on whatever the emulator used to derive that flag
/// from: two Anthropic Claude models for the token count, two Z AI models for prompt caching
/// and for where reasoning arrives, two models of one OpenAI line for the request-field
/// schema, two Mistral AI models for the image formats, and one model whose batch-inference
/// FEATURE scopes differ from the scopes a batch JOB accepts it in.
const CASES: &[Case] = &[
    Case {
        model_id: "anthropic.claude-opus-4-6-v1",
        note: "a token count is answered for it, prompt caching is published for it, and only \
               the CROSS-REGION batch tables list it",
        model_family: "Claude Opus 4",
        inference_types: ON_DEMAND,
        feature_in_region: false,
        feature_cross_region: true,
        job_in_region: false,
        job_cross_region: true,
        count_tokens: true,
        prompt_caching: true,
        reasoning_embedded: Some(false),
        request_fields_schema: None,
        takes_an_image: true,
    },
    Case {
        model_id: "anthropic.claude-opus-4-7",
        note: "a model of the SAME provider and line no token count is answered for, which \
               no batch table lists",
        model_family: "Claude Opus 4",
        inference_types: ON_DEMAND,
        feature_in_region: false,
        feature_cross_region: false,
        job_in_region: false,
        job_cross_region: false,
        count_tokens: false,
        prompt_caching: true,
        reasoning_embedded: Some(false),
        request_fields_schema: None,
        takes_an_image: true,
    },
    Case {
        model_id: "zai.glm-5",
        note: "prompt caching is published for no model of this line, its reasoning arrives \
               in a block of its own, and only the in-region batch tables list it",
        model_family: "GLM-5",
        inference_types: ON_DEMAND,
        feature_in_region: true,
        feature_cross_region: false,
        job_in_region: true,
        job_cross_region: false,
        count_tokens: false,
        prompt_caching: false,
        reasoning_embedded: Some(false),
        request_fields_schema: None,
        takes_an_image: false,
    },
    Case {
        model_id: "zai.glm-5.3",
        note: "a model of the SAME provider and line prompt caching IS published for, whose \
               reasoning arrives inside the answer text",
        model_family: "GLM-5",
        inference_types: ON_DEMAND,
        feature_in_region: false,
        feature_cross_region: false,
        job_in_region: false,
        job_cross_region: false,
        count_tokens: false,
        prompt_caching: true,
        reasoning_embedded: Some(true),
        request_fields_schema: None,
        takes_an_image: false,
    },
    Case {
        model_id: "openai.gpt-6-astra",
        note: "a model whose entry publishes the GRADED reasoning efforts, offered through a \
               cross-region inference profile alone",
        model_family: "GPT-6",
        inference_types: INFERENCE_PROFILE,
        feature_in_region: false,
        feature_cross_region: false,
        job_in_region: false,
        job_cross_region: false,
        count_tokens: false,
        prompt_caching: false,
        reasoning_embedded: Some(false),
        request_fields_schema: Some(REASONING_EFFORT),
        takes_an_image: true,
    },
    Case {
        model_id: "openai.gpt-6-luna",
        note: "a model of the SAME line whose entry also publishes the option to spend NO \
               reasoning",
        model_family: "GPT-6",
        inference_types: INFERENCE_PROFILE,
        feature_in_region: false,
        feature_cross_region: false,
        job_in_region: false,
        job_cross_region: false,
        count_tokens: false,
        prompt_caching: false,
        reasoning_embedded: Some(false),
        request_fields_schema: Some(REASONING_EFFORT_WITH_NONE),
        takes_an_image: true,
    },
    Case {
        model_id: "openai.gpt-5.4",
        note: "an earlier generation of that provider, branded under its own MINOR-versioned \
               family",
        model_family: "GPT-5.4",
        inference_types: INFERENCE_PROFILE,
        feature_in_region: false,
        feature_cross_region: false,
        job_in_region: false,
        job_cross_region: false,
        count_tokens: false,
        prompt_caching: false,
        reasoning_embedded: Some(false),
        request_fields_schema: Some(REASONING_EFFORT_WITH_NONE),
        takes_an_image: true,
    },
    Case {
        model_id: "openai.gpt-oss-120b-1:0",
        note: "an open-weight model of that same provider, offered ON DEMAND, publishing no \
               provider-specific request field, and listed by the in-region batch-inference \
               FEATURE table while no job accepts it",
        model_family: "GPT-OSS",
        inference_types: ON_DEMAND,
        feature_in_region: true,
        feature_cross_region: false,
        job_in_region: false,
        job_cross_region: false,
        count_tokens: false,
        prompt_caching: false,
        reasoning_embedded: Some(false),
        request_fields_schema: None,
        takes_an_image: false,
    },
    Case {
        model_id: "meta.llama3-1-70b-instruct-v1:0",
        note: "a model BOTH batch tables list, offered on demand with reserved capacity \
               beside it",
        model_family: "Llama 3.1",
        inference_types: ON_DEMAND_AND_PROVISIONED,
        feature_in_region: true,
        feature_cross_region: true,
        job_in_region: true,
        job_cross_region: true,
        count_tokens: false,
        prompt_caching: false,
        reasoning_embedded: None,
        request_fields_schema: None,
        takes_an_image: false,
    },
    Case {
        model_id: "mistral.ministral-3-8b-instruct",
        note: "a VISION model, so a turn may carry an image to it",
        model_family: "Ministral 3",
        inference_types: ON_DEMAND,
        feature_in_region: true,
        feature_cross_region: false,
        job_in_region: true,
        job_cross_region: false,
        count_tokens: false,
        prompt_caching: false,
        reasoning_embedded: None,
        request_fields_schema: None,
        takes_an_image: true,
    },
    Case {
        model_id: "mistral.devstral-2-123b",
        note: "a model of the SAME provider that takes text alone, so no image reaches it",
        model_family: "Devstral 2",
        inference_types: ON_DEMAND,
        feature_in_region: true,
        feature_cross_region: false,
        job_in_region: true,
        job_cross_region: false,
        count_tokens: false,
        prompt_caching: false,
        reasoning_embedded: None,
        request_fields_schema: None,
        takes_an_image: false,
    },
];

/// The OpenAI GPT-5.6 models and the one instant their line was launched at: the three were
/// made available TOGETHER, so the catalogue publishes one launch instant for all of them.
const GPT_5_6_MODELS: &[&str] = &[
    "openai.gpt-5.6-luna",
    "openai.gpt-5.6-sol",
    "openai.gpt-5.6-terra",
];

/// `FoundationModelLifecycle$startOfLifeTime` for that line — "Launch time when the model
/// first becomes available"
/// (`smithy_query(query="shape",shape="FoundationModelLifecycle")`).
const GPT_5_6_LAUNCH: &str = "2026-08-13T17:00:00Z";

/// The family the GPT-5.6 models are branded under.
const GPT_5_6_FAMILY: &str = "GPT-5.6";

async fn list(emu: &Emulator) -> Reply {
    emu.call_in_region(REGION, "GET", PATH, None).await
}

async fn read(emu: &Emulator, model_id: &str) -> Reply {
    emu.call_in_region(REGION, "GET", &format!("{PATH}/{}", label(model_id)), None)
        .await
}

/// Every summary a listing carries.
fn summaries(case: &str, reply: &Reply) -> Vec<Value> {
    assert_eq!(
        reply.status, 200,
        "case {case:?}: a listing must answer 200, got {} {:?}",
        reply.status, reply.body
    );
    reply
        .get("modelSummaries")
        .as_array()
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: modelSummaries must be a present array, got {:?}",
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

/// The boolean `member` of `value`, or `None` when the member is absent.
fn flag(value: &Value, member: &str) -> Option<bool> {
    value.get(member).and_then(Value::as_bool)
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
async fn every_published_capability_is_read_off_the_models_own_entry() {
    let emu = emulator();
    let listed = summaries("the whole catalogue", &list(&emu).await);

    // The table has to answer every flag BOTH ways, or a row that agrees with a derivation
    // would pass under it.
    for (member, answers) in [
        (
            "featuresSupported.countTokens",
            CASES.iter().map(|case| case.count_tokens).collect::<Vec<_>>(),
        ),
        (
            "featuresSupported.promptCaching",
            CASES.iter().map(|case| case.prompt_caching).collect(),
        ),
        (
            "featuresSupported.batchInference.inRegion",
            CASES.iter().map(|case| case.feature_in_region).collect(),
        ),
        (
            "featuresSupported.batchInference.crossRegion",
            CASES.iter().map(|case| case.feature_cross_region).collect(),
        ),
        (
            "batchSupported.baseModelSupported",
            CASES.iter().map(|case| case.job_in_region).collect(),
        ),
        (
            "converse.userImageTypesSupported",
            CASES.iter().map(|case| case.takes_an_image).collect(),
        ),
    ] {
        assert!(
            answers.contains(&true) && answers.contains(&false),
            "case {member:?}: the table must span both published answers for the rule to \
             bite, got {answers:?}"
        );
    }

    // The feature's own table and the models a job accepts are two published facts, so some
    // row has to answer them differently or either could be read off the other.
    assert!(
        CASES.iter().any(|case| case.feature_in_region != case.job_in_region
            || case.feature_cross_region != case.job_cross_region),
        "case \"the batch scopes\": the table must carry a model whose batch-inference \
         feature scopes and job scopes differ for the rule to bite"
    );

    for case in CASES {
        let name = case.model_id;
        let note = case.note;
        let summary = summary_of(name, &listed, name);

        let reported_types = string_list(&summary, "inferenceTypesSupported");
        let expected_types: Vec<String> = case
            .inference_types
            .iter()
            .map(|value| (*value).to_string())
            .collect();
        assert_eq!(
            reported_types,
            Some(expected_types.clone()),
            "case {name:?} ({note}): expected inferenceTypesSupported {expected_types:?}, got \
             {reported_types:?}"
        );
        assert_eq!(
            summary.get("modelFamily").and_then(Value::as_str),
            Some(case.model_family),
            "case {name:?} ({note}): expected modelFamily {:?}, got {summary:?}",
            case.model_family
        );

        let features = summary.get("featuresSupported").unwrap_or_else(|| {
            panic!("case {name:?} ({note}): every offered model reports featuresSupported")
        });
        assert_eq!(
            flag(features, "countTokens"),
            Some(case.count_tokens),
            "case {name:?} ({note}): expected featuresSupported.countTokens {:?}, got \
             {features:?}",
            case.count_tokens
        );
        assert_eq!(
            flag(features, "promptCaching"),
            Some(case.prompt_caching),
            "case {name:?} ({note}): expected featuresSupported.promptCaching {:?}, got \
             {features:?}",
            case.prompt_caching
        );
        assert_eq!(
            flag(features, "provisionedThroughput"),
            Some(case.inference_types.contains(&"PROVISIONED")),
            "case {name:?} ({note}): reserved capacity is sold over exactly the models the \
             catalogue offers it under, got {features:?}"
        );
        let caching = summary.get("explicitPromptCaching").unwrap_or_else(|| {
            panic!("case {name:?} ({note}): every offered model reports explicitPromptCaching")
        });
        assert_eq!(
            flag(caching, "isSupported"),
            Some(case.prompt_caching),
            "case {name:?} ({note}): explicitPromptCaching reads the same published feature as \
             the feature record, so expected {:?}, got {caching:?}",
            case.prompt_caching
        );

        // Each region scope answers out of its OWN supported-models table, so one scope's
        // answer is not the other's.
        let batch_inference = features.get("batchInference").unwrap_or_else(|| {
            panic!("case {name:?} ({note}): batch inference answers per region scope")
        });
        for (scope, published) in [
            ("inRegion", case.feature_in_region),
            ("crossRegion", case.feature_cross_region),
        ] {
            assert_eq!(
                flag(batch_inference, scope),
                Some(published),
                "case {name:?} ({note}): expected featuresSupported.batchInference.{scope} \
                 {published:?}, got {batch_inference:?}"
            );
        }
        let batch = summary.get("batchSupported").unwrap_or_else(|| {
            panic!("case {name:?} ({note}): a model that answers a turn reports batchSupported")
        });
        assert_eq!(
            (
                flag(batch, "baseModelSupported"),
                flag(batch, "crossRegionSupported")
            ),
            (Some(case.job_in_region), Some(case.job_cross_region)),
            "case {name:?} ({note}): expected batchSupported to report {:?} and {:?}, got \
             {batch:?}",
            case.job_in_region,
            case.job_cross_region
        );

        let converse = summary.get("converse").unwrap_or_else(|| {
            panic!("case {name:?} ({note}): a model that answers a written turn reports converse")
        });

        // A member whose value the model's own entry publishes is reported where that entry
        // carries one and is ABSENT otherwise, rather than carrying an empty value of its own
        // type.
        let schema = converse
            .get("additionalRequestFieldsSchema")
            .and_then(Value::as_str);
        assert_eq!(
            schema,
            case.request_fields_schema,
            "case {name:?} ({note}): expected converse.additionalRequestFieldsSchema {:?}, got \
             {schema:?}",
            case.request_fields_schema
        );
        if let Some(schema) = schema {
            let parsed: Value = serde_json::from_str(schema).unwrap_or_else(|error| {
                panic!(
                    "case {name:?} ({note}): the schema must be JSON, and {schema:?} does not \
                     parse: {error}"
                )
            });
            assert!(
                parsed.is_object(),
                "case {name:?} ({note}): expected the schema to be a JSON object, got {parsed:?}"
            );
        }

        let reasoning = converse.get("reasoningSupported");
        assert_eq!(
            reasoning.is_some(),
            case.reasoning_embedded.is_some(),
            "case {name:?} ({note}): converse.reasoningSupported is reported for a model whose \
             entry publishes reasoning ({:?}) and for no other, got {converse:?}",
            case.reasoning_embedded.is_some()
        );
        if let (Some(reasoning), Some(embedded)) = (reasoning, case.reasoning_embedded) {
            assert_eq!(
                (flag(reasoning, "isSupported"), flag(reasoning, "embedded")),
                (Some(true), Some(embedded)),
                "case {name:?} ({note}): expected converse.reasoningSupported to report a \
                 supported capability arriving embedded {embedded:?}, got {reasoning:?}"
            );
        }

        // The formats a turn may carry TO the model follow the modalities its row takes: the
        // published set for a model that takes an image, and the EMPTY list for one that does
        // not — "no image reaches this model" is a published answer a client can act on.
        let images = string_list(converse, "userImageTypesSupported").unwrap_or_else(|| {
            panic!(
                "case {name:?} ({note}): every model the Converse API reaches answers what an \
                 image block may carry, got {converse:?}"
            )
        });
        assert_eq!(
            !images.is_empty(),
            case.takes_an_image,
            "case {name:?} ({note}): expected converse.userImageTypesSupported to be \
             {}, got {images:?}",
            if case.takes_an_image {
                "the published format set"
            } else {
                "empty"
            }
        );
    }
}

#[tokio::test]
async fn the_models_of_one_launched_line_publish_one_launch_instant_and_one_family() {
    let emu = emulator();
    let listed = summaries("the whole catalogue", &list(&emu).await);

    for model_id in GPT_5_6_MODELS {
        let summary = summary_of(model_id, &listed, model_id);
        assert_eq!(
            summary.get("modelFamily").and_then(Value::as_str),
            Some(GPT_5_6_FAMILY),
            "case {model_id:?}: the models of one branded line carry one family, expected \
             {GPT_5_6_FAMILY:?}, got {summary:?}"
        );
        let lifecycle = summary.get("modelLifecycle").unwrap_or_else(|| {
            panic!("case {model_id:?}: every offered model reports its lifecycle")
        });
        assert_eq!(
            lifecycle.get("startOfLifeTime").and_then(Value::as_str),
            Some(GPT_5_6_LAUNCH),
            "case {model_id:?}: the models launched together carry one launch instant, \
             expected {GPT_5_6_LAUNCH:?}, got {lifecycle:?}"
        );
    }
}

#[tokio::test]
async fn the_listing_and_the_read_report_one_catalogue_entry() {
    let emu = emulator();
    let listed = summaries("the whole catalogue", &list(&emu).await);

    // A listing and a read answer out of the SAME published entry, so a capability one of
    // them reports is the capability the other reports.
    for case in CASES {
        let name = case.model_id;
        let listing = summary_of(name, &listed, name);
        let reply = read(&emu, name).await;
        assert_eq!(
            reply.status, 200,
            "case {name:?} ({}): a published model must read back 200, got {} {:?}",
            case.note, reply.status, reply.body
        );
        let details = reply.get("modelDetails");
        for member in [
            "modelFamily",
            "inferenceTypesSupported",
            "featuresSupported",
            "explicitPromptCaching",
            "batchSupported",
            "converse",
            "modelLifecycle",
        ] {
            assert_eq!(
                details.get(member),
                listing.get(member),
                "case {name:?} ({}): the read and the listing report one entry, so {member} \
                 must agree, got {:?} and {:?}",
                case.note,
                details.get(member),
                listing.get(member)
            );
        }
    }
}

#[test]
fn the_published_catalogue_carries_every_model_this_suite_names() {
    // The rows name published models, so a row whose id leaves the catalogue is a row that
    // stops asserting anything; fail loudly instead.
    for model_id in CASES
        .iter()
        .map(|case| case.model_id)
        .chain(GPT_5_6_MODELS.iter().copied())
    {
        assert!(
            bedrock::state::FOUNDATION_MODELS
                .iter()
                .any(|model| model.model_id == model_id),
            "case {model_id:?}: the catalogue must publish every model this suite names"
        );
    }
}
