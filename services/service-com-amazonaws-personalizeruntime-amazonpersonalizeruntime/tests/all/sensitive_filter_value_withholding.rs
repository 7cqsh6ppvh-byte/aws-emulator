// SPDX-License-Identifier: CC0-1.0

//! What a refusal says about the value a request bound a filter expression parameter to.
//!
//! A refusal this service answers names the MEMBER the request got wrong and what that
//! member had to satisfy, and states no byte of the value the request sent — the rule
//! `crate::service` applies to every boundary clause, and the one `refusal_wording.rs`
//! pins for the `filterValues` map value, which the model marks `@sensitive`
//! (`smithy_query(shape="FilterValues")`: its value targets `FilterAttributeValue`,
//! `sensitive: true`). A value quoted into a message is a value in the response body and
//! in every client log of that response.
//!
//! The handler-reachable path over that rule is an ordering comparison (`<`, `<=`, `>`,
//! `>=`) whose `$placeholder` the request binds to a value naming no number: the request
//! is refused, and the refusal identifies the clause by the member, the parameter and the
//! `<Dataset>.<COLUMN> <operator>` it cannot apply — never by the value. The suite drives
//! it as a TABLE: every binding path (all three operations, a promotion's own
//! `filterValues`, both filter kinds, an entity and an interaction dataset, each ordering
//! operator) crossed with every FORM such a value can take (quoted, bare, still
//! JSON-escaped, several comma-separated, carrying a space or a quote character, starting
//! with a number, a not-a-number, the empty delimited value, and one at the shape's
//! `@length` ceiling). Every row must earn the SAME sentence, because the sentence is a
//! function of the clause and the member and not of the value.
//!
//! The boundary of the rule is here too: a literal written into the filter's OWN
//! expression is control-plane text rather than a request member, so the refusal the
//! filter's creation earns still quotes it.

use serde_json::{json, Value};

use service_com_amazonaws_personalizeruntime_amazonpersonalizeruntime::state::{
    self as registry, Action, Campaign, Item, RecipeType,
};

use crate::support::{
    ids, Emulator, ACTION_RECOMMENDATIONS, COLUMN_YEAR, PERSONALIZE_RANKING, RECOMMENDATIONS,
};

/// The `USER_PERSONALIZATION` campaign the `GetRecommendations` rows read.
const CAMPAIGN_ITEMS: &str = "arn:aws:personalize:us-east-1:000000000000:campaign/withhold-items";
/// The `PERSONALIZED_RANKING` campaign the `GetPersonalizedRanking` rows re-rank.
const CAMPAIGN_RANKING: &str =
    "arn:aws:personalize:us-east-1:000000000000:campaign/withhold-ranking";
/// The `PERSONALIZED_ACTIONS` campaign the `GetActionRecommendations` rows read.
const CAMPAIGN_ACTIONS: &str =
    "arn:aws:personalize:us-east-1:000000000000:campaign/withhold-actions";

/// `INCLUDE ItemID WHERE Items.YEAR >= $YEAR`.
const FILTER_FROM_YEAR: &str = "arn:aws:personalize:us-east-1:000000000000:filter/withhold-from";
/// `INCLUDE ItemID WHERE Items.YEAR > $YEAR`.
const FILTER_AFTER_YEAR: &str = "arn:aws:personalize:us-east-1:000000000000:filter/withhold-after";
/// `EXCLUDE ItemID WHERE Items.YEAR < $YEAR`.
const FILTER_BEFORE_YEAR: &str =
    "arn:aws:personalize:us-east-1:000000000000:filter/withhold-before";
/// `INCLUDE ItemID WHERE Items.YEAR <= $YEAR`.
const FILTER_UP_TO_YEAR: &str = "arn:aws:personalize:us-east-1:000000000000:filter/withhold-up-to";
/// `INCLUDE ItemID WHERE Interactions.EVENT_VALUE >= $MINVALUE`.
const FILTER_FROM_EVENT_VALUE: &str =
    "arn:aws:personalize:us-east-1:000000000000:filter/withhold-event-value";
/// `INCLUDE ActionID WHERE Actions.VALUE > $VALUE`.
const FILTER_ABOVE_ACTION_VALUE: &str =
    "arn:aws:personalize:us-east-1:000000000000:filter/withhold-action-value";

/// The numerical Actions column the action rows order.
const COLUMN_ACTION_VALUE: &str = "VALUE";
/// The interaction-dataset column the interaction row orders.
const COLUMN_EVENT_VALUE: &str = "EVENT_VALUE";

/// The user every row personalizes for.
const USER: &str = "user-withhold";

/// How many entries each seeded catalog holds: the smallest set over which an ordering
/// clause selects a known subset.
const CATALOG_SIZE: usize = 3;

/// The `YEAR` the seeded Items catalog's first entry carries; the column counts up by one
/// per entry.
const FIRST_YEAR: i64 = 2000;

/// How far apart two neighbouring actions' `VALUE` columns sit.
const VALUE_STEP: i64 = 5;

/// The `@length` ceiling the model puts on a `filterValues` value
/// (`smithy_query(shape="FilterAttributeValue")`: `length 0..1000`), so the longest row
/// is still a value the request boundary admits and a handler sees.
const MAX_FILTER_VALUE_LENGTH: usize = 1000;

/// The Items catalog these rows filter.
fn catalog() -> Vec<Item> {
    (0..CATALOG_SIZE)
        .map(|index| {
            Item::new(format!("item-{index}"), (CATALOG_SIZE - index) as f64)
                .with_attribute(COLUMN_YEAR, (FIRST_YEAR + index as i64).to_string())
        })
        .collect()
}

/// The Actions catalog the action row filters.
fn action_catalog() -> Vec<Action> {
    (0..CATALOG_SIZE)
        .map(|index| {
            Action::new(
                format!("action-{index}"),
                (CATALOG_SIZE - index) as f64,
            )
            .with_attribute(COLUMN_ACTION_VALUE, (index as i64 * VALUE_STEP).to_string())
        })
        .collect()
}

/// Every id the seeded Items catalog holds, for the ranking rows' `inputList`.
fn every_item() -> Vec<String> {
    catalog().iter().map(|item| item.item_id.clone()).collect()
}

/// An emulator holding the three campaigns and every filter these rows bind.
fn seeded() -> Emulator {
    let emulator = Emulator::new();
    let engine = &*emulator.engine;

    for (arn, recipe_type) in [
        (CAMPAIGN_ITEMS, RecipeType::UserPersonalization),
        (CAMPAIGN_RANKING, RecipeType::PersonalizedRanking),
    ] {
        assert!(
            registry::register_campaign(
                engine,
                Campaign::new(arn, "withhold", recipe_type, catalog()),
            ),
            "case {arn}: the campaign seam must register the campaign"
        );
    }
    assert!(
        registry::register_campaign(
            engine,
            Campaign::new_actions(CAMPAIGN_ACTIONS, "withhold-actions", action_catalog()),
        ),
        "the campaign seam must register the actions campaign"
    );

    for (arn, expression) in [
        (FILTER_FROM_YEAR, "INCLUDE ItemID WHERE Items.YEAR >= $YEAR"),
        (FILTER_AFTER_YEAR, "INCLUDE ItemID WHERE Items.YEAR > $YEAR"),
        (FILTER_BEFORE_YEAR, "EXCLUDE ItemID WHERE Items.YEAR < $YEAR"),
        (FILTER_UP_TO_YEAR, "INCLUDE ItemID WHERE Items.YEAR <= $YEAR"),
        (
            FILTER_FROM_EVENT_VALUE,
            "INCLUDE ItemID WHERE Interactions.EVENT_VALUE >= $MINVALUE",
        ),
        (
            FILTER_ABOVE_ACTION_VALUE,
            "INCLUDE ActionID WHERE Actions.VALUE > $VALUE",
        ),
    ] {
        assert_eq!(
            registry::register_filter(engine, arn, expression),
            Ok(true),
            "case {arn}: the filter seam must accept {expression:?}"
        );
    }
    emulator
}

/// How a request over one route binds a stored filter's parameter: `(filter ARN,
/// parameter name, the raw `filterValues` value)`.
type BodyFor = fn(&str, &str, &str) -> Value;

/// One path by which a caller-supplied value reaches an ordering comparison.
struct Path {
    /// How the row reads in an assertion.
    case: &'static str,
    /// The modelled route the request takes.
    route: &'static str,
    /// The stored filter the request names.
    filter_arn: &'static str,
    /// The parameter the request binds.
    parameter: &'static str,
    /// The dataset the clause reads.
    dataset: &'static str,
    /// The column the clause orders.
    column: &'static str,
    /// The ordering operator the clause carries.
    operator: &'static str,
    /// The request body, built around one `filterValues` value.
    body: BodyFor,
}

/// Every binding path, differing in the operation, the filter kind, the dataset the
/// clause reads, the ordering operator, and whether the filter is the request's own or a
/// promotion's.
fn paths() -> Vec<Path> {
    vec![
        Path {
            case: "GetRecommendations with an INCLUDE filter",
            route: RECOMMENDATIONS,
            filter_arn: FILTER_FROM_YEAR,
            parameter: COLUMN_YEAR,
            dataset: "Items",
            column: COLUMN_YEAR,
            operator: ">=",
            body: |arn, parameter, raw| {
                json!({
                    "campaignArn": CAMPAIGN_ITEMS,
                    "userId": USER,
                    "numResults": CATALOG_SIZE,
                    "filterArn": arn,
                    "filterValues": { parameter: raw },
                })
            },
        },
        Path {
            case: "GetRecommendations with an EXCLUDE filter",
            route: RECOMMENDATIONS,
            filter_arn: FILTER_BEFORE_YEAR,
            parameter: COLUMN_YEAR,
            dataset: "Items",
            column: COLUMN_YEAR,
            operator: "<",
            body: |arn, parameter, raw| {
                json!({
                    "campaignArn": CAMPAIGN_ITEMS,
                    "userId": USER,
                    "numResults": CATALOG_SIZE,
                    "filterArn": arn,
                    "filterValues": { parameter: raw },
                })
            },
        },
        Path {
            case: "GetRecommendations over an interaction dataset",
            route: RECOMMENDATIONS,
            filter_arn: FILTER_FROM_EVENT_VALUE,
            parameter: "MINVALUE",
            dataset: "Interactions",
            column: COLUMN_EVENT_VALUE,
            operator: ">=",
            body: |arn, parameter, raw| {
                json!({
                    "campaignArn": CAMPAIGN_ITEMS,
                    "userId": USER,
                    "numResults": CATALOG_SIZE,
                    "filterArn": arn,
                    "filterValues": { parameter: raw },
                })
            },
        },
        Path {
            case: "GetRecommendations with a promotion's own filterValues",
            route: RECOMMENDATIONS,
            filter_arn: FILTER_AFTER_YEAR,
            parameter: COLUMN_YEAR,
            dataset: "Items",
            column: COLUMN_YEAR,
            operator: ">",
            body: |arn, parameter, raw| {
                json!({
                    "campaignArn": CAMPAIGN_ITEMS,
                    "userId": USER,
                    "numResults": CATALOG_SIZE,
                    "promotions": [{
                        "name": "promo-withhold",
                        "percentPromotedItems": 50,
                        "filterArn": arn,
                        "filterValues": { parameter: raw },
                    }],
                })
            },
        },
        Path {
            case: "GetPersonalizedRanking",
            route: PERSONALIZE_RANKING,
            filter_arn: FILTER_UP_TO_YEAR,
            parameter: COLUMN_YEAR,
            dataset: "Items",
            column: COLUMN_YEAR,
            operator: "<=",
            body: |arn, parameter, raw| {
                json!({
                    "campaignArn": CAMPAIGN_RANKING,
                    "userId": USER,
                    "inputList": every_item(),
                    "filterArn": arn,
                    "filterValues": { parameter: raw },
                })
            },
        },
        Path {
            case: "GetActionRecommendations",
            route: ACTION_RECOMMENDATIONS,
            filter_arn: FILTER_ABOVE_ACTION_VALUE,
            parameter: COLUMN_ACTION_VALUE,
            dataset: "Actions",
            column: COLUMN_ACTION_VALUE,
            operator: ">",
            body: |arn, parameter, raw| {
                json!({
                    "campaignArn": CAMPAIGN_ACTIONS,
                    "userId": USER,
                    "numResults": CATALOG_SIZE,
                    "filterArn": arn,
                    "filterValues": { parameter: raw },
                })
            },
        },
    ]
}

/// One form a `filterValues` value naming no number can take: how the row reads, the raw
/// value the request sends, and the distinctive text of it that must not reach the
/// response.
struct ValueForm {
    case: String,
    raw: String,
    secrets: Vec<String>,
}

impl ValueForm {
    fn new(case: &str, raw: &str, secrets: &[&str]) -> Self {
        Self {
            case: case.to_string(),
            raw: raw.to_string(),
            secrets: secrets.iter().map(|secret| secret.to_string()).collect(),
        }
    }
}

/// Every form such a value can take, including one at the shape's `@length` ceiling.
fn value_forms() -> Vec<ValueForm> {
    let mut forms = vec![
        ValueForm::new("a quoted value", "\"cohort-alpha\"", &["cohort-alpha"]),
        ValueForm::new("an undelimited value", "cohort-beta", &["cohort-beta"]),
        ValueForm::new(
            "a value whose JSON escaping was left in",
            "\\\"cohort-gamma\\\"",
            &["cohort-gamma"],
        ),
        ValueForm::new(
            "several comma-separated values",
            "\"cohort-delta\",\"cohort-epsilon\"",
            &["cohort-delta", "cohort-epsilon"],
        ),
        ValueForm::new(
            "a value carrying a space",
            "\"cohort zeta\"",
            &["cohort zeta"],
        ),
        ValueForm::new(
            "a value carrying a quoting character",
            "\"cohort'eta\"",
            &["cohort'eta"],
        ),
        ValueForm::new(
            "text that only starts with a number",
            "\"2010-cohort-theta\"",
            &["2010-cohort-theta"],
        ),
        ValueForm::new("a not-a-number", "\"nan-cohort-iota\"", &["nan-cohort-iota"]),
        // A delimited empty value is a value the caller wrote, so it binds the parameter
        // — and there is no text in it to leak.
        ValueForm::new("a delimited empty value", "\"\"", &[]),
    ];
    // At the ceiling: the longest value a request can send is still one the refusal
    // withholds.
    let longest = format!(
        "cohort-{}",
        "z".repeat(MAX_FILTER_VALUE_LENGTH - "cohort-".len())
    );
    assert_eq!(
        longest.chars().count(),
        MAX_FILTER_VALUE_LENGTH,
        "the longest row must sit exactly on the modelled ceiling"
    );
    forms.push(ValueForm::new(
        "a value at the modelled length ceiling",
        &longest,
        &[&longest],
    ));
    forms
}

/// The sentence every row earns: the member, the parameter and the clause that cannot
/// apply the value, and no part of the value itself.
fn expected_message(path: &Path) -> String {
    format!(
        "filterValues binds the filter expression parameter ${} to a non-numeric value, which \
         the {}.{} {} comparison cannot apply: {} compares numbers only",
        path.parameter, path.dataset, path.column, path.operator, path.operator
    )
}

#[tokio::test]
async fn a_bound_value_an_ordering_comparison_cannot_apply_is_never_quoted_back() {
    let emulator = seeded();

    for path in paths() {
        let expected = expected_message(&path);
        for form in value_forms() {
            let case = format!("{} binding {}", path.case, form.case);
            let refusal = emulator
                .refusal(path.route, (path.body)(path.filter_arn, path.parameter, &form.raw))
                .await;
            assert_eq!(
                (refusal.status, refusal.code.as_str()),
                (400, "InvalidInputException"),
                "case {case}: a value the comparison cannot apply is invalid input, got {refusal:?}"
            );
            assert_eq!(
                refusal.message, expected,
                "case {case}: expected the refusal to name the member, the parameter and the \
                 clause and to withhold the value, got {:?}",
                refusal.message
            );
            for secret in &form.secrets {
                assert!(
                    !refusal.message.contains(secret.as_str()),
                    "case {case}: a sensitive value must never be quoted back, got {:?}",
                    refusal.message
                );
            }
        }
    }
}

#[tokio::test]
async fn the_withheld_value_is_the_only_thing_missing_from_the_refusal() {
    let emulator = seeded();

    // What the refusal still has to carry for the caller to find the clause: the member
    // it was built from, the parameter that carried the value, the `<Dataset>.<COLUMN>`
    // the clause reads and the operator that cannot apply a non-number.
    for path in paths() {
        let case = path.case;
        let refusal = emulator
            .refusal(
                path.route,
                (path.body)(path.filter_arn, path.parameter, "\"cohort-kappa\""),
            )
            .await;
        for part in [
            "filterValues".to_string(),
            format!("${}", path.parameter),
            format!("{}.{}", path.dataset, path.column),
            path.operator.to_string(),
        ] {
            assert!(
                refusal.message.contains(&part),
                "case {case}: the refusal must still name {part:?}, got {:?}",
                refusal.message
            );
        }
    }
}

#[tokio::test]
async fn a_number_in_the_same_member_still_orders_the_clause() {
    let emulator = seeded();

    // The contrast: withholding the value changed nothing about which values the clause
    // applies, so the same member bound to a number is served and selects the entries the
    // stored catalog says it should.
    let bound = FIRST_YEAR + 1;
    let expected: Vec<String> = catalog()
        .iter()
        .filter(|item| {
            item.attributes
                .get(COLUMN_YEAR)
                .and_then(|held| held.parse::<i64>().ok())
                .is_some_and(|year| year >= bound)
        })
        .map(|item| item.item_id.clone())
        .collect();

    let response = emulator
        .ok(
            RECOMMENDATIONS,
            json!({
                "campaignArn": CAMPAIGN_ITEMS,
                "userId": USER,
                "numResults": CATALOG_SIZE,
                "filterArn": FILTER_FROM_YEAR,
                "filterValues": { COLUMN_YEAR: bound.to_string() },
            }),
        )
        .await;
    let mut served = ids(&response, "itemList", "itemId");
    served.sort();
    let mut expected = expected;
    expected.sort();
    assert_eq!(
        served, expected,
        "case a numeric binding: the clause must keep the entries whose stored YEAR is at \
         least {bound}, got {response}"
    );
}

#[test]
fn a_literal_the_filters_own_expression_carries_is_still_named_where_the_filter_is_created() {
    let emulator = Emulator::new();

    // The boundary of the rule: this text is part of the stored filter resource the
    // control plane wrote, not a member of an inference request, so the refusal its
    // CREATION earns identifies the unapplicable clause by the text it carries.
    let rows = [
        (
            "a quoted literal",
            "INCLUDE ItemID WHERE Items.YEAR >= \"recent\"",
            "recent",
            "Items",
            COLUMN_YEAR,
            ">=",
        ),
        (
            "a bare literal over the Actions dataset",
            "INCLUDE ActionID WHERE Actions.VALUE < lots",
            "lots",
            "Actions",
            COLUMN_ACTION_VALUE,
            "<",
        ),
    ];

    for (case, expression, literal, dataset, column, operator) in rows {
        let arn = format!("arn:aws:personalize:us-east-1:000000000000:filter/withhold-literal-{case}")
            .replace(' ', "-");
        assert_eq!(
            registry::register_filter(&*emulator.engine, &arn, expression),
            Err(format!(
                "filter expression compares the non-numeric value '{literal}', which the \
                 {dataset}.{column} {operator} comparison cannot apply: {operator} compares \
                 numbers only"
            )),
            "case {case}: the filter's own literal must be named where the filter is created"
        );
    }
}
