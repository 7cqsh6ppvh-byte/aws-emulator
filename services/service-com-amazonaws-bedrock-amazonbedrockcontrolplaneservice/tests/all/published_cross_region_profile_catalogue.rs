// SPDX-License-Identifier: CC0-1.0

//! WHICH cross-region inference profiles Amazon Bedrock publishes: the membership of the
//! `SYSTEM_DEFINED` catalogue `ListInferenceProfiles` reports, read end to end over the
//! same `MultiServiceRouter` the emulator boots.
//!
//! # The rules under test
//!
//! 1. **The profile catalogue covers the model catalogue**: Amazon Bedrock publishes one
//!    cross-region inference profile per model it offers that ANSWERS WITH A TURN OF TEXT —
//!    `outputModalities` is `["TEXT"]`
//!    (`smithy_query(query="shape",shape="FoundationModelSummary")`) — in each geography
//!    that holds at least two of the regions that model is offered in, and publishes none
//!    over a model that answers with an image, an embedding vector or a spoken turn, which
//!    is invoked in a region that holds it. A profile OUTLIVES the offering of its model, so
//!    the catalogue also carries one over each model this service offers no longer whose
//!    profile AWS goes on publishing (`crate::state`'s `PAST_END_OF_LIFE_MODELS`), and a
//!    `:`-qualified spelling of a model already published carries no second profile, because
//!    it names that same model.
//! 2. **A model offered through such a profile ALONE is therefore routable**: a catalogue
//!    row whose `inferenceTypesSupported` is `["INFERENCE_PROFILE"]` is invoked by naming a
//!    cross-region profile rather than the model, so the listing must carry that profile and
//!    `GetInferenceProfile` must resolve it — otherwise nothing can invoke the model at all.
//! 3. **Each published profile carries its own identity**: the id `<geography>.<modelId>`,
//!    the `inference-profile` ARN of the region it was listed in, one `models[].modelArn`
//!    per region it routes to, `ACTIVE` and `SYSTEM_DEFINED`, and two instants that are no
//!    earlier than either the day cross-region profiles began being published or its own
//!    model's launch.
//!
//! # What the tables below generalise over
//!
//! The rows span the three geographies the catalogue publishes (of three different sizes)
//! and a region belonging to none; models published by AWS itself and by eight third
//! parties; models offered on demand, with reserved capacity and through a cross-region
//! profile alone; models still offered and models offered no longer; and profiles published
//! the day the capability began, with their own model and later than both. Every pinned row
//! names a profile the issue did not cite.

use std::collections::BTreeSet;

use serde_json::Value;
use service_com_amazonaws_bedrock_amazonbedrockcontrolplaneservice as bedrock;

use crate::support::{
    date_time_seconds, emulator, foundation_model_arn, inference_profile_geography_of, label,
    profile_model_id, published_profile_ids_by_rule, routed_region_count, Emulator, Reply, ACCOUNT,
    REGION,
};

/// The two values `InferenceProfileType` admits, and the one status an inference profile
/// carries (`smithy_query(query="shape",shape="InferenceProfileType,InferenceProfileStatus")`).
const SYSTEM_DEFINED: &str = "SYSTEM_DEFINED";
const PROFILE_ACTIVE: &str = "ACTIVE";

/// `InferenceProfileModels` is `@length(min: 1, max: 5)`
/// (`smithy_query(query="shape",shape="InferenceProfileModels")`), so a profile reports at
/// most five routed regions, and at least the two that make routing cross-region.
const MIN_ROUTED_MODELS: usize = 2;
const MAX_ROUTED_MODELS: usize = 5;

/// `inferenceTypesSupported` for a model Amazon Bedrock offers ONLY through a cross-region
/// inference profile — recorded behaviour the catalogue publishes beside the two values
/// `InferenceType` declares (`smithy_query(query="shape",shape="InferenceType")`).
const INFERENCE_PROFILE_ONLY: &str = "INFERENCE_PROFILE";

/// `(case, region)` rows: one region of each geography the catalogue publishes, a second
/// region of one of them, and a region belonging to none.
const REGIONS: &[(&str, &str)] = &[
    ("a region of the us geography", REGION),
    ("another region of the us geography", "us-east-2"),
    ("a region of the eu geography", "eu-north-1"),
    ("a region of the apac geography", "ap-south-1"),
    ("a region of no geography", "sa-east-1"),
];

/// One profile this suite pins by hand: `(the region to read it in, the profile id, how many
/// regions it routes to)`.
///
/// Each row names a profile the issue did not cite, and the rows span what the rule
/// generalises over: a model offered through a cross-region profile ALONE, a model published
/// by AWS itself, models published by four third parties, a model offered no longer, each of
/// the three geographies, and the three geography sizes. The ids are
/// `<geography prefix>.<modelId>` over `modelId`s `ListFoundationModels` reports (or
/// `crate::state`'s `PAST_END_OF_LIFE_MODELS` carries), and the routed counts are the
/// regions of that geography the model is offered in.
struct PinnedProfile {
    case: &'static str,
    region: &'static str,
    profile_id: &'static str,
    routed: usize,
}

const PINNED_PROFILES: &[PinnedProfile] = &[
    PinnedProfile {
        case: "a model offered through a cross-region profile alone",
        region: REGION,
        profile_id: "us.openai.gpt-6-astra",
        routed: 3,
    },
    PinnedProfile {
        case: "a model offered through a cross-region profile alone, in the eu geography",
        region: "eu-west-3",
        profile_id: "eu.openai.gpt-5.4",
        routed: 4,
    },
    PinnedProfile {
        case: "a model that answers about a video turn",
        region: REGION,
        profile_id: "us.twelvelabs.pegasus-1-2-v1:0",
        routed: 3,
    },
    PinnedProfile {
        case: "a model published by a provider the issue did not cite",
        region: "ap-southeast-2",
        profile_id: "apac.zai.glm-5",
        routed: 5,
    },
    PinnedProfile {
        case: "a model AWS publishes itself",
        region: "eu-central-1",
        profile_id: "eu.amazon.nova-micro-v1:0",
        routed: 4,
    },
    PinnedProfile {
        case: "a model offered with reserved capacity beside on demand",
        region: REGION,
        profile_id: "us.mistral.mistral-large-2407-v1:0",
        routed: 3,
    },
    PinnedProfile {
        case: "a model this service offers no longer",
        region: REGION,
        profile_id: "us.anthropic.claude-3-sonnet-20240229-v1:0",
        routed: 2,
    },
    PinnedProfile {
        case: "a model launched long after the capability",
        region: REGION,
        profile_id: "us.anthropic.claude-sonnet-4-5-20250929-v1:0",
        routed: 3,
    },
];

/// Model ids this emulator's catalogue publishes NO cross-region profile over, with why —
/// `(case, modelId)`.
///
/// The rows span every reason the rule gives: a model that answers with an image, one that
/// answers with an embedding vector, one that answers a SPOKEN turn, and the `:`-qualified
/// spelling of a model the catalogue already publishes a profile over.
const UNROUTED_MODELS: &[(&str, &str)] = &[
    ("a model that answers with an image", "stability.sd3-5-large-v1:0"),
    (
        "a model that answers with an embedding vector",
        "amazon.titan-embed-text-v2:0",
    ),
    ("a model that answers a spoken turn", "amazon.nova-2-sonic-v1:0"),
    (
        "the qualified spelling of a published model",
        "cohere.command-text-v14:7:4k",
    ),
];

/// The day Amazon Bedrock began publishing cross-region inference profiles: no profile came
/// into being before the capability it belongs to was offered, which is the lower bound
/// every published instant is held to here.
const CAPABILITY_FIRST_DAY: &str = "2024-08-26T00:00:00Z";

/// Every instant the published catalogues state for a profile or for the model behind one
/// is an RFC 3339 `date-time`, so a misspelled row fails HERE — in a release build as well
/// as a debug one — rather than being read as an instant it does not carry.
#[test]
fn every_published_instant_of_the_catalogue_parses() {
    for profile in bedrock::state::published_cross_region_profiles() {
        let case = profile.model.model_id;
        for (member, instant) in [
            ("createdAt", profile.published_at),
            ("updatedAt", profile.last_revised_at),
            ("the model's launch", profile.model.start_of_life_time),
        ] {
            // Panics naming the row and the text when it is not an RFC 3339 instant.
            let seconds = date_time_seconds(&format!("{case} / {member}"), instant);
            assert!(
                seconds > 0.0,
                "case {case:?} / {member}: a published instant is after the epoch, got \
                 {instant:?}"
            );
        }
    }
}

// ---------------------------------------------------------------------------------------
// Request helpers.
// ---------------------------------------------------------------------------------------

async fn list_published(emu: &Emulator, region: &str) -> Reply {
    // `typeEquals` is bound to the `type` query parameter
    // (`smithy_query(query="operation",operation="ListInferenceProfiles")`).
    emu.call_in_region(
        region,
        "GET",
        &format!("/inference-profiles?type={SYSTEM_DEFINED}"),
        None,
    )
    .await
}

async fn get_published(emu: &Emulator, region: &str, identifier: &str) -> Reply {
    emu.call_in_region(
        region,
        "GET",
        &format!("/inference-profiles/{}", label(identifier)),
        None,
    )
    .await
}

async fn list_models(emu: &Emulator, region: &str) -> Reply {
    emu.call_in_region(region, "GET", "/foundation-models", None)
        .await
}

fn rows(case: &str, reply: &Reply, member: &str) -> Vec<Value> {
    assert_eq!(
        reply.status, 200,
        "case {case:?}: the listing must answer 200, got {} {:?}",
        reply.status, reply.body
    );
    reply
        .get(member)
        .as_array()
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: {member} must be a present array, got {:?}", reply.body))
}

fn text(row: &Value, member: &str) -> String {
    row.get(member)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

fn strings(row: &Value, member: &str) -> Vec<String> {
    row.get(member)
        .and_then(Value::as_array)
        .map(|values| {
            values
                .iter()
                .map(|value| value.as_str().unwrap_or_default().to_string())
                .collect()
        })
        .unwrap_or_default()
}

// ---------------------------------------------------------------------------------------
// The rule, stated independently of the handler.
// ---------------------------------------------------------------------------------------
//
// Which models carry a published profile, and how many regions each profile routes to, are
// derived in `crate::support` out of what `ListFoundationModels` publishes — the ONE
// reading this crate's suites share, so an expectation here never comes from the profile
// listing under test.

/// The geography a region belongs to, as `(the id prefix, the regions of the geography)`, or
/// `None` when this catalogue publishes no profile there.
fn geography_of(region: &str) -> Option<(&'static str, &'static [&'static str])> {
    inference_profile_geography_of(region).map(|geography| (geography.prefix, geography.regions))
}

/// Every model the published catalogues carry in `region`, as
/// `(modelId, inferenceTypesSupported)`: the models `ListFoundationModels` reports, and the
/// ones this service offers no longer whose published profiles outlive them.
async fn published_models(emu: &Emulator, region: &str) -> Vec<(String, Vec<String>)> {
    let listing = list_models(emu, region).await;
    let mut models: Vec<(String, Vec<String>)> = rows(region, &listing, "modelSummaries")
        .iter()
        .map(|row| (text(row, "modelId"), strings(row, "inferenceTypesSupported")))
        .collect();
    models.extend(bedrock::state::PAST_END_OF_LIFE_MODELS.iter().map(|model| {
        (
            model.model_id.to_string(),
            model
                .inference_types_supported
                .iter()
                .map(|inference_type| (*inference_type).to_string())
                .collect(),
        )
    }));
    models
}

// ---------------------------------------------------------------------------------------
// 1. The profile catalogue covers the model catalogue.
// ---------------------------------------------------------------------------------------

#[tokio::test]
async fn one_profile_is_published_per_catalogued_model_cross_region_inference_carries() {
    let emu = emulator();

    for (case, region) in REGIONS {
        let listed: BTreeSet<String> = rows(case, &list_published(&emu, region).await, "inferenceProfileSummaries")
            .iter()
            .map(|row| text(row, "inferenceProfileId"))
            .collect();

        if geography_of(region).is_none() {
            assert_eq!(
                listed,
                BTreeSet::new(),
                "case {case:?}: a region belonging to no geography publishes no cross-region \
                 profile, got {listed:?}"
            );
            continue;
        }

        // The expected set comes from what `ListFoundationModels` publishes, so a model the
        // catalogue gains or loses moves the profile set with it.
        let expected: BTreeSet<String> = published_profile_ids_by_rule(&emu, region)
            .await
            .into_iter()
            .collect();
        assert_eq!(
            listed, expected,
            "case {case:?}: the listing must carry one profile per catalogued model this \
             geography holds at least {MIN_ROUTED_MODELS} regions of, and no other; it is \
             missing {:?} and carries {:?} over and above",
            expected.difference(&listed).collect::<Vec<_>>(),
            listed.difference(&expected).collect::<Vec<_>>()
        );
        let catalogue = published_models(&emu, region).await;
        assert!(
            listed.len() > catalogue.len() / 2,
            "case {case:?}: most catalogued models answer with a turn of text, so the \
             published catalogue is of that order, got {} profiles over {} models",
            listed.len(),
            catalogue.len()
        );
    }
}

#[tokio::test]
async fn no_profile_is_published_over_a_model_cross_region_inference_does_not_carry() {
    let emu = emulator();
    let listed: BTreeSet<String> = rows(
        REGION,
        &list_published(&emu, REGION).await,
        "inferenceProfileSummaries",
    )
    .iter()
    .map(|row| text(row, "inferenceProfileId"))
    .collect();

    for (case, model_id) in UNROUTED_MODELS {
        let profile_id = format!("us.{model_id}");
        assert!(
            !listed.contains(&profile_id),
            "case {case:?}: no cross-region profile is published over {model_id:?}, yet the \
             listing carries {profile_id:?}"
        );
        // And the id resolves to nothing, rather than to a profile nothing published.
        let read = get_published(&emu, REGION, &profile_id).await;
        assert_eq!(
            read.status, 404,
            "case {case:?}: {profile_id:?} names no published profile, so the read must \
             answer 404, got {} {:?}",
            read.status, read.body
        );
    }
}

// ---------------------------------------------------------------------------------------
// 2. A model offered through a cross-region profile alone is routable.
// ---------------------------------------------------------------------------------------

#[tokio::test]
async fn a_model_offered_through_a_profile_alone_has_the_profile_that_invokes_it() {
    let emu = emulator();

    for (case, region) in REGIONS {
        let Some((prefix, _)) = geography_of(region) else {
            continue;
        };
        let catalogue = published_models(&emu, region).await;
        let listed: BTreeSet<String> = rows(case, &list_published(&emu, region).await, "inferenceProfileSummaries")
            .iter()
            .map(|row| text(row, "inferenceProfileId"))
            .collect();

        let mut spanned = 0_usize;
        for (model_id, inference_types) in &catalogue {
            if inference_types != &[INFERENCE_PROFILE_ONLY.to_string()] {
                continue;
            }
            spanned += 1;
            let profile_id = format!("{prefix}.{model_id}");
            let case = format!("{case} / {model_id}");
            assert!(
                listed.contains(&profile_id),
                "case {case:?}: the model is invoked by naming a cross-region profile, so the \
                 listing must carry {profile_id:?}, and it carries {listed:?}"
            );
            let read = get_published(&emu, region, &profile_id).await;
            assert_eq!(
                read.status, 200,
                "case {case:?}: GetInferenceProfile must resolve {profile_id:?}, got {} {:?}",
                read.status, read.body
            );
            assert_eq!(
                read.get("type"),
                Value::String(SYSTEM_DEFINED.to_string()),
                "case {case:?}: the profile that invokes the model is one Amazon Bedrock \
                 defines, got {:?}",
                read.body
            );
            assert!(
                read.get("models").as_array().map_or(0, Vec::len) >= MIN_ROUTED_MODELS,
                "case {case:?}: the profile routes the model's invocations to the regions \
                 that hold it, got {:?}",
                read.body
            );
        }
        assert!(
            spanned > 0,
            "case {case:?}: the catalogue must offer a model through a cross-region profile \
             alone, or this row says nothing about such a model"
        );
    }
}

// ---------------------------------------------------------------------------------------
// 3. Each published profile carries its own identity, and the pinned rows are published.
// ---------------------------------------------------------------------------------------

#[tokio::test]
async fn every_published_profile_reports_its_own_identity() {
    let emu = emulator();

    for (case, region) in REGIONS {
        let listing = list_published(&emu, region).await;
        let Some((prefix, geography_regions)) = geography_of(region) else {
            continue;
        };
        for summary in rows(case, &listing, "inferenceProfileSummaries") {
            let id = text(&summary, "inferenceProfileId");
            let case = format!("{case} / {id}");
            let model_id = profile_model_id(&text(&summary, "inferenceProfileArn"));
            assert_eq!(
                id,
                format!("{prefix}.{model_id}"),
                "case {case:?}: a published id is the geography's prefix and the model id, got \
                 {id:?}"
            );
            assert_eq!(
                text(&summary, "inferenceProfileArn"),
                format!("arn:aws:bedrock:{region}:{ACCOUNT}:inference-profile/{id}"),
                "case {case:?}: the ARN is the inference-profile ARN of the region the \
                 listing addressed, got {summary:?}"
            );
            assert_eq!(
                (
                    text(&summary, "status").as_str(),
                    text(&summary, "type").as_str()
                ),
                (PROFILE_ACTIVE, SYSTEM_DEFINED),
                "case {case:?}: a published profile is ACTIVE and SYSTEM_DEFINED, got \
                 {summary:?}"
            );

            // One model per region it routes to: a region of its own geography, holding that
            // model's own copy.
            let routed: Vec<String> = summary
                .get("models")
                .and_then(Value::as_array)
                .map(|models| {
                    models
                        .iter()
                        .map(|model| text(model, "modelArn"))
                        .collect()
                })
                .unwrap_or_default();
            assert_eq!(
                routed.len(),
                routed_region_count(region, &model_id),
                "case {case:?}: the profile reports one model per region of its geography \
                 that holds the model, got {routed:?}"
            );
            assert!(
                (MIN_ROUTED_MODELS..=MAX_ROUTED_MODELS).contains(&routed.len()),
                "case {case:?}: InferenceProfileModels admits {MIN_ROUTED_MODELS}..\
                 {MAX_ROUTED_MODELS} entries for a profile that routes across regions, got \
                 {routed:?}"
            );
            for model_arn in &routed {
                let routed_region = geography_regions
                    .iter()
                    .find(|geography_region| {
                        *model_arn == foundation_model_arn(geography_region, &model_id)
                    })
                    .copied();
                assert!(
                    routed_region.is_some(),
                    "case {case:?}: every routed model is this model's own copy in a region \
                     of the geography, got {model_arn:?}"
                );
            }

            // Its two instants: no earlier than the capability's first day, no earlier than
            // its own model's launch, and the record cannot have changed before it existed.
            let created = text(&summary, "createdAt");
            let updated = text(&summary, "updatedAt");
            let created_at = date_time_seconds(&case, &created);
            let updated_at = date_time_seconds(&case, &updated);
            assert!(
                created_at >= date_time_seconds(&case, CAPABILITY_FIRST_DAY),
                "case {case:?}: no profile came into being before the capability it belongs \
                 to, got {created:?}"
            );
            assert!(
                updated_at >= created_at,
                "case {case:?}: a profile's record cannot have changed before it existed, got \
                 created {created:?} and updated {updated:?}"
            );
            if let Some(launch) = bedrock::state::published_row(&model_id)
                .map(|model| model.start_of_life_time)
            {
                assert!(
                    created_at >= date_time_seconds(&case, launch),
                    "case {case:?}: no profile came into being before the model it routes \
                     launched ({launch}), got {created:?}"
                );
            }
        }
    }
}

#[tokio::test]
async fn the_pinned_profiles_are_published_and_resolve() {
    let emu = emulator();

    for pinned in PINNED_PROFILES {
        let case = format!("{} ({})", pinned.case, pinned.profile_id);
        let listing = list_published(&emu, pinned.region).await;
        let summary = rows(&case, &listing, "inferenceProfileSummaries")
            .into_iter()
            .find(|row| text(row, "inferenceProfileId") == pinned.profile_id)
            .unwrap_or_else(|| {
                panic!(
                    "case {case:?}: the published catalogue of {} must carry {:?}",
                    pinned.region, pinned.profile_id
                )
            });
        let models = summary
            .get("models")
            .and_then(Value::as_array)
            .map(Vec::len)
            .unwrap_or_default();
        assert_eq!(
            models, pinned.routed,
            "case {case:?}: the profile routes to the {} regions of its geography that hold \
             its model, got {summary:?}",
            pinned.routed
        );

        // Both spellings of the identifier resolve to the one profile, and the read reports
        // what the listing does.
        for (spelling, identifier) in [
            ("the bare id", pinned.profile_id.to_string()),
            ("the profile ARN", text(&summary, "inferenceProfileArn")),
        ] {
            let case = format!("{case} / {spelling}");
            let read = get_published(&emu, pinned.region, &identifier).await;
            assert_eq!(
                read.status, 200,
                "case {case:?}: GetInferenceProfile must resolve a published profile, got {} \
                 {:?}",
                read.status, read.body
            );
            for member in [
                "inferenceProfileName",
                "inferenceProfileId",
                "inferenceProfileArn",
                "description",
                "createdAt",
                "updatedAt",
                "models",
                "status",
                "type",
            ] {
                assert_eq!(
                    read.get(member),
                    summary.get(member).cloned().unwrap_or(Value::Null),
                    "case {case:?} / {member}: the read and the listing must report the same \
                     value, got {:?} and {:?}",
                    read.get(member),
                    summary.get(member)
                );
            }
        }

        // A profile of another geography's region is another account-region's resource.
        let elsewhere = get_published(&emu, "sa-east-1", pinned.profile_id).await;
        assert_eq!(
            elsewhere.status, 404,
            "case {case:?}: a region publishing no profile of this id must answer 404, got {} \
             {:?}",
            elsewhere.status, elsewhere.body
        );
    }
}
