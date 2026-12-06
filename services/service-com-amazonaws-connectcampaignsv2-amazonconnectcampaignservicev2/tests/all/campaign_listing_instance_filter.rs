// SPDX-License-Identifier: CC0-1.0

//! The Connect instance a `ListCampaigns` request FILTERS by, end to end over the
//! wire.
//!
//! Every case drives real HTTP through the router the production entrypoint serves, so
//! each assertion exercises the restJson1 wire protocol, the modelled constraints and
//! the handler together. The rule under test: a filtered listing resolves the instance
//! its `filters.instanceIdFilter` names BEFORE listing anything, so an instance that
//! is not onboarded to Campaigns in the region the request was signed for is refused
//! with HTTP 400 `ValidationException` and the fixed sentence — a caller probing for
//! an instance's campaigns is never told that an instance which is no campaign target
//! merely owns none.
//!
//! The rows differ along what the rule generalises over: WHY the filtered instance is
//! not onboarded (unknown to Amazon Connect, registered but never onboarded, its
//! onboarding job still in progress, onboarded only through another region's endpoint,
//! its configuration deleted since) and the form of the `InstanceId` the filter
//! carries (the length bounds, the punctuation its pattern admits, the uuid form a
//! Connect instance id takes). The positive controls alongside them: an onboarded
//! instance with campaigns lists its own, an onboarded instance with none lists
//! nothing, and an UNFILTERED listing is never refused.
//!
//! Which instances those are is the WHOLE of usability by Campaigns: an instance the
//! account's Amazon Connect registry holds now, AND one a finished onboarding job has
//! enabled for Campaigns in the region the request was signed for. The last suite below
//! pins that the filtered listing and the campaign CREATE resolve that one question
//! alike for every way the two halves can stand — each answering an instance that is no
//! campaign target with the error its OWN model declares and the sentence its own wire
//! states.

use serde_json::{json, Value};
use service_com_amazonaws_connectcampaignsv2_amazonconnectcampaignservicev2::state::{
    INSTANCE_NOT_FOUND_MESSAGE, INSTANCE_NOT_ONBOARDED_MESSAGE,
};

use super::common::{
    call, create_campaign, error_code, error_message, onboard_instance, router, Harness,
};

/// The region every case signs for unless it is about more than one.
const REGION: &str = "us-west-2";

/// A second region, for the row whose instance is onboarded only through another
/// region's endpoint: an onboarding record is that region's resource, so this one
/// holds none.
const OTHER_REGION: &str = "eu-west-1";

/// `ListCampaigns` filtered by `instance`, as the model binds the operation
/// (`POST /v2/campaigns-summary`), with `Eq` — the one `InstanceIdFilterOperator` the
/// model declares.
async fn list_filtered(router: &Harness, region: &str, instance: &str) -> (u16, Value) {
    call(
        router,
        region,
        "POST",
        "/v2/campaigns-summary",
        &json!({"filters": {"instanceIdFilter": {"value": instance, "operator": "Eq"}}}),
    )
    .await
}

/// Instance ids spanning `InstanceId` (len 1..256, pattern `^[-_.a-zA-Z0-9]+$`, from
/// `smithy_query(query="shape", shape="InstanceId")`): the shortest id, the uuid form a
/// Connect instance id takes, every punctuation character the pattern admits, and the
/// longest id the length bound allows.
fn instance_ids() -> Vec<(&'static str, String)> {
    vec![
        ("one character (length minimum)", "a".to_string()),
        (
            "uuid form",
            "7c9e6679-7425-40de-944b-e07fc1f90ae7".to_string(),
        ),
        ("every admitted punctuation", "A-z_0.9".to_string()),
        ("256 characters (length maximum)", "f".repeat(256)),
    ]
}

/// Why the instance a row filters by is not onboarded here, and how the harness gets
/// it there.
#[derive(Clone, Copy, Debug)]
enum Setup {
    /// Amazon Connect holds no instance under the id, so nothing was ever onboardable.
    Unknown,
    /// The account's Connect registry holds the instance, but Campaigns was never
    /// asked to onboard it.
    Registered,
    /// Onboarding was started and the clock has NOT yet finished the job.
    Onboarding,
    /// The instance is onboarded through the OTHER region's endpoint only.
    OnboardedElsewhere,
    /// The instance was onboarded here and its configuration deleted since.
    ConfigDeleted,
}

/// Put `instance` into the state `setup` describes, in a freshly built router that
/// already holds one onboarded instance with a campaign of its own — so a refusal is
/// the filtered instance and not an empty store.
async fn set_up(setup: Setup, instance: &str) -> (Harness, String) {
    let router = router();
    let bystander = "listing-filter-bystander";
    let kept = create_campaign(&router, REGION, bystander, "bystander-campaign", None).await;
    match setup {
        Setup::Unknown => {}
        Setup::Registered => router.register_connect_instance(REGION, instance),
        Setup::Onboarding => {
            router.register_connect_instance(REGION, instance);
            // Started and deliberately NOT waited for: the job is due a span out, so
            // the listing below runs while it is still in progress.
            let (status, body) = call(
                &router,
                REGION,
                "PUT",
                &format!("/v2/connect-instance/{instance}/onboarding"),
                &json!({"encryptionConfig": {"enabled": false}}),
            )
            .await;
            assert_eq!(
                status, 200,
                "setup {setup:?}: expected the job to start, got {status} {body}"
            );
        }
        Setup::OnboardedElsewhere => onboard_instance(&router, OTHER_REGION, instance).await,
        Setup::ConfigDeleted => {
            onboard_instance(&router, REGION, instance).await;
            let (status, body) = call(
                &router,
                REGION,
                "DELETE",
                &format!("/v2/connect-instance/{instance}/config"),
                &Value::Null,
            )
            .await;
            assert_eq!(
                status, 200,
                "setup {setup:?}: expected the configuration to be deleted, got {status} {body}"
            );
        }
    }
    (router, kept)
}

#[tokio::test]
async fn a_filter_naming_an_instance_that_is_not_onboarded_is_refused() {
    for setup in [
        Setup::Unknown,
        Setup::Registered,
        Setup::Onboarding,
        Setup::OnboardedElsewhere,
        Setup::ConfigDeleted,
    ] {
        for (id_case, instance) in instance_ids() {
            let case = format!("{id_case} / {setup:?}");
            let (router, kept) = set_up(setup, &instance).await;

            let (status, body) = list_filtered(&router, REGION, &instance).await;
            assert_eq!(
                status, 400,
                "case {case:?}: expected HTTP 400 for an instance this region has not \
                 onboarded, got {status} {body}"
            );
            assert!(
                error_code(&body).ends_with("ValidationException"),
                "case {case:?}: expected ValidationException, got {}",
                error_code(&body)
            );
            assert_eq!(
                error_message(&body),
                INSTANCE_NOT_ONBOARDED_MESSAGE,
                "case {case:?}: expected the fixed sentence, got {:?}",
                error_message(&body)
            );
            assert!(
                body.get("campaignSummaryList").is_none(),
                "case {case:?}: a refusal lists nothing, got {body}"
            );

            // The refusal is about the FILTER: the same store answers an unfiltered
            // listing, and a listing filtered by the onboarded bystander, with the
            // campaign it holds.
            for (what, filtered) in [("unfiltered", false), ("the onboarded instance", true)] {
                let (status, body) = if filtered {
                    list_filtered(&router, REGION, "listing-filter-bystander").await
                } else {
                    call(&router, REGION, "POST", "/v2/campaigns-summary", &json!({})).await
                };
                assert_eq!(
                    status, 200,
                    "case {case:?}: expected the {what} listing to be served, got {status} {body}"
                );
                let ids: Vec<&str> = body["campaignSummaryList"]
                    .as_array()
                    .map(|entries| {
                        entries
                            .iter()
                            .filter_map(|entry| entry["id"].as_str())
                            .collect()
                    })
                    .unwrap_or_default();
                assert_eq!(
                    ids,
                    vec![kept.as_str()],
                    "case {case:?}: expected the {what} listing to carry the stored campaign, \
                     got {ids:?}"
                );
            }
        }
    }
}

#[tokio::test]
async fn a_filter_naming_an_onboarded_instance_lists_exactly_its_campaigns() {
    let router = router();

    // (the instance, how many campaigns it owns) — including an onboarded instance
    // that owns NONE, which is the empty page the refusal above must not be confused
    // with.
    let population: &[(&str, usize)] = &[
        ("listing-filter-a", 2),
        ("listing-filter.b", 1),
        ("listing-filter_c", 0),
    ];
    let mut owned: Vec<(&str, Vec<String>)> = Vec::new();
    for (instance, count) in population {
        onboard_instance(&router, REGION, instance).await;
        let mut ids = Vec::new();
        for index in 0..*count {
            ids.push(
                create_campaign(
                    &router,
                    REGION,
                    instance,
                    &format!("{instance}-{index}"),
                    None,
                )
                .await,
            );
        }
        owned.push((instance, ids));
    }

    for (instance, ids) in &owned {
        let (status, body) = list_filtered(&router, REGION, instance).await;
        assert_eq!(
            status, 200,
            "case {instance:?}: expected HTTP 200 for an onboarded instance, got {status} {body}"
        );
        let listed: Vec<&str> = body["campaignSummaryList"]
            .as_array()
            .map(|entries| {
                entries
                    .iter()
                    .filter_map(|entry| entry["id"].as_str())
                    .collect()
            })
            .unwrap_or_default();
        let expected: Vec<&str> = ids.iter().map(String::as_str).collect();
        assert_eq!(
            listed, expected,
            "case {instance:?}: expected exactly that instance's campaigns {expected:?}, \
             got {listed:?}"
        );
    }
}

/// The instance that is NOT the subject of a usability case: onboarded in that case's
/// region with a campaign of its own, so a refusal of the subject is about the subject
/// and never about an empty store.
const BYSTANDER: &str = "listing-filter-usability-bystander";

/// The region a usability case's instance is onboarded through when the case is about an
/// instance onboarded somewhere other than where its requests are signed for: an
/// onboarding record is the resource of the region the job ran in.
fn the_other_region(region: &str) -> &'static str {
    if region == REGION {
        OTHER_REGION
    } else {
        REGION
    }
}

/// How a case's instance stands with respect to the two halves of usability by Campaigns
/// — one the account's Amazon Connect registry holds, and one a finished onboarding job
/// has enabled for Campaigns in the region the request was signed for — by the time the
/// case's requests are driven.
#[derive(Clone, Copy, Debug)]
enum Usability {
    /// Both halves hold: held by the registry and onboarded in the request's region.
    Usable,
    /// The account never held an instance under the id, so there was never anything to
    /// onboard.
    NeverHeld,
    /// Held by the registry, but Campaigns was never asked to onboard it.
    HeldNotOnboarded,
    /// Onboarded in the request's region, and then dropped from the account's registry —
    /// the effect Amazon Connect's `DeleteInstance` has on the one registry every
    /// Campaigns instance gate is resolved against. This service's own onboarding record
    /// stays behind, so the onboarding half still holds and the registry half alone
    /// refuses.
    OnboardedThenDropped,
    /// Held by the registry, and onboarded only through the OTHER region's endpoint.
    OnboardedElsewhere,
    /// Onboarded, dropped from the registry and put back: the gate reads what the
    /// registry holds NOW, not an instance's history.
    DroppedThenHeldAgain,
}

impl Usability {
    /// Whether both halves hold once the case's setup has run — which is what makes the
    /// instance a campaign target, and so what the listing and the create must agree on.
    fn is_campaign_target(self) -> bool {
        matches!(self, Self::Usable | Self::DroppedThenHeldAgain)
    }
}

/// One usability case: the state the subject instance is in, the id it carries, and the
/// region its requests are signed for.
#[derive(Clone, Debug)]
struct UsabilityCase {
    usability: Usability,
    /// Which spanning `InstanceId` form this id is, for the case name.
    id_form: &'static str,
    instance: String,
    region: &'static str,
}

impl UsabilityCase {
    fn name(&self) -> String {
        format!(
            "{:?} / {} / signed for {}",
            self.usability, self.id_form, self.region
        )
    }
}

/// Every way the two halves of usability can stand, over instance ids spanning
/// `InstanceId` (len 1..256, pattern `^[-_.a-zA-Z0-9]+$`, from
/// `smithy_query(query="shape", shape="InstanceId")`) and both regions.
fn usability_cases() -> Vec<UsabilityCase> {
    vec![
        UsabilityCase {
            usability: Usability::Usable,
            id_form: "uuid form",
            instance: "1c3f0b2e-5d47-4a81-9f6b-2ea7c5d0b913".to_string(),
            region: REGION,
        },
        UsabilityCase {
            usability: Usability::NeverHeld,
            id_form: "one character (length minimum)",
            instance: "u".to_string(),
            region: REGION,
        },
        UsabilityCase {
            usability: Usability::HeldNotOnboarded,
            id_form: "every admitted punctuation",
            instance: "A-z_0.9".to_string(),
            region: OTHER_REGION,
        },
        UsabilityCase {
            usability: Usability::OnboardedThenDropped,
            id_form: "uuid form",
            instance: "9b7e4d21-0c58-4f36-8a2d-6b1e9c4f70aa".to_string(),
            region: REGION,
        },
        UsabilityCase {
            usability: Usability::OnboardedThenDropped,
            id_form: "256 characters (length maximum)",
            instance: "t".repeat(256),
            region: OTHER_REGION,
        },
        UsabilityCase {
            usability: Usability::OnboardedElsewhere,
            id_form: "every admitted punctuation",
            instance: "e.l_s-E9".to_string(),
            region: REGION,
        },
        UsabilityCase {
            usability: Usability::DroppedThenHeldAgain,
            id_form: "one character (length minimum)",
            instance: "d".to_string(),
            region: OTHER_REGION,
        },
    ]
}

/// The campaign ids a `ListCampaigns` response carries, in the order it listed them.
fn listed_campaign_ids(body: &Value) -> Vec<String> {
    body["campaignSummaryList"]
        .as_array()
        .map(|entries| {
            entries
                .iter()
                .filter_map(|entry| entry["id"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// Every campaign id the UNFILTERED listing of `region` reports — what the store itself
/// holds, so a case can say that a refusal of the filtered listing neither removed
/// anything nor added anything.
async fn unfiltered_campaign_ids(router: &Harness, region: &str, case: &str) -> Vec<String> {
    let (status, body) = call(router, region, "POST", "/v2/campaigns-summary", &json!({})).await;
    assert_eq!(
        status, 200,
        "case {case:?}: the unfiltered listing expected HTTP 200, got {status} {body}"
    );
    listed_campaign_ids(&body)
}

/// A minimal telephony `CreateCampaign` request for `instance` under `name`, driven
/// WITHOUT asserting its outcome — both `outboundMode` and `defaultOutboundConfig` are
/// required by the model.
async fn create_attempt(
    router: &Harness,
    region: &str,
    instance: &str,
    name: &str,
) -> (u16, Value) {
    call(
        router,
        region,
        "PUT",
        "/v2/campaigns",
        &json!({
            "name": name,
            "connectInstanceId": instance,
            "channelSubtypeConfig": {"telephony": {
                "outboundMode": {"agentless": {}},
                "defaultOutboundConfig": {"connectContactFlowId": "flow-0001"},
            }},
        }),
    )
    .await
}

/// Put the case's instance into the state its [`Usability`] describes, in a freshly built
/// router that already holds the bystander's campaign, and answer the router, the
/// bystander's campaign id and the campaign ids the subject instance owns in the case's
/// region.
async fn prepare_usability(case: &UsabilityCase) -> (Harness, String, Vec<String>) {
    let router = router();
    let kept = create_campaign(&router, case.region, BYSTANDER, "bystander-campaign", None).await;
    let mut own = Vec::new();
    match case.usability {
        Usability::Usable => {
            own.push(
                create_campaign(&router, case.region, &case.instance, "target-campaign", None)
                    .await,
            );
        }
        Usability::NeverHeld => {}
        Usability::HeldNotOnboarded => router.register_connect_instance(case.region, &case.instance),
        Usability::OnboardedThenDropped | Usability::DroppedThenHeldAgain => {
            own.push(
                create_campaign(&router, case.region, &case.instance, "target-campaign", None)
                    .await,
            );
            assert!(
                router.deregister_connect_instance(&case.instance),
                "case {:?}: the onboarded instance has a registry record to drop",
                case.name()
            );
            if matches!(case.usability, Usability::DroppedThenHeldAgain) {
                router.register_connect_instance(case.region, &case.instance);
            }
        }
        Usability::OnboardedElsewhere => {
            onboard_instance(&router, the_other_region(case.region), &case.instance).await;
        }
    }
    (router, kept, own)
}

/// Assert `(status, body)` is the filtered listing's refusal of an instance that is no
/// campaign target: the modelled `ValidationException` (HTTP 400), the sentence this
/// operation's own wire states, and nothing listed — the instance is resolved BEFORE
/// anything is listed, so a caller probing for its campaigns is never handed a page that
/// reads as "this instance has none".
fn assert_listing_refused(case: &str, status: u16, body: &Value) {
    assert_eq!(
        status, 400,
        "case {case:?}: expected HTTP 400 filtering by an instance that is no campaign \
         target, got {status} {body}"
    );
    assert!(
        error_code(body).ends_with("ValidationException"),
        "case {case:?}: expected ValidationException, got {:?}",
        error_code(body)
    );
    assert_eq!(
        error_message(body),
        INSTANCE_NOT_ONBOARDED_MESSAGE,
        "case {case:?}: expected the sentence the listing states for an instance it cannot \
         list the campaigns of, got {:?}",
        error_message(body)
    );
    assert!(
        body.get("campaignSummaryList").is_none(),
        "case {case:?}: a refusal lists nothing, got {body}"
    );
}

/// Assert `(status, body)` is the create's refusal of the same instance: the modelled
/// `ResourceNotFoundException` (HTTP 404) and the sentence ITS wire states for an
/// instance that is not usable by Campaigns.
fn assert_create_refused(case: &str, status: u16, body: &Value) {
    assert_eq!(
        status, 404,
        "case {case:?}: expected HTTP 404 creating a campaign against an instance that is \
         no campaign target, got {status} {body}"
    );
    assert!(
        error_code(body).ends_with("ResourceNotFoundException"),
        "case {case:?}: expected ResourceNotFoundException, got {:?}",
        error_code(body)
    );
    assert_eq!(
        error_message(body),
        INSTANCE_NOT_FOUND_MESSAGE,
        "case {case:?}: expected the sentence the create states for an instance not usable \
         by Campaigns, got {:?}",
        error_message(body)
    );
}

/// The filtered listing and the campaign create resolve the SAME question — is this id a
/// campaign target? — so for every way the two halves of usability can stand they are
/// either both served or both refused, each in the words its own wire states. A listing
/// refusal reports nothing and writes nothing, so the store is left exactly as it was.
#[tokio::test]
async fn the_listing_filter_and_the_create_agree_on_which_instances_are_campaign_targets() {
    for case in usability_cases() {
        let name = case.name();
        let (router, kept, own) = prepare_usability(&case).await;
        let target = case.usability.is_campaign_target();

        let (status, body) = list_filtered(&router, case.region, &case.instance).await;
        if target {
            assert_eq!(
                (status, listed_campaign_ids(&body)),
                (200, own.clone()),
                "case {name:?}: expected the campaign target's own campaigns {own:?}, \
                 got {status} {body}"
            );
        } else {
            assert_listing_refused(&name, status, &body);
        }

        // Whatever it answered, it changed nothing: the unfiltered listing of the same
        // region still reports every campaign the store held.
        let mut expected: Vec<String> = vec![kept.clone()];
        expected.extend(own.iter().cloned());
        let held = unfiltered_campaign_ids(&router, case.region, &name).await;
        assert_eq!(
            held, expected,
            "case {name:?}: expected the store to hold {expected:?} still, got {held:?}"
        );

        // The create against the same instance, which must agree about whether it is a
        // target.
        let (status, body) =
            create_attempt(&router, case.region, &case.instance, "second-campaign").await;
        let minted = if target {
            assert_eq!(
                status, 200,
                "case {name:?}: expected a campaign target to take a campaign, \
                 got {status} {body}"
            );
            Some(
                body["id"]
                    .as_str()
                    .unwrap_or_else(|| panic!("case {name:?}: expected a minted id, got {body}"))
                    .to_string(),
            )
        } else {
            assert_create_refused(&name, status, &body);
            None
        };

        // And they still agree after it: the target's listing carries the campaign the
        // create just minted, while the instance that is none is refused the same way and
        // had nothing minted for it.
        let (status, body) = list_filtered(&router, case.region, &case.instance).await;
        match &minted {
            Some(id) => {
                let mut after = own.clone();
                after.push(id.clone());
                assert_eq!(
                    (status, listed_campaign_ids(&body)),
                    (200, after.clone()),
                    "case {name:?}: expected the listing to carry {after:?}, got {status} {body}"
                );
            }
            None => {
                assert_listing_refused(&format!("{name}: after the refused create"), status, &body);
                let held = unfiltered_campaign_ids(&router, case.region, &name).await;
                assert_eq!(
                    held, expected,
                    "case {name:?}: expected the refused create to have minted nothing, \
                     got {held:?}"
                );
            }
        }
    }
}
