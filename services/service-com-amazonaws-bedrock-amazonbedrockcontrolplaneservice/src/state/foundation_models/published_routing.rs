// SPDX-License-Identifier: CC0-1.0

//! The catalogues of ROUTING resources Amazon Bedrock publishes itself: the `default`
//! prompt routers and the `SYSTEM_DEFINED` cross-region inference profiles.
//!
//! Both are published data rather than anything a request brings into being — this service
//! has no operation that creates one — so, like the model catalogue they are built over,
//! these rows are the same for every account and no handler writes one.

use super::*;

/// `PromptRouterType` — the type of a router Amazon Bedrock itself publishes.
///
/// The other of the two values the enum carries, beside [`PROMPT_ROUTER_TYPE_CUSTOM`].
pub const PROMPT_ROUTER_TYPE_DEFAULT: &str = "default";

/// The `responseQualityDifference` a published router reports.
///
/// `RoutingCriteria$responseQualityDifference` is modelled `@range(min: 0, max: 100)` and
/// is `@required`, so a published router reports one; AWS publishes no tolerance for its
/// own routers, so this is the minimum that range admits — the strictest criteria, under
/// which a prompt is routed to the smaller model only when its answer is no worse.
pub const PUBLISHED_ROUTING_QUALITY_DIFFERENCE: f64 = 0.0;

/// One prompt router Amazon Bedrock publishes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DefaultPromptRouter {
    /// The resource half of the router's `PromptRouterArn`, whose pattern admits
    /// `[a-zA-Z0-9-:.]+` there ([`prompt_router_arn`]). Spelled `<provider>.<family>:<n>`,
    /// the form AWS publishes a default router's ARN under.
    pub id: &'static str,
    /// The BRAND the router is published under: the publisher's own name for the model
    /// line it routes within — a third-party provider's name for that provider's line, and
    /// the line's own name for a line AWS publishes itself, because AWS does not brand its
    /// own models by its provider name. It is the same split the published cross-region
    /// profiles name their models by ([`cross_region_model_brand`]).
    ///
    /// The router's `promptRouterName` is built from it ([`default_prompt_router_name`]),
    /// so the brand a router is published under is stated once.
    pub label: &'static str,
    /// The model LINE the router routes within, as its publisher brands that line: the
    /// family name WITHOUT the per-generation version qualifier, which is what the router's
    /// description names ([`default_prompt_router_description`]).
    ///
    /// Published data of the ROUTER rather than of one of its targets, and not derivable
    /// from them: a target's [`FoundationModel::model_family`] is the version-qualified
    /// family of that one model ("the 3.5 generation of the line"), while a router is
    /// published for the line itself, and the line is spelled as its publisher spells it,
    /// which re-casing a family name cannot produce.
    pub line: &'static str,
    /// The instant the router came into being: `createdAt`, and — because no operation of
    /// this service updates a published router — `updatedAt` too.
    ///
    /// Published data of the router, as RFC 3339. The day AWS published the router is a
    /// fact about the ROUTER and not about the models it routes between: a router is
    /// published when intelligent prompt routing began offering it, which is no earlier
    /// than its targets' launches but need not be the day any one of them launched.
    pub published_at: &'static str,
    /// The `modelId`s the router routes between, in the order the summary reports them —
    /// the smaller model first, because the criteria are what sends a prompt UP to the
    /// larger one. The set AWS publishes for the router; the last of them is the fallback,
    /// the strongest model a prompt is routed up to — the model a caller gets when the
    /// criteria are not met. The two need not share a `modelFamily`: AWS publishes a router
    /// across two generations of a provider's line as readily as within one, which is why
    /// the line the description names is the row's own [`DefaultPromptRouter::line`].
    /// Every id is a row of [`FOUNDATION_MODELS`] that also carries a cross-region profile
    /// ([`CROSS_REGION_MODELS`]), because that profile is what a target is reported as.
    pub models: &'static [&'static str],
    /// The `modelId` of the model the router falls back to when the criteria are not met;
    /// one of [`DefaultPromptRouter::models`].
    pub fallback_model: &'static str,
}

/// The prompt routers this emulator's Amazon Bedrock publishes, in `id` order — the order
/// their ARNs sort in, which is the order a listing pages through.
///
/// The ids, brands, lines, publication days and model sets are the ones AWS publishes in
/// "Intelligent prompt routing": one router per provider LINE, routing a prompt from a
/// smaller model to the stronger model it falls back to — which AWS publishes ACROSS two
/// generations of a line as readily as within one, so a row's two models need not share a
/// `modelFamily`. The model ids are the rows [`FOUNDATION_MODELS`] carries, so the two
/// catalogs agree about which models exist.
pub const DEFAULT_PROMPT_ROUTERS: &[DefaultPromptRouter] = &[
    DefaultPromptRouter {
        id: "amazon.nova:1",
        label: "Nova",
        line: "Nova",
        published_at: "2025-04-21T07:00:00Z",
        models: &["amazon.nova-lite-v1:0", "amazon.nova-pro-v1:0"],
        fallback_model: "amazon.nova-pro-v1:0",
    },
    DefaultPromptRouter {
        id: "anthropic.claude:1",
        label: "Anthropic",
        line: "Claude",
        published_at: "2024-11-20T00:00:00Z",
        models: &[
            "anthropic.claude-3-haiku-20240307-v1:0",
            "anthropic.claude-3-5-sonnet-20240620-v1:0",
        ],
        fallback_model: "anthropic.claude-3-5-sonnet-20240620-v1:0",
    },
    DefaultPromptRouter {
        id: "meta.llama:1",
        label: "Meta",
        line: "LLaMA",
        published_at: "2024-11-20T00:00:00Z",
        models: &[
            "meta.llama3-1-8b-instruct-v1:0",
            "meta.llama3-1-70b-instruct-v1:0",
        ],
        fallback_model: "meta.llama3-1-70b-instruct-v1:0",
    },
];

/// The `promptRouterName` a published router reports: the brand it is published under,
/// then what it is.
///
/// `PromptRouterName` is `@required` (len 1..64, `^([0-9a-zA-Z][ _-]?)+$`), so a published
/// router carries one; it is built from [`DefaultPromptRouter::label`] rather than written
/// out per router, so the brand a router is published under is stated once.
#[must_use]
pub fn default_prompt_router_name(router: &DefaultPromptRouter) -> String {
    format!("{} Prompt Router", router.label)
}

/// The `description` a published router reports: the model LINE it routes within.
///
/// `PromptRouterDescription` is modelled (len 1..200, `^([0-9a-zA-Z:.][ _-]?)+$`) and a
/// published router carries one, so it is stated for every row by ONE rule rather than
/// written out per router: what a default router IS, is the line of models it routes a
/// prompt within, named at LINE level as its publisher brands that line
/// ([`DefaultPromptRouter::line`]) — without a version qualifier, because a router is
/// published for the line and not for one generation of it.
#[must_use]
pub fn default_prompt_router_description(router: &DefaultPromptRouter) -> String {
    format!("Routes requests among models in the {} family", router.line)
}

/// Every prompt router Amazon Bedrock publishes in `region`, as the `PromptRouterSummary`
/// a listing carries, in `promptRouterArn` order.
///
/// Each one reports the models it routes between as `PromptRouterTargetModel`s carrying
/// the ARN of the CROSS-REGION INFERENCE PROFILE of this region's geography for that model
/// ([`system_defined_inference_profiles`]) — the `inference-profile` form
/// `PromptRouterTargetModelArn` admits beside a `FoundationModelArn` — because a default
/// router routes a prompt across the regions of its geography rather than at one region's
/// copy of a model, and the profile is the resource that routing is entitled through.
/// A target therefore names a profile this control plane itself publishes: a router is
/// offered in a region exactly while every model it routes between has a published profile
/// there, which is why a region of no geography publishes none.
///
/// `createdAt` and `updatedAt` are the instant the router was published
/// ([`DefaultPromptRouter::published_at`]), and the same instant for both: no operation of
/// this service updates a published router, so nothing has moved `updatedAt` off the
/// instant the router came into being.
#[must_use]
pub fn default_prompt_routers(region: &str) -> Vec<PromptRouterSummary> {
    let published = system_defined_inference_profiles(region);
    let target = |model_id: &str| {
        let id = cross_region_profile_id(region, model_id)?;
        published
            .iter()
            .find(|profile| profile.inference_profile_id == id)
            .map(|profile| PromptRouterTargetModel {
                model_arn: profile.inference_profile_arn.clone(),
            })
    };
    DEFAULT_PROMPT_ROUTERS
        .iter()
        .filter_map(|router| {
            let models: Vec<PromptRouterTargetModel> = router
                .models
                .iter()
                .map(|model_id| target(model_id))
                .collect::<Option<_>>()?;
            let published_at = published_instant(router.published_at);
            Some(PromptRouterSummary {
                prompt_router_name: default_prompt_router_name(router),
                routing_criteria: RoutingCriteria {
                    response_quality_difference: PUBLISHED_ROUTING_QUALITY_DIFFERENCE,
                },
                description: Some(default_prompt_router_description(router)),
                created_at: published_at,
                updated_at: published_at,
                prompt_router_arn: prompt_router_arn(region, router.id),
                models,
                fallback_model: target(router.fallback_model)?,
                status: PROMPT_ROUTER_AVAILABLE.to_string(),
                r#type: PROMPT_ROUTER_TYPE_DEFAULT.to_string(),
            })
        })
        .collect()
}

/// The prompt router Amazon Bedrock publishes in `region` under `arn`, if it publishes one.
///
/// `GetPromptRouter` addresses a router by its `PromptRouterArn` alone, and a published
/// router carries the ARN of the region it is offered in, so one of another region names
/// another account-region's router.
#[must_use]
pub fn default_prompt_router(arn: &str, region: &str) -> Option<PromptRouterSummary> {
    default_prompt_routers(region)
        .into_iter()
        .find(|published| published.prompt_router_arn == arn)
}

// =============================================================================
// The published cross-region inference profile catalog
// =============================================================================
//
// Amazon Bedrock publishes the SYSTEM_DEFINED inference profiles itself — "the inference
// profile is defined by Amazon Bedrock. You can route inference requests across regions
// with these inference profiles"
// (`smithy_query(query="shape",shape="InferenceProfileSummary")`) — and there is no
// operation that creates one, so these rows are published data the same way
// [`FOUNDATION_MODELS`] is: the same for every account, written by no handler.

/// `InferenceProfileType` — the type of a profile Amazon Bedrock itself defines.
///
/// The other of the two values `InferenceProfileType` carries, beside
/// [`INFERENCE_PROFILE_TYPE_APPLICATION`].
pub const INFERENCE_PROFILE_TYPE_SYSTEM_DEFINED: &str = "SYSTEM_DEFINED";

/// One geography a cross-region inference profile routes invocations within.
///
/// A geography is the unit the published profiles are cut along: a profile exists once per
/// geography per model, is offered in that geography's regions, and routes requests to
/// those same regions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InferenceProfileGeography {
    /// The leading dot-separated segment of the published `inferenceProfileId`
    /// (`us.<modelId>`), which is also what `ops/create_inference_profile.rs` reads back
    /// off such an id to find the model behind it.
    pub prefix: &'static str,
    /// How the published `inferenceProfileName` spells the geography, ahead of the model's
    /// own brand ([`cross_region_model_brand`]).
    pub label: &'static str,
    /// The regions of the geography: where the profile is offered, and the regions it may
    /// route invocations to — which are the ones its own model is offered in
    /// ([`CrossRegionModel::regions`]). At most five, because `InferenceProfileModels` is
    /// `@length(min: 1, max: 5)` and a published profile reports one model per routed
    /// region.
    pub regions: &'static [&'static str],
}

/// The geographies this emulator's Amazon Bedrock publishes cross-region profiles for, in
/// `prefix` order — the order their profile ids sort in.
///
/// The prefixes and the regions are the ones AWS publishes in "Supported Regions and
/// models for inference profiles": a geography's profile routes to the commercial regions
/// of that geography. A SUBSET of what AWS offers, spanning geographies of three different
/// sizes, because the listing rule — not the catalog's size — is what this emulator has to
/// get right.
pub const INFERENCE_PROFILE_GEOGRAPHIES: &[InferenceProfileGeography] = &[
    InferenceProfileGeography {
        prefix: "apac",
        label: "APAC",
        regions: &[
            "ap-northeast-1",
            "ap-northeast-2",
            "ap-south-1",
            "ap-southeast-1",
            "ap-southeast-2",
        ],
    },
    InferenceProfileGeography {
        prefix: "eu",
        label: "EU",
        regions: &["eu-central-1", "eu-north-1", "eu-west-1", "eu-west-3"],
    },
    InferenceProfileGeography {
        prefix: "us",
        label: "US",
        regions: &["us-east-1", "us-east-2", "us-west-2"],
    },
];

/// What Amazon Bedrock publishes for the cross-region inference profile over ONE base
/// model, where that profile's published facts are not the ones the rule gives it.
///
/// The regions travel WITH the model because they are what a published profile reports and
/// describes: a profile fans a request out to the regions of its geography that hold a copy
/// of its own model, which is a per-model published fact and not a property of the
/// geography — two models of one geography are offered in different subsets of it.
///
/// A row here is the EXCEPTION rather than the membership: which models carry a published
/// profile follows from the model catalogue ([`cross_region_routable`]), and a model with no
/// row here carries the profile that rule gives it
/// ([`published_cross_region_profiles`]) — offered in every region this catalogue serves,
/// published the day cross-region routing reached it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CrossRegionModel {
    /// The `modelId` of the base model, a row of the published catalogues
    /// ([`published_row`]): a model this control plane offers, or one it offers no longer
    /// whose profile AWS goes on publishing ([`PAST_END_OF_LIFE_MODELS`]).
    pub model_id: &'static str,
    /// Every region the model is offered in, in region order.
    ///
    /// A profile for this model is published in a geography while the geography holds at
    /// least two of them — a profile that could route to one region only would route
    /// across no region at all — and the ones it holds are the regions that profile reports
    /// a model for and names in its description.
    pub regions: &'static [&'static str],
    /// The instant the cross-region profile over this model came into being: its
    /// `createdAt`.
    ///
    /// Published data of the PROFILE, written per row. A profile is published when
    /// cross-region routing for its model is turned on, which is no earlier than the
    /// capability's own first day ([`CROSS_REGION_PROFILES_PUBLISHED_AT`]) and no earlier
    /// than the model's launch ([`FoundationModel::start_of_life_time`]) — and need be
    /// neither of those days, which is why a profile AWS publishes an instant of its own
    /// for carries a row here instead of the day the rule would give it
    /// ([`cross_region_profile_publication`]).
    pub published_at: &'static str,
    /// The instant the profile's record last changed: its `updatedAt`.
    ///
    /// Published data of the profile as well, and its own value rather than a copy of
    /// [`CrossRegionModel::published_at`]: AWS revises a published profile after publishing
    /// it — widening the regions it routes to, re-pointing it at another copy of its model —
    /// and reports that revision here, so a row AWS has revised carries a LATER instant,
    /// down to the sub-second precision the record was written at. A row with no published
    /// revision carries its publication instant, which is when its record last changed.
    pub last_revised_at: &'static str,
}

/// The cross-region inference profiles AWS publishes facts of its OWN for, in `modelId`
/// order: a narrower set of regions than the catalogue offers the model in, or an instant
/// the rule does not give the profile.
///
/// The regions are the ones "Supported Regions and models for inference profiles" publishes
/// for those models, and the instants the ones each of those profiles reports. Every other
/// profile is published by the rule alone ([`published_cross_region_profiles`]), so this
/// table is the exceptions and NOT the membership: a model absent from it still carries a
/// published profile, and a row for a model no published catalogue carries
/// ([`published_row`]) publishes none, rather than one naming a model nothing describes.
///
/// Each row names a model one of the published catalogues carries: one this control plane
/// offers, or one it offers no longer whose profile AWS goes on publishing
/// ([`PAST_END_OF_LIFE_MODELS`]) — a profile OUTLIVES the offering of its model.
///
/// Only the regions and the two instants are written here; everything else a profile
/// reports about its model — the brand its name carries, the regions it routes to — is read
/// off that model's published row or computed from the geography, so the two catalogs cannot
/// disagree about one model.
pub const CROSS_REGION_MODELS: &[CrossRegionModel] = &[
    CrossRegionModel {
        model_id: "amazon.nova-lite-v1:0",
        regions: NOVA_REGIONS,
        published_at: NOVA_PROFILES_PUBLISHED_AT,
        last_revised_at: NOVA_PROFILES_PUBLISHED_AT,
    },
    CrossRegionModel {
        model_id: "amazon.nova-micro-v1:0",
        regions: NOVA_REGIONS,
        published_at: NOVA_PROFILES_PUBLISHED_AT,
        last_revised_at: NOVA_PROFILES_PUBLISHED_AT,
    },
    CrossRegionModel {
        model_id: "amazon.nova-pro-v1:0",
        regions: NOVA_REGIONS,
        published_at: NOVA_PROFILES_PUBLISHED_AT,
        last_revised_at: NOVA_PROFILES_PUBLISHED_AT,
    },
    CrossRegionModel {
        model_id: "anthropic.claude-3-5-sonnet-20240620-v1:0",
        published_at: CROSS_REGION_PROFILES_PUBLISHED_AT,
        last_revised_at: CROSS_REGION_PROFILES_PUBLISHED_AT,
        regions: &[
            "ap-northeast-1",
            "ap-northeast-2",
            "ap-south-1",
            "ap-southeast-1",
            "ap-southeast-2",
            "eu-central-1",
            "eu-west-1",
            "eu-west-3",
            "us-east-1",
            "us-east-2",
            "us-west-2",
        ],
    },
    CrossRegionModel {
        model_id: "anthropic.claude-3-5-sonnet-20241022-v2:0",
        published_at: "2024-10-22T00:00:00Z",
        last_revised_at: "2024-10-22T00:00:00Z",
        regions: &[
            "ap-northeast-1",
            "ap-northeast-2",
            "ap-south-1",
            "ap-southeast-1",
            "ap-southeast-2",
            "us-east-1",
            "us-east-2",
            "us-west-2",
        ],
    },
    CrossRegionModel {
        model_id: "anthropic.claude-3-haiku-20240307-v1:0",
        published_at: CROSS_REGION_PROFILES_PUBLISHED_AT,
        last_revised_at: CROSS_REGION_PROFILES_PUBLISHED_AT,
        regions: &[
            "ap-northeast-1",
            "ap-northeast-2",
            "ap-south-1",
            "ap-southeast-1",
            "ap-southeast-2",
            "eu-central-1",
            "eu-west-1",
            "eu-west-3",
            "us-east-1",
            "us-west-2",
        ],
    },
    CrossRegionModel {
        model_id: "anthropic.claude-3-sonnet-20240229-v1:0",
        published_at: CROSS_REGION_PROFILES_PUBLISHED_AT,
        last_revised_at: CROSS_REGION_PROFILES_PUBLISHED_AT,
        regions: &[
            "ap-northeast-1",
            "ap-southeast-1",
            "ap-southeast-2",
            "eu-central-1",
            "eu-west-1",
            "eu-west-3",
            "us-east-1",
            "us-west-2",
        ],
    },
    CrossRegionModel {
        model_id: "deepseek.r1-v1:0",
        regions: &["us-east-1", "us-east-2", "us-west-2"],
        published_at: "2025-03-10T00:00:00Z",
        last_revised_at: "2025-03-10T00:00:00Z",
    },
    CrossRegionModel {
        model_id: "meta.llama3-1-70b-instruct-v1:0",
        regions: LLAMA_3_1_REGIONS,
        published_at: LLAMA_3_1_PROFILES_PUBLISHED_AT,
        last_revised_at: LLAMA_3_1_PROFILES_PUBLISHED_AT,
    },
    CrossRegionModel {
        model_id: "meta.llama3-1-8b-instruct-v1:0",
        regions: LLAMA_3_1_REGIONS,
        published_at: LLAMA_3_1_PROFILES_PUBLISHED_AT,
        // The one row of this table AWS has revised since publishing it, at the sub-second
        // precision its record was written at.
        last_revised_at: "2024-11-04T18:02:21.191757959Z",
    },
    CrossRegionModel {
        model_id: "meta.llama3-2-11b-instruct-v1:0",
        regions: LLAMA_3_2_REGIONS,
        published_at: LLAMA_3_2_PROFILES_PUBLISHED_AT,
        last_revised_at: LLAMA_3_2_PROFILES_PUBLISHED_AT,
    },
    CrossRegionModel {
        model_id: "meta.llama3-2-1b-instruct-v1:0",
        regions: LLAMA_3_2_REGIONS,
        published_at: LLAMA_3_2_PROFILES_PUBLISHED_AT,
        last_revised_at: LLAMA_3_2_PROFILES_PUBLISHED_AT,
    },
    CrossRegionModel {
        model_id: "meta.llama3-2-3b-instruct-v1:0",
        regions: LLAMA_3_2_REGIONS,
        published_at: LLAMA_3_2_PROFILES_PUBLISHED_AT,
        last_revised_at: LLAMA_3_2_PROFILES_PUBLISHED_AT,
    },
    CrossRegionModel {
        model_id: "meta.llama3-2-90b-instruct-v1:0",
        regions: LLAMA_3_2_REGIONS,
        published_at: LLAMA_3_2_PROFILES_PUBLISHED_AT,
        last_revised_at: LLAMA_3_2_PROFILES_PUBLISHED_AT,
    },
    CrossRegionModel {
        model_id: "meta.llama3-3-70b-instruct-v1:0",
        regions: &["us-east-1", "us-east-2", "us-west-2"],
        published_at: "2024-12-06T00:00:00Z",
        last_revised_at: "2024-12-06T00:00:00Z",
    },
];

/// The day the cross-region profiles over the Amazon Nova text models came into being: the
/// line was launched with cross-region routing already turned on for it, so its profiles
/// were published with the models themselves.
const NOVA_PROFILES_PUBLISHED_AT: &str = "2024-12-03T00:00:00Z";

/// The day the cross-region profiles over the Meta Llama 3.1 models came into being — the
/// two sizes of that line got theirs together, which is why the day is stated once, as
/// their region list is.
const LLAMA_3_1_PROFILES_PUBLISHED_AT: &str = "2024-11-01T00:00:00Z";

/// The day the cross-region profiles over the Meta Llama 3.2 generation came into being:
/// that generation was launched with cross-region routing turned on for it.
const LLAMA_3_2_PROFILES_PUBLISHED_AT: &str = "2024-09-25T00:00:00Z";

/// The regions the Meta Llama 3.2 models are offered in: the two US regions that hold a
/// copy of them, which is what the profile published over each one routes to.
const LLAMA_3_2_REGIONS: &[&str] = &["us-east-1", "us-west-2"];

/// The regions the Amazon Nova text models are offered in: every region of every geography
/// this catalog carries.
const NOVA_REGIONS: &[&str] = &[
    "ap-northeast-1",
    "ap-northeast-2",
    "ap-south-1",
    "ap-southeast-1",
    "ap-southeast-2",
    "eu-central-1",
    "eu-north-1",
    "eu-west-1",
    "eu-west-3",
    "us-east-1",
    "us-east-2",
    "us-west-2",
];

/// The regions the Meta Llama 3.1 models are offered in — the two sizes of that line are
/// offered in the same ones, which is why the list is stated once.
const LLAMA_3_1_REGIONS: &[&str] = &[
    "ap-northeast-1",
    "ap-southeast-1",
    "ap-southeast-2",
    "eu-central-1",
    "eu-west-1",
    "eu-west-3",
    "us-east-1",
    "us-east-2",
    "us-west-2",
];

/// The day Amazon Bedrock began publishing cross-region inference profiles: no profile came
/// into being before the capability it belongs to was offered, however long its model had
/// been available by then.
///
/// The lower bound of every row's instants ([`CrossRegionModel::published_at`]), and the day
/// the first of them were published, which is why the rows published then name it rather
/// than repeating the date.
pub const CROSS_REGION_PROFILES_PUBLISHED_AT: &str = "2024-08-26T00:00:00Z";

/// How many regions of a geography must hold a model's copy for a cross-region profile to
/// be published there: a profile that could reach one region only would route across none.
pub const MIN_CROSS_REGION_ROUTED_REGIONS: usize = 2;

/// How many regions one profile may route to: `InferenceProfileModels` is
/// `@length(min: 1, max: 5)`
/// (`smithy_query(query="shape",shape="InferenceProfileModels")`) and a published profile
/// reports one model per region it routes to, so a geography routes within at most this
/// many regions.
pub const MAX_CROSS_REGION_ROUTED_REGIONS: usize = 5;

// A profile over a model offered everywhere routes to every region of its geography
// ([`every_cross_region_region`]), so a geography carrying more regions than
// `InferenceProfileModels` admits entries would publish a summary the shape refuses. The
// bound belongs to the geography table, so it is checked where that table is written.
const _: () = {
    let mut index = 0;
    while index < INFERENCE_PROFILE_GEOGRAPHIES.len() {
        assert!(
            INFERENCE_PROFILE_GEOGRAPHIES[index].regions.len() <= MAX_CROSS_REGION_ROUTED_REGIONS,
            "a geography routes within at most InferenceProfileModels' five entries"
        );
        index += 1;
    }
};

/// The regions of `geography` a profile over a model offered in `model_regions` routes
/// invocations to, in the geography's own region order: the regions of the geography that
/// hold a copy of the model.
#[must_use]
pub(super) fn cross_region_routed_regions(
    geography: &InferenceProfileGeography,
    model_regions: &[&str],
) -> Vec<&'static str> {
    geography
        .regions
        .iter()
        .copied()
        .filter(|region| model_regions.contains(region))
        .collect()
}

/// The BRAND a published cross-region profile names its model by, after the geography's
/// own label.
///
/// A model's brand is what its publisher sells it as: the provider's name followed by the
/// model's name for a model published by a third party, and the model's name alone for one
/// AWS publishes itself ([`AWS_MODEL_PROVIDER`]), because AWS does not brand its own models
/// by its provider name. The provider half is the row's own published member
/// ([`FoundationModel::provider_name`]) and the model half is the model's name at FULL
/// length ([`full_model_name`]), so a profile names a model the way its publisher does.
///
/// A brand is reported AS PUBLISHED, version separator included, so a name may carry a `.`
/// that `InferenceProfileName`'s pattern (`^([0-9a-zA-Z][ _-]?)+$`) does not admit. That
/// pattern constrains the name a CALLER may give a profile of its own — the validating walk
/// runs on operation inputs — while this is the name AWS itself publishes for a profile no
/// caller created, and re-spelling a branded name to fit an input constraint would report a
/// name no client could look the model up by.
#[must_use]
pub fn cross_region_model_brand(model: &FoundationModel) -> String {
    let name = full_model_name(model);
    if model.provider_name == AWS_MODEL_PROVIDER {
        name.to_string()
    } else {
        format!("{} {name}", model.provider_name)
    }
}

/// The model's name at FULL length: what a resource published OVER the model names it by.
///
/// `FoundationModelSummary$modelName` is a `BrandedName` (@length 1..20), so a model whose
/// published name is longer than that is carried in the catalogue under the shortened form
/// that shape admits ([`FoundationModel::model_name`]) — while the resources published over
/// the model are under no such bound (`InferenceProfileName` is @length 1..64) and name it
/// whole. Dropping the tail of the name there would report a profile under a name its
/// model is published under nowhere, which is what a client looks the profile up by.
///
/// Only a model whose full name does not fit `BrandedName` is written in
/// [`FULL_MODEL_NAMES`]; for every other model the catalogue's name IS the full one, so the
/// two cannot disagree.
#[must_use]
fn full_model_name(model: &FoundationModel) -> &'static str {
    FULL_MODEL_NAMES
        .iter()
        .find(|(model_id, _)| *model_id == model.model_id)
        .map_or(model.model_name, |(_, full)| *full)
}

/// The full published name of each model whose name the catalogue carries shortened,
/// because the whole of it is longer than `BrandedName` admits.
///
/// The names are the ones the recorded listings publish for those models: an
/// instruction-tuned variant of a Meta Llama model is published as "… Instruct", the
/// qualifier its `modelId` carries as `-instruct`, and the three rows here are the Llama
/// models whose name does not fit in twenty characters with it. A model whose full name
/// does fit is in no row: its catalogue name is already the whole of it.
const FULL_MODEL_NAMES: &[(&str, &str)] = &[
    ("meta.llama3-1-70b-instruct-v1:0", "Llama 3.1 70B Instruct"),
    ("meta.llama3-1-8b-instruct-v1:0", "Llama 3.1 8B Instruct"),
    ("meta.llama3-3-70b-instruct-v1:0", "Llama 3.3 70B Instruct"),
];

/// The ARN of a system-defined inference profile in `region`:
/// `arn:aws:bedrock:<region>:<account>:inference-profile/<id>`.
///
/// `inference-profile` is the resource type `InferenceProfileArn`'s pattern admits beside
/// `application-inference-profile` (see [`application_inference_profile_arn`]), and it is
/// the one the profiles Amazon Bedrock publishes carry.
#[must_use]
pub fn system_defined_inference_profile_arn(region: &str, id: &str) -> String {
    ::engine::emulator_arn(ARN_NAMESPACE, region, &format!("inference-profile/{id}"))
}

/// The `inferenceProfileId` of the cross-region profile that routes `model_id` within the
/// geography `region` belongs to (`<prefix>.<modelId>`), or `None` when the catalog
/// publishes no profile in that region.
///
/// Stated once because it is the id BOTH catalogs name a cross-region profile by: a
/// listing builds the published profile under it, and a default router names its target
/// profile by it ([`default_prompt_routers`]).
#[must_use]
pub fn cross_region_profile_id(region: &str, model_id: &str) -> Option<String> {
    inference_profile_geography(region).map(|geography| format!("{}.{model_id}", geography.prefix))
}

/// The geography `region` belongs to, or `None` when this catalog publishes no
/// cross-region profile there.
#[must_use]
pub fn inference_profile_geography(region: &str) -> Option<&'static InferenceProfileGeography> {
    INFERENCE_PROFILE_GEOGRAPHIES
        .iter()
        .find(|geography| geography.regions.contains(&region))
}

/// The `description` a published profile reports: the model it routes to, and the CONCRETE
/// regions it routes that model's requests to, as one sentence.
///
/// `InferenceProfileDescription` is modelled (len 1..200, `@sensitive`) and a published
/// profile carries one, so it is stated for every row by ONE rule rather than written out
/// per profile: what a cross-region profile IS, is the model it fans out and the regions it
/// fans it out to — the same regions its `models` member reports, named rather than
/// summarised, so a reader of the sentence and a reader of the member learn the same set.
///
/// The shape also declares `^([0-9a-zA-Z:.][ _-]?)+$`, which admits no comma, so a sentence
/// naming three or more regions does not satisfy it. That pattern constrains the
/// description a CALLER may give a profile of its own — the validating walk runs on
/// operation inputs — while this is the description Amazon Bedrock itself publishes for a
/// profile no caller created, and it names the regions comma-separated; re-spelling it to
/// fit an input constraint would report a region list no client could read. The same split
/// holds of a published profile's NAME ([`cross_region_model_brand`]).
#[must_use]
pub fn system_defined_inference_profile_description(
    model: &FoundationModel,
    routed_regions: &[&str],
) -> String {
    format!(
        "Routes requests to {} in {}.",
        cross_region_model_brand(model),
        region_list(routed_regions)
    )
}

/// A list of regions as a sentence names them: comma-separated, with the last joined by
/// `and`, which is how a description that names more than one region reads.
#[must_use]
pub(super) fn region_list(regions: &[&str]) -> String {
    match regions {
        [] => String::new(),
        [only] => (*only).to_string(),
        [leading @ .., last] => format!("{} and {last}", leading.join(", ")),
    }
}

/// Every system-defined inference profile Amazon Bedrock publishes in `region`, as the
/// `InferenceProfileSummary` a listing carries, in `inferenceProfileName` order — the
/// order a listing reports them in, because a published profile is created by no call and
/// so has nothing else to be ordered by; two profiles published under one name are ordered
/// by their ids, so the order is total and a page boundary falls at one row.
///
/// One profile per model a cross-region profile is published over
/// ([`published_cross_region_profiles`]) per geography the model is offered in two regions
/// of. A profile is published in the regions of its own geography, so a region belonging to
/// no geography this catalog carries has none, and so does a geography holding fewer than
/// two of the regions the profile's own model is offered in
/// ([`cross_region_routed_regions`]): routing across one region is not cross-region
/// routing. Each one reports one model per region it routes to — the base model's copy
/// there, and only where that copy exists — names those same regions in its description,
/// and reports its own two instants: when that profile came into being, and when its record
/// last changed. None of them is bound to a toolbox: Amazon Bedrock binds no toolbox to a
/// profile it publishes itself, so each one STATES that it is bound to none.
#[must_use]
pub fn system_defined_inference_profiles(region: &str) -> Vec<InferenceProfileSummary> {
    let Some(geography) = inference_profile_geography(region) else {
        return Vec::new();
    };
    let mut profiles: Vec<InferenceProfileSummary> = published_cross_region_profiles()
        .iter()
        .filter_map(|published| {
            let model = published.model;
            let routed = cross_region_routed_regions(geography, &published.regions);
            if routed.len() < MIN_CROSS_REGION_ROUTED_REGIONS {
                return None;
            }
            let id = format!("{}.{}", geography.prefix, model.model_id);
            Some(InferenceProfileSummary {
                inference_profile_name: format!(
                    "{} {}",
                    geography.label,
                    cross_region_model_brand(model)
                ),
                description: Some(system_defined_inference_profile_description(model, &routed)),
                created_at: published_instant(published.published_at),
                updated_at: published_instant(published.last_revised_at),
                inference_profile_arn: system_defined_inference_profile_arn(region, &id),
                models: routed
                    .iter()
                    .map(|routed| InferenceProfileModel {
                        model_arn: Some(foundation_model_arn(routed, model.model_id)),
                    })
                    .collect(),
                inference_profile_id: id,
                status: INFERENCE_PROFILE_ACTIVE.to_string(),
                r#type: INFERENCE_PROFILE_TYPE_SYSTEM_DEFINED.to_string(),
                toolbox_arn: None,
            })
        })
        .collect();
    profiles.sort_by(|left, right| {
        left.inference_profile_name
            .cmp(&right.inference_profile_name)
            .then_with(|| left.inference_profile_id.cmp(&right.inference_profile_id))
    });
    profiles
}

/// One cross-region inference profile Amazon Bedrock publishes, before a geography cuts it:
/// the model it routes, the regions that model is offered in, and the two instants of its
/// record.
///
/// Built out of the published catalogues rather than written out, because WHICH models carry
/// a profile follows from what each model is published as ([`cross_region_routable`]): AWS
/// publishes one over every model cross-region inference carries, so a catalogue of models
/// and a catalogue of profiles over them cannot disagree about which models are routable.
/// What AWS publishes of its own for one profile is stated in [`CROSS_REGION_MODELS`] and
/// read from there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublishedCrossRegionProfile {
    /// The published row of the base model the profile routes.
    pub model: &'static FoundationModel,
    /// Every region that model is offered in, in region order.
    pub regions: Vec<&'static str>,
    /// `createdAt` — the instant the profile came into being.
    pub published_at: &'static str,
    /// `updatedAt` — the instant the profile's record last changed.
    pub last_revised_at: &'static str,
}

/// Whether Amazon Bedrock publishes a cross-region inference profile over `model`.
///
/// Cross-region inference carries the invocations of the models that ANSWER WITH A TURN OF
/// TEXT, which is what a row publishes in `outputModalities`: a model that answers with an
/// image, an embedding vector or a spoken turn is invoked in a region that holds it rather
/// than routed across a geography, so no profile is published over one. It is the published
/// member that decides, so a model the catalogue adds is routable exactly while what it
/// answers with says so, and a model offered through such a profile ALONE
/// ([`INFERENCE_PROFILE_ONLY`]) necessarily carries one — nothing could invoke it otherwise.
///
/// A `:`-qualified spelling of a model another row publishes names that same model under a
/// second id ([`FoundationModelCatalog::qualified_model`]), and one model carries one
/// profile per geography, so the profile is published under the model's own id alone.
#[must_use]
pub fn cross_region_routable(model: &FoundationModel) -> bool {
    model.output_modalities == OUT_TEXT && !qualifies_another_published_row(model.model_id)
}

/// Whether `model_id` is the `:`-qualified spelling of a model a published row already
/// names, read at a `:` boundary the way a qualified base model id is resolved
/// ([`FoundationModelCatalog::qualified_model`]), so one model id is never read as the
/// prefix of another.
fn qualifies_another_published_row(model_id: &str) -> bool {
    let mut candidate = model_id;
    while let Some((base, _)) = candidate.rsplit_once(':') {
        if published_row(base).is_some() {
            return true;
        }
        candidate = base;
    }
    false
}

/// Every cross-region inference profile Amazon Bedrock publishes, in `modelId` order.
///
/// One per model of the published catalogues that cross-region inference carries
/// ([`cross_region_routable`]) — the models this control plane offers
/// ([`FOUNDATION_MODELS`]) and the ones it offers no longer whose profiles AWS goes on
/// publishing ([`PAST_END_OF_LIFE_MODELS`]) — each carrying what AWS publishes of its own
/// for that profile ([`CROSS_REGION_MODELS`]) and, for a profile with no such row, what the
/// rule gives it: the model is offered in every region this catalogue serves
/// ([`every_cross_region_region`]) and its profile came into being the day cross-region
/// routing reached the model ([`cross_region_profile_publication`]).
///
/// Derived ONCE: the catalogues it is built from are published data no handler writes, so
/// every listing and every read of a published profile shares this one derivation rather
/// than walking both catalogues again per request.
#[must_use]
pub fn published_cross_region_profiles() -> &'static [PublishedCrossRegionProfile] {
    static PUBLISHED: ::std::sync::LazyLock<Vec<PublishedCrossRegionProfile>> =
        ::std::sync::LazyLock::new(derive_published_cross_region_profiles);
    &PUBLISHED
}

/// The derivation [`published_cross_region_profiles`] holds the one result of.
fn derive_published_cross_region_profiles() -> Vec<PublishedCrossRegionProfile> {
    let mut profiles: Vec<PublishedCrossRegionProfile> = FOUNDATION_MODELS
        .iter()
        .chain(PAST_END_OF_LIFE_MODELS.iter())
        .filter(|model| cross_region_routable(model))
        .map(|model| {
            let stated = CROSS_REGION_MODELS
                .iter()
                .find(|row| row.model_id == model.model_id);
            PublishedCrossRegionProfile {
                model,
                regions: stated
                    .map_or_else(every_cross_region_region, |row| row.regions.to_vec()),
                published_at: stated.map_or_else(
                    || cross_region_profile_publication(model),
                    |row| row.published_at,
                ),
                last_revised_at: stated.map_or_else(
                    || cross_region_profile_publication(model),
                    |row| row.last_revised_at,
                ),
            }
        })
        .collect();
    profiles.sort_by_key(|profile| profile.model.model_id);
    profiles
}

/// The regions a model AWS publishes no narrower set for is offered in: every region this
/// catalogue publishes cross-region profiles in, in geography order.
///
/// The model catalogue publishes the SAME rows in every region this control plane serves
/// ([`FOUNDATION_MODELS`]), so a model is offered in all of them unless AWS publishes a
/// narrower set for it ([`CrossRegionModel::regions`]), and the profile over it routes to
/// every region of its geography.
#[must_use]
pub fn every_cross_region_region() -> Vec<&'static str> {
    INFERENCE_PROFILE_GEOGRAPHIES
        .iter()
        .flat_map(|geography| geography.regions.iter().copied())
        .collect()
}

/// The instant the cross-region profile over `model` came into being, for a profile AWS
/// publishes no instant of its own for ([`CrossRegionModel::published_at`]): the LATER of
/// the day cross-region profiles began being published
/// ([`CROSS_REGION_PROFILES_PUBLISHED_AT`]) and the model's own launch
/// ([`FoundationModel::start_of_life_time`]).
///
/// A profile is published no earlier than the capability it belongs to and no earlier than
/// the model it routes, so for a model launched into a capability that already existed that
/// is the model's launch, and for one that predates the capability it is the capability's
/// first day. A profile AWS published later than both says so in its own row.
#[must_use]
pub fn cross_region_profile_publication(model: &FoundationModel) -> &'static str {
    if instant_seconds(model.start_of_life_time) > instant_seconds(CROSS_REGION_PROFILES_PUBLISHED_AT)
    {
        model.start_of_life_time
    } else {
        CROSS_REGION_PROFILES_PUBLISHED_AT
    }
}

/// A published RFC 3339 instant as epoch seconds, so two of them are compared as the
/// instants they denote rather than as text.
///
/// Every value handed to it is a `&'static str` of the published catalogues, so a text that
/// does not parse is a misspelled row rather than anything a request can cause: it trips the
/// debug assertion this crate's own suites run under instead of being reported as an
/// instant the catalogue does not carry.
fn instant_seconds(published: &str) -> f64 {
    let instant = published_instant(published);
    debug_assert!(
        instant.is_some(),
        "a published catalogue instant must be RFC 3339, got {published:?}"
    );
    instant.map_or(0.0, |instant| instant.as_secs_f64())
}
