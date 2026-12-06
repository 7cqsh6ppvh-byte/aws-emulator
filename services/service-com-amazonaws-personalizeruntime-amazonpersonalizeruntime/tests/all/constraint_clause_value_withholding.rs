// SPDX-License-Identifier: CC0-1.0

//! What a constraint-violation clause of this service states, wherever the constraint was
//! checked.
//!
//! The rule, over every constraint class and every member that carries one: a clause names
//! the offending MEMBER PATH and the requirement the value broke — `Value at '<path>'
//! failed to satisfy constraint: <requirement>` — and states no byte of the value the
//! request sent. It is the dialect `src/service.rs` hands the shared renderer for the
//! refusals the BOUNDARY settles (the value is withheld for every member path, whatever
//! constraint it broke), and a requirement a HANDLER checks — a documented bound the model
//! does not carry, a documented map key, a column the resolved Items dataset has to carry —
//! is the same statement about the same request member, so it is stated the same way.
//!
//! So one member cannot come back two ways: `numResults` below the `@range` minimum the
//! model carries and `numResults` past the documented maximum it does not are both answered
//! with the member, the requirement and nothing of the value, and a client that lifts the
//! clause out of the message reads one dialect whichever side of the boundary refused it.
//!
//! The envelope is a separate choice and is NOT this rule: a boundary refusal carries AWS's
//! `N validation error(s) detected: ` count in front of its clauses, so a row asserts the
//! clause at the END of the message and the two refusal channels keep their own codes
//! (`ValidationException` at the boundary, this service's `InvalidInputException` for a
//! requirement a handler checked).

use serde_json::{json, Value};

use service_com_amazonaws_personalizeruntime_amazonpersonalizeruntime::state::{
    self as registry, Campaign, RecipeType, MAX_METADATA_COLUMNS, MAX_NUM_ACTION_RESULTS,
    MAX_NUM_RESULTS, MAX_NUM_RESULTS_WITH_METADATA, METADATA_DATASET_ITEMS,
};

use crate::support::{
    actions, items, Emulator, ACTION_RECOMMENDATIONS, COLUMN_GENRE, PERSONALIZE_RANKING,
    RECOMMENDATIONS,
};

/// A registered `USER_PERSONALIZATION` campaign with metadata in recommendations enabled —
/// what `GetRecommendations` serves.
const CAMPAIGN_USER: &str =
    "arn:aws:personalize:us-east-1:000000000000:campaign/user-personalization";
/// A registered `PERSONALIZED_RANKING` campaign with metadata enabled, for
/// `GetPersonalizedRanking`.
const CAMPAIGN_RANKING: &str = "arn:aws:personalize:us-east-1:000000000000:campaign/ranking";
/// A registered `PERSONALIZED_ACTIONS` campaign, for `GetActionRecommendations`.
const CAMPAIGN_ACTIONS: &str = "arn:aws:personalize:us-east-1:000000000000:campaign/actions";

/// How many entries the seeded catalogs hold.
const CATALOG_SIZE: usize = 6;

/// A column name no seeded Items catalog carries (its columns are `GENRE` and `YEAR`).
const COLUMN_NOT_IN_CATALOG: &str = "DIRECTOR";
/// A second one, for a list that mixes an admitted column with one the catalog lacks.
const OTHER_COLUMN_NOT_IN_CATALOG: &str = "BUDGET";

/// An emulator whose registry serves every operation of this service.
fn seeded() -> Emulator {
    let emulator = Emulator::new();
    let engine = &*emulator.engine;
    for (arn, recipe_type) in [
        (CAMPAIGN_USER, RecipeType::UserPersonalization),
        (CAMPAIGN_RANKING, RecipeType::PersonalizedRanking),
    ] {
        assert!(
            registry::register_campaign(
                engine,
                Campaign::new(arn, "demo", recipe_type, items(CATALOG_SIZE))
                    .with_metadata_enabled()
            ),
            "case {arn}: the campaign seam must register the campaign"
        );
    }
    assert!(
        registry::register_campaign(
            engine,
            Campaign::new_actions(CAMPAIGN_ACTIONS, "actions", actions(CATALOG_SIZE))
        ),
        "the campaign seam must register the action campaign"
    );
    emulator
}

/// `count` distinct Items-dataset column names, for `metadataColumns`.
fn column_names(count: usize) -> Vec<String> {
    (0..count).map(|index| format!("COLUMN_{index}")).collect()
}

/// The clause half every refusal in this suite must end with.
fn clause(member: &str, requirement: &str) -> String {
    format!("Value at '{member}' failed to satisfy constraint: {requirement}")
}

/// The framework's requirement sentence for a numeric bound, as a clause states it.
fn at_most(bound: usize) -> String {
    format!("Member must have value less than or equal to {bound}")
}

/// The same sentence for a bound from below.
fn at_least(bound: usize) -> String {
    format!("Member must have value greater than or equal to {bound}")
}

/// One refused request: the member path its clause has to name, the requirement that clause
/// has to state, the error code the channel answers with, and the bytes the request carried
/// at that member — none of which the message may state.
struct Clause {
    case: &'static str,
    route: &'static str,
    body: Value,
    member: &'static str,
    requirement: String,
    code: &'static str,
    submitted: Vec<String>,
}

/// The code the BOUNDARY answers a constraint the model carries with.
const BOUNDARY: &str = "ValidationException";
/// The code this service answers a requirement one of its handlers checked with.
const HANDLER: &str = "InvalidInputException";

/// Every constraint class of this service that a request can break, on both sides of the
/// boundary: the modelled `@range` minimum of `numResults`, the documented maximum of the
/// same member on two operations and under the lower maximum a metadata request gets, the
/// documented `metadataColumns` key, its documented column cap, and a column the resolved
/// Items dataset does not carry.
fn rows() -> Vec<Clause> {
    let past_the_cap = column_names(MAX_METADATA_COLUMNS + 1);
    let far_past_the_cap = column_names(MAX_METADATA_COLUMNS + 3);
    vec![
        Clause {
            case: "numResults below the minimum the model carries",
            route: RECOMMENDATIONS,
            body: json!({ "campaignArn": CAMPAIGN_USER, "userId": "user-1", "numResults": -1 }),
            member: "numResults",
            requirement: at_least(0),
            code: BOUNDARY,
            submitted: vec!["-1".to_string()],
        },
        Clause {
            case: "numResults far below the minimum the model carries, on another operation",
            route: ACTION_RECOMMENDATIONS,
            body: json!({ "campaignArn": CAMPAIGN_ACTIONS, "userId": "user-1", "numResults": -501 }),
            member: "numResults",
            requirement: at_least(0),
            code: BOUNDARY,
            submitted: vec!["-501".to_string()],
        },
        Clause {
            case: "numResults one past the documented maximum",
            route: RECOMMENDATIONS,
            body: json!({
                "campaignArn": CAMPAIGN_USER,
                "userId": "user-1",
                "numResults": MAX_NUM_RESULTS + 1,
            }),
            member: "numResults",
            requirement: at_most(MAX_NUM_RESULTS),
            code: HANDLER,
            submitted: vec![(MAX_NUM_RESULTS + 1).to_string()],
        },
        Clause {
            case: "numResults far past the documented maximum",
            route: RECOMMENDATIONS,
            body: json!({
                "campaignArn": CAMPAIGN_USER,
                "userId": "user-1",
                "numResults": MAX_NUM_RESULTS * 3,
            }),
            member: "numResults",
            requirement: at_most(MAX_NUM_RESULTS),
            code: HANDLER,
            submitted: vec![(MAX_NUM_RESULTS * 3).to_string()],
        },
        Clause {
            case: "numResults past the lower maximum a metadata request gets",
            route: RECOMMENDATIONS,
            body: json!({
                "campaignArn": CAMPAIGN_USER,
                "userId": "user-1",
                "numResults": MAX_NUM_RESULTS_WITH_METADATA + 1,
                "metadataColumns": { METADATA_DATASET_ITEMS: [COLUMN_GENRE] },
            }),
            member: "numResults",
            requirement: at_most(MAX_NUM_RESULTS_WITH_METADATA),
            code: HANDLER,
            submitted: vec![(MAX_NUM_RESULTS_WITH_METADATA + 1).to_string()],
        },
        Clause {
            case: "numResults past the documented maximum of another operation",
            route: ACTION_RECOMMENDATIONS,
            body: json!({
                "campaignArn": CAMPAIGN_ACTIONS,
                "userId": "user-1",
                "numResults": MAX_NUM_ACTION_RESULTS + 1,
            }),
            member: "numResults",
            requirement: at_most(MAX_NUM_ACTION_RESULTS),
            code: HANDLER,
            submitted: vec![(MAX_NUM_ACTION_RESULTS + 1).to_string()],
        },
        Clause {
            case: "a metadataColumns key naming another dataset type",
            route: RECOMMENDATIONS,
            body: json!({
                "campaignArn": CAMPAIGN_USER,
                "userId": "user-1",
                "metadataColumns": { "INTERACTIONS": [COLUMN_GENRE] },
            }),
            member: "metadataColumns",
            requirement: format!("the map key must be {METADATA_DATASET_ITEMS}"),
            code: HANDLER,
            submitted: vec!["INTERACTIONS".to_string()],
        },
        Clause {
            case: "a metadataColumns key that is the documented word in another case",
            route: RECOMMENDATIONS,
            body: json!({
                "campaignArn": CAMPAIGN_USER,
                "userId": "user-1",
                "metadataColumns": { "Items": [COLUMN_GENRE] },
            }),
            member: "metadataColumns",
            requirement: format!("the map key must be {METADATA_DATASET_ITEMS}"),
            code: HANDLER,
            submitted: vec!["Items".to_string()],
        },
        Clause {
            case: "a metadataColumns key naming another dataset type, on another operation",
            route: PERSONALIZE_RANKING,
            body: json!({
                "campaignArn": CAMPAIGN_RANKING,
                "userId": "user-1",
                "inputList": ["item-1"],
                "metadataColumns": { "USERS": [COLUMN_GENRE] },
            }),
            member: "metadataColumns",
            requirement: format!("the map key must be {METADATA_DATASET_ITEMS}"),
            code: HANDLER,
            submitted: vec!["USERS".to_string()],
        },
        Clause {
            case: "one metadataColumns column past the documented cap",
            route: RECOMMENDATIONS,
            body: json!({
                "campaignArn": CAMPAIGN_USER,
                "userId": "user-1",
                "metadataColumns": { METADATA_DATASET_ITEMS: past_the_cap.clone() },
            }),
            member: "metadataColumns",
            requirement: format!("at most {MAX_METADATA_COLUMNS} columns can be provided"),
            code: HANDLER,
            submitted: [
                vec![past_the_cap.len().to_string()],
                past_the_cap.clone(),
            ]
            .concat(),
        },
        Clause {
            case: "several metadataColumns columns past the documented cap, on another operation",
            route: PERSONALIZE_RANKING,
            body: json!({
                "campaignArn": CAMPAIGN_RANKING,
                "userId": "user-1",
                "inputList": ["item-1"],
                "metadataColumns": { METADATA_DATASET_ITEMS: far_past_the_cap.clone() },
            }),
            member: "metadataColumns",
            requirement: format!("at most {MAX_METADATA_COLUMNS} columns can be provided"),
            code: HANDLER,
            submitted: [
                vec![far_past_the_cap.len().to_string()],
                far_past_the_cap.clone(),
            ]
            .concat(),
        },
        Clause {
            case: "a metadataColumns column the resolved Items dataset does not carry",
            route: RECOMMENDATIONS,
            body: json!({
                "campaignArn": CAMPAIGN_USER,
                "userId": "user-1",
                "metadataColumns": { METADATA_DATASET_ITEMS: [COLUMN_NOT_IN_CATALOG] },
            }),
            member: "metadataColumns",
            requirement: "the column is not in the Items dataset".to_string(),
            code: HANDLER,
            submitted: vec![COLUMN_NOT_IN_CATALOG.to_string()],
        },
        Clause {
            case: "a metadataColumns list mixing an admitted column with one the dataset lacks",
            route: RECOMMENDATIONS,
            body: json!({
                "campaignArn": CAMPAIGN_USER,
                "userId": "user-1",
                "metadataColumns": {
                    METADATA_DATASET_ITEMS: [COLUMN_GENRE, OTHER_COLUMN_NOT_IN_CATALOG],
                },
            }),
            member: "metadataColumns",
            requirement: "the column is not in the Items dataset".to_string(),
            code: HANDLER,
            submitted: vec![OTHER_COLUMN_NOT_IN_CATALOG.to_string()],
        },
    ]
}

/// How a clause that QUOTED the value would start, which no refusal of this service states.
const QUOTED_VALUE: &str = "Value '";

#[tokio::test]
async fn every_constraint_clause_names_the_member_and_the_requirement_and_echoes_no_value() {
    let emulator = seeded();

    for row in rows() {
        let refusal = emulator.refusal(row.route, row.body).await;
        assert_eq!(
            (refusal.status, refusal.code.as_str()),
            (400, row.code),
            "case {}: expected 400 {}, got {refusal:?}",
            row.case,
            row.code
        );
        let expected = clause(row.member, &row.requirement);
        assert!(
            refusal.message.ends_with(&expected),
            "case {}: expected a clause {expected:?}, got {:?}",
            row.case,
            refusal.message
        );
        assert!(
            !refusal.message.contains(QUOTED_VALUE),
            "case {}: no clause of this service quotes a value, got {:?}",
            row.case,
            refusal.message
        );
        for submitted in &row.submitted {
            assert!(
                !refusal.message.contains(submitted.as_str()),
                "case {}: the submitted {submitted:?} must never be quoted back, got {:?}",
                row.case,
                refusal.message
            );
        }
    }
}

#[tokio::test]
async fn one_member_is_answered_in_one_dialect_on_both_sides_of_the_boundary() {
    // The same member, under two requirements settled in two places: the `@range` minimum
    // the model carries, which the request's own validation pass answers, and the documented
    // maximum it does not, which the handler answers. Both clauses name that member and
    // state no value, so the only thing that differs between them is the requirement — which
    // is what a client that lifts the clause out of the message reads.
    let emulator = seeded();

    let rows: [(&str, &str, Value, String); 2] = [
        (
            "GetRecommendations",
            RECOMMENDATIONS,
            json!({ "campaignArn": CAMPAIGN_USER, "userId": "user-1" }),
            at_most(MAX_NUM_RESULTS),
        ),
        (
            "GetActionRecommendations",
            ACTION_RECOMMENDATIONS,
            json!({ "campaignArn": CAMPAIGN_ACTIONS, "userId": "user-1" }),
            at_most(MAX_NUM_ACTION_RESULTS),
        ),
    ];

    for (case, route, base, past_the_maximum) in rows {
        let mut messages: Vec<String> = Vec::new();
        for (described, requested, requirement) in [
            ("below the modelled minimum", -1_i64, at_least(0)),
            (
                "past the documented maximum",
                MAX_NUM_RESULTS as i64 * 4,
                past_the_maximum.clone(),
            ),
        ] {
            let mut body = base.clone();
            body["numResults"] = json!(requested);
            let refusal = emulator.refusal(route, body).await;
            let expected = clause("numResults", &requirement);
            assert!(
                refusal.message.ends_with(&expected),
                "case {case} {described}: expected a clause {expected:?}, got {:?}",
                refusal.message
            );
            assert!(
                !refusal.message.contains(&requested.to_string()),
                "case {case} {described}: the submitted {requested} must never be quoted back, \
                 got {:?}",
                refusal.message
            );
            messages.push(refusal.message);
        }
        let template = clause("numResults", "");
        for message in &messages {
            assert!(
                message.contains(&template),
                "case {case}: every clause about this member reads {template:?}, got {message:?}"
            );
        }
    }
}
