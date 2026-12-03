// SPDX-License-Identifier: CC0-1.0

//! The rule this suite pins: **the inference plane serves a campaign, a recommender and
//! a filter only once the clock has completed its create** — a registered resource whose
//! activation instant is still in the future is refused exactly as one that was never
//! registered: HTTP 400 `InvalidInputException` with the message
//! `<arn> does not exist or is not active yet.` naming the ARN the request sent. It is
//! the SAME rule for all three resource kinds, because the data plane cannot tell
//! "never created" from "created, not ACTIVE yet", which is what that one message states
//! and what `filterArn`'s own documentation warns about ("When using this parameter, be
//! sure the filter resource is `ACTIVE`.").
//!
//! The table spans what the rule generalises over: the resource KIND (campaign,
//! recommender, filter), the request MEMBER that names it (`campaignArn`,
//! `recommenderArn`, `filterArn` and a promotion's own `filterArn`), the OPERATION
//! (all three this service models) and the activation instant's position relative to the
//! call (well in the future, just in the future, exactly due, just past, well past) —
//! the same resource, registered with nothing but that instant changed, flips between
//! refused and served at that boundary.
//!
//! Every instant here is derived from one base taken at registration and offset by whole
//! minutes, so no row depends on how fast the host runs.

use std::time::{Duration, SystemTime};

use serde_json::{json, Value};

use service_com_amazonaws_personalizeruntime_amazonpersonalizeruntime::state::{
    self as registry, Campaign, RecipeType, Recommender,
};

use crate::support::{
    actions, items, Emulator, ACTION_RECOMMENDATIONS, PERSONALIZE_RANKING, RECOMMENDATIONS,
};

/// The one message form the data plane uses for a reference it cannot resolve to an
/// ACTIVE resource. Written out here rather than read from the crate: a test asserting
/// the handler's own constant would pass whatever that constant said.
fn unresolvable_message(arn: &str) -> String {
    format!("{arn} does not exist or is not active yet.")
}

/// How far in the future a "still being created" resource's activation lies. Generous on
/// purpose: the refusal must not depend on how long the test takes to reach the call.
const PENDING_AHEAD: Duration = Duration::from_secs(3600);
/// A second, smaller future offset, so no row depends on one magnitude.
const PENDING_SOON: Duration = Duration::from_secs(60);
/// How far in the past an already-completed create lies, for the served rows.
const COMPLETED_AGO: Duration = Duration::from_secs(600);

/// How many entries the seeded catalogs hold.
const CATALOG_SIZE: usize = 8;

/// A registered, ACTIVE `USER_PERSONALIZATION` campaign.
const CAMPAIGN_USER: &str = "arn:aws:personalize:us-east-1:000000000000:campaign/user-active";
/// A registered, ACTIVE `PERSONALIZED_RANKING` campaign.
const CAMPAIGN_RANKING: &str = "arn:aws:personalize:us-east-1:000000000000:campaign/ranking-active";
/// A registered, ACTIVE `PERSONALIZED_ACTIONS` campaign.
const CAMPAIGN_ACTIONS: &str = "arn:aws:personalize:us-east-1:000000000000:campaign/actions-active";

/// The same three campaigns, registered with an activation instant still ahead.
const CAMPAIGN_USER_PENDING: &str =
    "arn:aws:personalize:us-east-1:000000000000:campaign/user-pending";
const CAMPAIGN_RANKING_PENDING: &str =
    "arn:aws:personalize:us-east-1:000000000000:campaign/ranking-pending";
const CAMPAIGN_ACTIONS_PENDING: &str =
    "arn:aws:personalize:us-east-1:000000000000:campaign/actions-pending";

/// A registered, ACTIVE domain recommender, and one still being created.
const RECOMMENDER: &str = "arn:aws:personalize:us-east-1:000000000000:recommender/active";
const RECOMMENDER_PENDING: &str = "arn:aws:personalize:us-east-1:000000000000:recommender/pending";

/// The domain use case the seeded recommenders back.
const USE_CASE: &str = "Top picks for you";

/// Filters over the Items catalog: one registered as ready, one registered with an
/// activation instant in the past (the explicit-instant seam, already due), one whose
/// activation falls exactly at the instant it was registered, and two still ahead.
const FILTER_READY: &str = "arn:aws:personalize:us-east-1:000000000000:filter/items-ready";
const FILTER_DUE: &str = "arn:aws:personalize:us-east-1:000000000000:filter/items-due";
const FILTER_AT_INSTANT: &str =
    "arn:aws:personalize:us-east-1:000000000000:filter/items-at-instant";
const FILTER_PENDING: &str = "arn:aws:personalize:us-east-1:000000000000:filter/items-pending";
const FILTER_PENDING_SOON: &str = "arn:aws:personalize:us-east-1:000000000000:filter/items-soon";

/// Filters over the Actions catalog, for `GetActionRecommendations`.
const ACTION_FILTER_READY: &str = "arn:aws:personalize:us-east-1:000000000000:filter/actions-ready";
const ACTION_FILTER_PENDING: &str =
    "arn:aws:personalize:us-east-1:000000000000:filter/actions-pending";

/// An expression over the Items catalog the registry's parser accepts, selecting a
/// non-empty strict subset of the seeded catalog, so only the activation instant decides
/// a row.
const ITEMS_EXPRESSION: &str = "INCLUDE ItemID WHERE Items.GENRE IN (\"Comedy\")";
/// The same over the Actions catalog.
const ACTIONS_EXPRESSION: &str = "INCLUDE ActionID WHERE Actions.CHANNEL IN (\"App\")";

/// An emulator holding, of every resource kind, one instance whose create is complete and
/// one whose create is not — so a row varies nothing but that instant.
fn seeded() -> Emulator {
    let emulator = Emulator::new();
    let engine = &*emulator.engine;
    let base = SystemTime::now();
    let pending = base + PENDING_AHEAD;
    let soon = base + PENDING_SOON;
    let completed = base - COMPLETED_AGO;

    for (arn, recipe_type) in [
        (CAMPAIGN_USER, RecipeType::UserPersonalization),
        (CAMPAIGN_RANKING, RecipeType::PersonalizedRanking),
    ] {
        assert!(
            registry::register_campaign(
                engine,
                Campaign::new(arn, "demo", recipe_type, items(CATALOG_SIZE)).active_from(completed)
            ),
            "case {arn}: the campaign seam must register the ACTIVE campaign"
        );
    }
    assert!(
        registry::register_campaign(
            engine,
            Campaign::new_actions(CAMPAIGN_ACTIONS, "actions", actions(CATALOG_SIZE))
                .active_from(completed)
        ),
        "the campaign seam must register the ACTIVE PERSONALIZED_ACTIONS campaign"
    );
    for (arn, recipe_type) in [
        (CAMPAIGN_USER_PENDING, RecipeType::UserPersonalization),
        (CAMPAIGN_RANKING_PENDING, RecipeType::PersonalizedRanking),
    ] {
        assert!(
            registry::register_campaign(
                engine,
                Campaign::new(arn, "demo", recipe_type, items(CATALOG_SIZE)).active_from(pending)
            ),
            "case {arn}: the campaign seam must register the campaign that is still being created"
        );
    }
    assert!(
        registry::register_campaign(
            engine,
            Campaign::new_actions(CAMPAIGN_ACTIONS_PENDING, "actions", actions(CATALOG_SIZE))
                .active_from(pending)
        ),
        "the campaign seam must register the PERSONALIZED_ACTIONS campaign that is still being \
         created"
    );

    assert!(
        registry::register_recommender(
            engine,
            Recommender::new(RECOMMENDER, "active", USE_CASE, items(CATALOG_SIZE))
                .active_from(completed)
        ),
        "the recommender seam must register the ACTIVE recommender"
    );
    assert!(
        registry::register_recommender(
            engine,
            Recommender::new(RECOMMENDER_PENDING, "pending", USE_CASE, items(CATALOG_SIZE))
                .active_from(pending)
        ),
        "the recommender seam must register the recommender that is still being created"
    );

    // The filter seam, with and without an activation instant: `register_filter`
    // registers a filter that is ready as registered, which is the same thing as an
    // instant that has already passed.
    assert_eq!(
        registry::register_filter(engine, FILTER_READY, ITEMS_EXPRESSION),
        Ok(true),
        "the filter seam must register the ready filter"
    );
    assert_eq!(
        registry::register_filter(engine, ACTION_FILTER_READY, ACTIONS_EXPRESSION),
        Ok(true),
        "the filter seam must register the ready Actions filter"
    );
    for (arn, active_at, state) in [
        (FILTER_DUE, completed, "already due"),
        (FILTER_AT_INSTANT, base, "due at the instant it was registered"),
        (FILTER_PENDING, pending, "still being created"),
        (FILTER_PENDING_SOON, soon, "still being created, soon"),
        (ACTION_FILTER_PENDING, pending, "still being created, Actions"),
    ] {
        let expression = if arn == ACTION_FILTER_PENDING {
            ACTIONS_EXPRESSION
        } else {
            ITEMS_EXPRESSION
        };
        assert_eq!(
            registry::register_filter_active_at(engine, arn, expression, active_at),
            Ok(true),
            "case {arn}: the filter seam must register the filter that is {state}"
        );
    }

    emulator
}

/// One row of the table: a request, and the ARN in it whose create is not complete.
struct Row {
    case: String,
    route: &'static str,
    arn: &'static str,
    body: Value,
}

/// Every operation × every request member that names a registry resource × every
/// resource kind, with that resource registered but not ACTIVE yet.
fn pending_rows() -> Vec<Row> {
    let mut rows: Vec<Row> = Vec::new();

    // `campaignArn`: the kind that already followed the rule, kept in the table so one
    // run states it for all three kinds alike.
    rows.push(Row {
        case: "GetRecommendations campaignArn".to_string(),
        route: RECOMMENDATIONS,
        arn: CAMPAIGN_USER_PENDING,
        body: json!({ "campaignArn": CAMPAIGN_USER_PENDING, "userId": "user-1", "numResults": 3 }),
    });
    rows.push(Row {
        case: "GetPersonalizedRanking campaignArn".to_string(),
        route: PERSONALIZE_RANKING,
        arn: CAMPAIGN_RANKING_PENDING,
        body: json!({
            "campaignArn": CAMPAIGN_RANKING_PENDING,
            "userId": "user-1",
            "inputList": ["item-1", "item-2"],
        }),
    });
    rows.push(Row {
        case: "GetActionRecommendations campaignArn".to_string(),
        route: ACTION_RECOMMENDATIONS,
        arn: CAMPAIGN_ACTIONS_PENDING,
        body: json!({
            "campaignArn": CAMPAIGN_ACTIONS_PENDING,
            "userId": "user-1",
            "numResults": 2,
        }),
    });

    // `recommenderArn`, the other resource `GetRecommendations` recommends from.
    rows.push(Row {
        case: "GetRecommendations recommenderArn".to_string(),
        route: RECOMMENDATIONS,
        arn: RECOMMENDER_PENDING,
        body: json!({ "recommenderArn": RECOMMENDER_PENDING, "userId": "user-1" }),
    });

    // `filterArn`, on every operation that takes one, with the campaign or recommender
    // ACTIVE so the filter is the only thing not yet served. Both future offsets are
    // tried, so no row depends on one magnitude.
    for (offset, filter) in [
        ("an hour ahead", FILTER_PENDING),
        ("a minute ahead", FILTER_PENDING_SOON),
    ] {
        rows.push(Row {
            case: format!("GetRecommendations filterArn on a campaign, {offset}"),
            route: RECOMMENDATIONS,
            arn: filter,
            body: json!({
                "campaignArn": CAMPAIGN_USER,
                "userId": "user-1",
                "filterArn": filter,
            }),
        });
        rows.push(Row {
            case: format!("GetRecommendations filterArn on a recommender, {offset}"),
            route: RECOMMENDATIONS,
            arn: filter,
            body: json!({
                "recommenderArn": RECOMMENDER,
                "userId": "user-1",
                "filterArn": filter,
            }),
        });
        rows.push(Row {
            case: format!("GetRecommendations promotions[0].filterArn, {offset}"),
            route: RECOMMENDATIONS,
            arn: filter,
            body: json!({
                "campaignArn": CAMPAIGN_USER,
                "userId": "user-1",
                "promotions": [{
                    "name": "promo",
                    "percentPromotedItems": 50,
                    "filterArn": filter,
                }],
            }),
        });
        rows.push(Row {
            case: format!("GetPersonalizedRanking filterArn, {offset}"),
            route: PERSONALIZE_RANKING,
            arn: filter,
            body: json!({
                "campaignArn": CAMPAIGN_RANKING,
                "userId": "user-1",
                "inputList": ["item-1", "item-2"],
                "filterArn": filter,
            }),
        });
    }
    rows.push(Row {
        case: "GetActionRecommendations filterArn".to_string(),
        route: ACTION_RECOMMENDATIONS,
        arn: ACTION_FILTER_PENDING,
        body: json!({
            "campaignArn": CAMPAIGN_ACTIONS,
            "userId": "user-1",
            "numResults": 2,
            "filterArn": ACTION_FILTER_PENDING,
        }),
    });

    rows
}

/// The same requests, naming the instances whose create IS complete: the rule is a
/// boundary, not a refusal of everything registered through those seams.
fn served_rows() -> Vec<(String, &'static str, Value)> {
    let mut rows: Vec<(String, &'static str, Value)> = Vec::new();

    rows.push((
        "GetRecommendations on an ACTIVE campaign".to_string(),
        RECOMMENDATIONS,
        json!({ "campaignArn": CAMPAIGN_USER, "userId": "user-1", "numResults": 3 }),
    ));
    rows.push((
        "GetRecommendations on an ACTIVE recommender".to_string(),
        RECOMMENDATIONS,
        json!({ "recommenderArn": RECOMMENDER, "userId": "user-1" }),
    ));
    rows.push((
        "GetPersonalizedRanking on an ACTIVE campaign".to_string(),
        PERSONALIZE_RANKING,
        json!({
            "campaignArn": CAMPAIGN_RANKING,
            "userId": "user-1",
            "inputList": ["item-1", "item-2"],
        }),
    ));
    rows.push((
        "GetActionRecommendations on an ACTIVE campaign".to_string(),
        ACTION_RECOMMENDATIONS,
        json!({ "campaignArn": CAMPAIGN_ACTIONS, "userId": "user-1", "numResults": 2 }),
    ));

    // Each filter whose activation has fallen due — registered ready, registered with a
    // past instant, and registered with the instant it was registered at (the boundary
    // `now >= active_at` admits).
    for (state, filter) in [
        ("registered ready", FILTER_READY),
        ("registered with a past instant", FILTER_DUE),
        ("due at the instant it was registered", FILTER_AT_INSTANT),
    ] {
        rows.push((
            format!("GetRecommendations with a filter {state}"),
            RECOMMENDATIONS,
            json!({ "campaignArn": CAMPAIGN_USER, "userId": "user-1", "filterArn": filter }),
        ));
        rows.push((
            format!("GetRecommendations promotion with a filter {state}"),
            RECOMMENDATIONS,
            json!({
                "campaignArn": CAMPAIGN_USER,
                "userId": "user-1",
                "promotions": [{
                    "name": "promo",
                    "percentPromotedItems": 50,
                    "filterArn": filter,
                }],
            }),
        ));
        rows.push((
            format!("GetPersonalizedRanking with a filter {state}"),
            PERSONALIZE_RANKING,
            json!({
                "campaignArn": CAMPAIGN_RANKING,
                "userId": "user-1",
                "inputList": ["item-1", "item-2"],
                "filterArn": filter,
            }),
        ));
    }
    rows.push((
        "GetActionRecommendations with a ready Actions filter".to_string(),
        ACTION_RECOMMENDATIONS,
        json!({
            "campaignArn": CAMPAIGN_ACTIONS,
            "userId": "user-1",
            "numResults": 2,
            "filterArn": ACTION_FILTER_READY,
        }),
    ));

    rows
}

#[tokio::test]
async fn a_resource_whose_create_is_not_complete_is_refused_naming_its_own_arn() {
    let emulator = seeded();

    for row in pending_rows() {
        let refusal = emulator.refusal(row.route, row.body.clone()).await;
        assert_eq!(
            (
                refusal.status,
                refusal.code.as_str(),
                refusal.errortype.as_str()
            ),
            (400, "InvalidInputException", "InvalidInputException"),
            "case {:?}: expected 400 InvalidInputException in both __type and \
             x-amzn-errortype, got {refusal:?}",
            row.case
        );
        assert_eq!(
            refusal.message,
            unresolvable_message(row.arn),
            "case {:?}: expected the message to name the request's own ARN, got {:?}",
            row.case,
            refusal.message
        );
    }
}

#[tokio::test]
async fn the_same_request_is_served_once_the_resources_create_is_due() {
    let emulator = seeded();

    for (case, route, body) in served_rows() {
        let (status, parsed) = emulator.call(route, &body).await;
        assert_eq!(
            status, 200,
            "case {case:?}: a resource whose create is complete must be served, got \
             {status} with {parsed}"
        );
    }
}

#[tokio::test]
async fn the_refusal_is_not_about_the_entry_being_missing() {
    // What separates "created, not ACTIVE yet" from "never created" is only visible
    // through the seam: the registry DOES hold the resource, with its expression and its
    // catalog intact, while the request naming it is refused.
    let emulator = seeded();
    let engine = &*emulator.engine;

    let stored = registry::stored_filter(engine, FILTER_PENDING)
        .expect("the filter that is still being created is registered");
    assert_eq!(
        (stored.arn.as_str(), stored.expression.as_str()),
        (FILTER_PENDING, ITEMS_EXPRESSION),
        "case pending filter: the registry must hold the filter it was handed, got {stored:?}"
    );
    let ready = registry::stored_filter(engine, FILTER_READY)
        .expect("the filter registered as ready is registered");
    assert!(
        stored.active_at > ready.active_at,
        "case pending filter: the filter still being created must carry an activation \
         instant later than the one registered as ready, got {:?} against {:?}",
        stored.active_at,
        ready.active_at
    );
    assert!(
        registry::campaign(engine, CAMPAIGN_USER_PENDING).is_some(),
        "case pending campaign: the registry must hold the campaign it was handed"
    );
    assert!(
        registry::recommender(engine, RECOMMENDER_PENDING).is_some(),
        "case pending recommender: the registry must hold the recommender it was handed"
    );
}

#[tokio::test]
async fn the_refusal_is_a_read_so_it_repeats_and_mints_nothing() {
    let emulator = seeded();
    let engine = &*emulator.engine;
    let body = json!({
        "campaignArn": CAMPAIGN_USER,
        "userId": "user-1",
        "filterArn": FILTER_PENDING,
    });

    let before = registry::issued_recommendation_ids(engine).expect("the registry is reachable");
    let activation_before = registry::stored_filter(engine, FILTER_PENDING)
        .expect("the filter is registered")
        .active_at;
    let first = emulator.refusal(RECOMMENDATIONS, body.clone()).await;
    let second = emulator.refusal(RECOMMENDATIONS, body).await;
    let after = registry::issued_recommendation_ids(engine).expect("the registry is reachable");
    let activation_after = registry::stored_filter(engine, FILTER_PENDING)
        .expect("the filter is still registered")
        .active_at;

    assert_eq!(
        (first.status, first.code.as_str(), first.message.as_str()),
        (
            second.status,
            second.code.as_str(),
            second.message.as_str()
        ),
        "case repeated refusal: the same request must be refused the same way, got \
         {first:?} then {second:?}"
    );
    assert_eq!(
        before, after,
        "case repeated refusal: a refused request must mint no recommendationId, got \
         {before:?} then {after:?}"
    );
    assert_eq!(
        activation_before, activation_after,
        "case repeated refusal: a refused request must not move the filter's activation \
         instant, got {activation_before:?} then {activation_after:?}"
    );
}

#[tokio::test]
async fn a_filter_that_is_not_active_yet_is_refused_rather_than_applied() {
    // The observable difference the rule decides: the same request, with the same
    // expression, is SERVED with the filter applied once its create is complete and
    // REFUSED before then — never served with the filter quietly applied or ignored.
    let emulator = seeded();

    let served = emulator
        .ok(
            RECOMMENDATIONS,
            json!({
                "campaignArn": CAMPAIGN_USER,
                "userId": "user-1",
                "numResults": 25,
                "filterArn": FILTER_READY,
            }),
        )
        .await;
    let unfiltered = emulator
        .ok(
            RECOMMENDATIONS,
            json!({ "campaignArn": CAMPAIGN_USER, "userId": "user-1", "numResults": 25 }),
        )
        .await;
    let kept = crate::support::ids(&served, "itemList", "itemId");
    let all = crate::support::ids(&unfiltered, "itemList", "itemId");
    assert!(
        !kept.is_empty() && kept.len() < all.len(),
        "case active filter: the filter must select a non-empty strict subset of the \
         catalog, got {kept:?} out of {all:?}"
    );

    let refusal = emulator
        .refusal(
            RECOMMENDATIONS,
            json!({
                "campaignArn": CAMPAIGN_USER,
                "userId": "user-1",
                "numResults": 25,
                "filterArn": FILTER_PENDING,
            }),
        )
        .await;
    assert_eq!(
        (refusal.status, refusal.message.as_str()),
        (400, unresolvable_message(FILTER_PENDING).as_str()),
        "case pending filter: the identical request must be refused instead of served, \
         got {refusal:?}"
    );
}
