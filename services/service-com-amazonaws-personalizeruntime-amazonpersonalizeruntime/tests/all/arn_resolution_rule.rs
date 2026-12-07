// SPDX-License-Identifier: CC0-1.0

//! The rule this suite pins: **every ARN-carrying member of an inference request is
//! resolved by ONE rule, whatever resource kind it references** — the value is first read
//! as a reference to a resource of the member's own kind, and only then is the registry
//! searched and the entry served, which happens only once the clock has completed that
//! resource's create.
//!
//! So, for a campaign, a recommender and a filter alike:
//!
//! * a value whose resource type names another Personalize resource is refused
//!   `InvalidInputException` (HTTP 400) `The given <kind> ARN is invalid: <arn>` before
//!   anything is looked up, and one of the right type that names no resource after it earns
//!   the same condition in the CALLING OPERATION's own wording;
//! * a complete reference the registry does not hold and one whose resource's create is
//!   still outstanding earn the same sentence, `<arn> does not exist or is not active yet.`
//!   — the inference plane cannot tell those two apart;
//! * the same request is served (HTTP 200) once that create is due.
//!
//! The table below spans the class along the kind and along the member carrying it: the
//! campaign member of all three operations, `GetRecommendations`' recommender member, and
//! the filter member of all three operations plus a promotion's own. That SPAN is what is new
//! here: each half of the rule already has a suite of its own — `pending_resource_activation.rs`
//! owns the activation boundary, `arn_resource_type.rs` and `unresolved_resource_arns.rs` own
//! the two sentences — and this one states them TOGETHER, for every member and every kind, so a
//! member or kind that stopped following the shared rule shows up in one run. Every instant in
//! it is derived from one base taken at registration and offset by whole minutes, so no row
//! depends on how fast the host runs.

use std::time::{Duration, SystemTime};

use serde_json::{json, Value};

use service_com_amazonaws_personalizeruntime_amazonpersonalizeruntime::state::{
    self as registry, Campaign, RecipeType, Recommender,
};

use crate::support::{
    actions, ids, items, Emulator, ACTION_RECOMMENDATIONS, PERSONALIZE_RANKING, RECOMMENDATIONS,
};

/// The sentence for an ARN of the right kind the plane does not serve — whether because
/// the registry never held it or because its create is still outstanding. Written out here
/// rather than read from the crate: a test asserting the handler's own constant would pass
/// whatever that constant said.
fn unresolvable_message(arn: &str) -> String {
    format!("{arn} does not exist or is not active yet.")
}

/// The kind-qualified sentence for a value that references no resource of the member's
/// kind.
fn invalid_arn_message(kind: &str, given: &str) -> String {
    format!("The given {kind} ARN is invalid: {given}")
}

/// The unqualified sentence two of the three operations state for a value of the right
/// resource type that names no resource after it.
fn invalid_reference_message(given: &str) -> String {
    format!("The given ARN is invalid: {given}")
}

/// The ARN prefix every value below is built on, so a row varies only the resource part.
const ARN_PREFIX: &str = "arn:aws:personalize:us-east-1:000000000000:";

/// How far ahead the activation of a resource whose create is still outstanding lies.
/// Generous on purpose: the refusal must not depend on how long the test takes to reach
/// the call.
const PENDING_AHEAD: Duration = Duration::from_secs(3600);
/// How far in the past the activation of a resource whose create is complete lies.
const COMPLETED_AGO: Duration = Duration::from_secs(600);

/// How many entries the seeded catalogs hold.
const CATALOG_SIZE: usize = 8;

/// The domain use case the seeded recommenders back.
const USE_CASE: &str = "Top picks for you";

/// Campaigns whose create is complete, one per recipe type the three operations serve.
const CAMPAIGN_USER: &str = "arn:aws:personalize:us-east-1:000000000000:campaign/user-due";
const CAMPAIGN_RANKING: &str = "arn:aws:personalize:us-east-1:000000000000:campaign/ranking-due";
const CAMPAIGN_ACTIONS: &str = "arn:aws:personalize:us-east-1:000000000000:campaign/actions-due";

/// The same three, registered with their create still outstanding.
const CAMPAIGN_USER_PENDING: &str =
    "arn:aws:personalize:us-east-1:000000000000:campaign/user-pending";
const CAMPAIGN_RANKING_PENDING: &str =
    "arn:aws:personalize:us-east-1:000000000000:campaign/ranking-pending";
const CAMPAIGN_ACTIONS_PENDING: &str =
    "arn:aws:personalize:us-east-1:000000000000:campaign/actions-pending";

/// A recommender whose create is complete, and one whose create is outstanding.
const RECOMMENDER: &str = "arn:aws:personalize:us-east-1:000000000000:recommender/due";
const RECOMMENDER_PENDING: &str = "arn:aws:personalize:us-east-1:000000000000:recommender/pending";

/// Filters over the Items catalog, and over the Actions catalog, in both states.
const FILTER_ITEMS: &str = "arn:aws:personalize:us-east-1:000000000000:filter/items-due";
const FILTER_ITEMS_PENDING: &str = "arn:aws:personalize:us-east-1:000000000000:filter/items-pending";
const FILTER_ACTIONS: &str = "arn:aws:personalize:us-east-1:000000000000:filter/actions-due";
const FILTER_ACTIONS_PENDING: &str =
    "arn:aws:personalize:us-east-1:000000000000:filter/actions-pending";

/// Complete references of each kind the registry was never handed.
const CAMPAIGN_UNREGISTERED: &str =
    "arn:aws:personalize:us-east-1:000000000000:campaign/never-registered";
const RECOMMENDER_UNREGISTERED: &str =
    "arn:aws:personalize:us-east-1:000000000000:recommender/never-registered";
const FILTER_UNREGISTERED: &str =
    "arn:aws:personalize:us-east-1:000000000000:filter/never-registered";

/// An expression over the Items catalog the registry's parser accepts, selecting a
/// non-empty strict subset of the seeded catalog, so an applied filter is observable.
const ITEMS_EXPRESSION: &str = "INCLUDE ItemID WHERE Items.GENRE IN (\"Comedy\")";

/// The `inputList` a `GetPersonalizedRanking` row re-ranks: entries of the seeded catalog
/// that [`ITEMS_EXPRESSION`] keeps, so a served row reports a ranking whether or not it
/// also names a filter.
const RANKED_INPUT_LIST: [&str; 2] = ["item-0", "item-4"];
/// The same over the Actions catalog.
const ACTIONS_EXPRESSION: &str = "INCLUDE ActionID WHERE Actions.CHANNEL IN (\"App\")";

/// An emulator holding, of every resource kind, one instance whose create is complete and
/// one whose create is not — so a row varies only the value under test.
fn seeded() -> Emulator {
    let emulator = Emulator::new();
    let engine = &*emulator.engine;
    let base = SystemTime::now();
    let due = base - COMPLETED_AGO;
    let pending = base + PENDING_AHEAD;

    for (arn, recipe_type, active_at, state) in [
        (CAMPAIGN_USER, RecipeType::UserPersonalization, due, "due"),
        (
            CAMPAIGN_RANKING,
            RecipeType::PersonalizedRanking,
            due,
            "due",
        ),
        (
            CAMPAIGN_USER_PENDING,
            RecipeType::UserPersonalization,
            pending,
            "still being created",
        ),
        (
            CAMPAIGN_RANKING_PENDING,
            RecipeType::PersonalizedRanking,
            pending,
            "still being created",
        ),
    ] {
        assert!(
            registry::register_campaign(
                engine,
                Campaign::new(arn, "demo", recipe_type, items(CATALOG_SIZE)).active_from(active_at)
            ),
            "case {arn}: the campaign seam must register the campaign that is {state}"
        );
    }
    for (arn, active_at, state) in [
        (CAMPAIGN_ACTIONS, due, "due"),
        (CAMPAIGN_ACTIONS_PENDING, pending, "still being created"),
    ] {
        assert!(
            registry::register_campaign(
                engine,
                Campaign::new_actions(arn, "actions", actions(CATALOG_SIZE)).active_from(active_at)
            ),
            "case {arn}: the campaign seam must register the actions campaign that is {state}"
        );
    }

    for (arn, active_at, state) in [
        (RECOMMENDER, due, "due"),
        (RECOMMENDER_PENDING, pending, "still being created"),
    ] {
        assert!(
            registry::register_recommender(
                engine,
                Recommender::new(arn, "demo", USE_CASE, items(CATALOG_SIZE)).active_from(active_at)
            ),
            "case {arn}: the recommender seam must register the recommender that is {state}"
        );
    }

    for (arn, expression, active_at, state) in [
        (FILTER_ITEMS, ITEMS_EXPRESSION, due, "due"),
        (
            FILTER_ITEMS_PENDING,
            ITEMS_EXPRESSION,
            pending,
            "still being created",
        ),
        (FILTER_ACTIONS, ACTIONS_EXPRESSION, due, "due"),
        (
            FILTER_ACTIONS_PENDING,
            ACTIONS_EXPRESSION,
            pending,
            "still being created",
        ),
    ] {
        assert_eq!(
            registry::register_filter_active_at(engine, arn, expression, active_at),
            Ok(true),
            "case {arn}: the filter seam must register the filter that is {state}"
        );
    }

    emulator
}

/// How a request carries the ARN value under test, with every other member resolvable.
type Build = fn(&str) -> Value;

/// One ARN-carrying member, with the four states of the resource kind it references.
struct Path {
    /// How the member reads in a case name.
    case: &'static str,
    /// The operation's modelled route.
    route: &'static str,
    /// The resource kind this member references, as the ARN's resource type spells it and
    /// as a kind-qualified refusal names it.
    kind: &'static str,
    /// Whether this operation words the refusal of a value naming no resource after that
    /// type with the kind: `GetActionRecommendations` does, the other two do not.
    kind_qualified: bool,
    /// A request carrying the value under test in this member.
    request: Build,
    /// The output member the operation reports its ranked entries in, and the member of an
    /// entry carrying its id — what a served row must come back carrying.
    result: (&'static str, &'static str),
    /// A registered resource of the kind whose create is complete.
    due: &'static str,
    /// A registered resource of the kind whose create is still outstanding.
    pending: &'static str,
    /// A complete reference of the kind the registry was never handed.
    unregistered: &'static str,
}

/// Every ARN member of this service: the campaign member of all three operations, the
/// recommender member, and every filter member.
fn paths() -> Vec<Path> {
    vec![
        Path {
            case: "GetRecommendations campaignArn",
            route: RECOMMENDATIONS,
            kind: "campaign",
            kind_qualified: false,
            request: |arn| json!({ "campaignArn": arn, "userId": "user-1", "numResults": 3 }),
            result: ("itemList", "itemId"),
            due: CAMPAIGN_USER,
            pending: CAMPAIGN_USER_PENDING,
            unregistered: CAMPAIGN_UNREGISTERED,
        },
        Path {
            case: "GetPersonalizedRanking campaignArn",
            route: PERSONALIZE_RANKING,
            kind: "campaign",
            kind_qualified: false,
            request: |arn| {
                json!({
                    "campaignArn": arn,
                    "userId": "user-1",
                    "inputList": RANKED_INPUT_LIST,
                })
            },
            result: ("personalizedRanking", "itemId"),
            due: CAMPAIGN_RANKING,
            pending: CAMPAIGN_RANKING_PENDING,
            unregistered: CAMPAIGN_UNREGISTERED,
        },
        Path {
            case: "GetActionRecommendations campaignArn",
            route: ACTION_RECOMMENDATIONS,
            kind: "campaign",
            kind_qualified: true,
            request: |arn| json!({ "campaignArn": arn, "userId": "user-1", "numResults": 2 }),
            result: ("actionList", "actionId"),
            due: CAMPAIGN_ACTIONS,
            pending: CAMPAIGN_ACTIONS_PENDING,
            unregistered: CAMPAIGN_UNREGISTERED,
        },
        Path {
            case: "GetRecommendations recommenderArn",
            route: RECOMMENDATIONS,
            kind: "recommender",
            kind_qualified: false,
            request: |arn| json!({ "recommenderArn": arn, "userId": "user-1", "numResults": 3 }),
            result: ("itemList", "itemId"),
            due: RECOMMENDER,
            pending: RECOMMENDER_PENDING,
            unregistered: RECOMMENDER_UNREGISTERED,
        },
        Path {
            case: "GetRecommendations filterArn on a campaign",
            route: RECOMMENDATIONS,
            kind: "filter",
            kind_qualified: false,
            request: |arn| {
                json!({ "campaignArn": CAMPAIGN_USER, "userId": "user-1", "filterArn": arn })
            },
            result: ("itemList", "itemId"),
            due: FILTER_ITEMS,
            pending: FILTER_ITEMS_PENDING,
            unregistered: FILTER_UNREGISTERED,
        },
        Path {
            case: "GetRecommendations filterArn on a recommender",
            route: RECOMMENDATIONS,
            kind: "filter",
            kind_qualified: false,
            request: |arn| {
                json!({ "recommenderArn": RECOMMENDER, "userId": "user-1", "filterArn": arn })
            },
            result: ("itemList", "itemId"),
            due: FILTER_ITEMS,
            pending: FILTER_ITEMS_PENDING,
            unregistered: FILTER_UNREGISTERED,
        },
        Path {
            case: "GetRecommendations promotions[0].filterArn",
            route: RECOMMENDATIONS,
            kind: "filter",
            kind_qualified: false,
            request: |arn| {
                json!({
                    "campaignArn": CAMPAIGN_USER,
                    "userId": "user-1",
                    "promotions": [{
                        "name": "promo",
                        "percentPromotedItems": 50,
                        "filterArn": arn,
                    }],
                })
            },
            result: ("itemList", "itemId"),
            due: FILTER_ITEMS,
            pending: FILTER_ITEMS_PENDING,
            unregistered: FILTER_UNREGISTERED,
        },
        Path {
            case: "GetPersonalizedRanking filterArn",
            route: PERSONALIZE_RANKING,
            kind: "filter",
            kind_qualified: false,
            request: |arn| {
                json!({
                    "campaignArn": CAMPAIGN_RANKING,
                    "userId": "user-1",
                    "inputList": RANKED_INPUT_LIST,
                    "filterArn": arn,
                })
            },
            result: ("personalizedRanking", "itemId"),
            due: FILTER_ITEMS,
            pending: FILTER_ITEMS_PENDING,
            unregistered: FILTER_UNREGISTERED,
        },
        Path {
            case: "GetActionRecommendations filterArn",
            route: ACTION_RECOMMENDATIONS,
            kind: "filter",
            kind_qualified: true,
            request: |arn| {
                json!({
                    "campaignArn": CAMPAIGN_ACTIONS,
                    "userId": "user-1",
                    "numResults": 2,
                    "filterArn": arn,
                })
            },
            result: ("actionList", "actionId"),
            due: FILTER_ACTIONS,
            pending: FILTER_ACTIONS_PENDING,
            unregistered: FILTER_UNREGISTERED,
        },
    ]
}

#[tokio::test]
async fn an_unheld_reference_and_one_whose_create_is_outstanding_earn_the_same_sentence() {
    let emulator = seeded();

    for path in paths() {
        for (state, arn) in [
            ("registered, create still outstanding", path.pending),
            ("never registered", path.unregistered),
        ] {
            let refusal = emulator.refusal(path.route, (path.request)(arn)).await;
            assert_eq!(
                (
                    refusal.status,
                    refusal.code.as_str(),
                    refusal.errortype.as_str()
                ),
                (400, "InvalidInputException", "InvalidInputException"),
                "case {} ({state}): expected 400 InvalidInputException in both __type and \
                 x-amzn-errortype, got {refusal:?}",
                path.case
            );
            assert_eq!(
                refusal.message,
                unresolvable_message(arn),
                "case {} ({state}): expected the one unresolved-reference sentence naming the \
                 request's own ARN, got {:?}",
                path.case,
                refusal.message
            );
        }
    }
}

#[tokio::test]
async fn the_same_request_is_served_once_the_referenced_resources_create_is_due() {
    let emulator = seeded();

    for path in paths() {
        let body = (path.request)(path.due);
        let (status, parsed) = emulator.call(path.route, &body).await;
        assert_eq!(
            status, 200,
            "case {}: a reference whose resource's create is complete must be served, got \
             {status} with {parsed}",
            path.case
        );
        // Served means the reference really resolved to a catalog: the response reports the
        // entries the resolved resource holds, so a row cannot pass against a 200 that
        // resolved nothing.
        let (member, id_member) = path.result;
        let reported = ids(&parsed, member, id_member);
        assert!(
            !reported.is_empty(),
            "case {}: a served request must report the resolved resource's entries in \
             {member}, got {parsed}",
            path.case
        );
    }
}

#[tokio::test]
async fn a_value_referencing_no_resource_of_the_members_kind_is_refused_before_any_lookup() {
    let emulator = seeded();

    for path in paths() {
        // Another Personalize resource type: no resource of this member's kind can ever
        // answer to it, and every operation reports that with the kind.
        let other_kind = format!("{ARN_PREFIX}dataset-group/some-group");
        let refusal = emulator
            .refusal(path.route, (path.request)(&other_kind))
            .await;
        assert_eq!(
            (refusal.status, refusal.message.as_str()),
            (400, invalid_arn_message(path.kind, &other_kind).as_str()),
            "case {} (another resource type): expected the kind-qualified invalid-ARN \
             refusal, got {refusal:?}",
            path.case
        );

        // The right resource type naming no resource after it: the same condition, in the
        // calling OPERATION's own wording.
        let no_resource_id = format!("{ARN_PREFIX}{}/", path.kind);
        let refusal = emulator
            .refusal(path.route, (path.request)(&no_resource_id))
            .await;
        let expected = if path.kind_qualified {
            invalid_arn_message(path.kind, &no_resource_id)
        } else {
            invalid_reference_message(&no_resource_id)
        };
        assert_eq!(
            (refusal.status, refusal.message.as_str()),
            (400, expected.as_str()),
            "case {} (no resource after the type): expected this operation's own \
             invalid-ARN refusal, got {refusal:?}",
            path.case
        );
    }
}

#[tokio::test]
async fn one_request_resolves_references_of_two_kinds_through_the_same_rule() {
    // Both halves of a request — the resource it recommends from and the filter it names —
    // go through the one resolver, so a call naming an ACTIVE resource of each kind is
    // served with that filter applied, and the identical call naming a filter whose create
    // is outstanding is refused instead.
    let emulator = seeded();

    for (case, target) in [
        ("campaign", json!({ "campaignArn": CAMPAIGN_USER })),
        ("recommender", json!({ "recommenderArn": RECOMMENDER })),
    ] {
        let mut filtered = target.clone();
        let mut unfiltered = target.clone();
        let members = filtered.as_object_mut().expect("the row is a JSON object");
        members.insert("userId".to_string(), json!("user-1"));
        members.insert("numResults".to_string(), json!(CATALOG_SIZE));
        members.insert("filterArn".to_string(), json!(FILTER_ITEMS));
        let members = unfiltered.as_object_mut().expect("the row is a JSON object");
        members.insert("userId".to_string(), json!("user-1"));
        members.insert("numResults".to_string(), json!(CATALOG_SIZE));

        let kept = ids(
            &emulator.ok(RECOMMENDATIONS, filtered.clone()).await,
            "itemList",
            "itemId",
        );
        let all = ids(
            &emulator.ok(RECOMMENDATIONS, unfiltered).await,
            "itemList",
            "itemId",
        );
        assert!(
            !kept.is_empty() && kept.len() < all.len(),
            "case {case} with a filter whose create is due: the filter must select a \
             non-empty strict subset of the catalog, got {kept:?} out of {all:?}"
        );

        let mut pending = filtered;
        pending
            .as_object_mut()
            .expect("the row is a JSON object")
            .insert("filterArn".to_string(), json!(FILTER_ITEMS_PENDING));
        let refusal = emulator.refusal(RECOMMENDATIONS, pending).await;
        assert_eq!(
            (refusal.status, refusal.message.as_str()),
            (400, unresolvable_message(FILTER_ITEMS_PENDING).as_str()),
            "case {case} with a filter whose create is outstanding: the identical request \
             must be refused instead of served, got {refusal:?}"
        );
    }
}
