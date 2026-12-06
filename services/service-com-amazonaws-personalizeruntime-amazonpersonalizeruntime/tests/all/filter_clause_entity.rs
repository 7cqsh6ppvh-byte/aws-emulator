// SPDX-License-Identifier: CC0-1.0

//! The rule this suite pins: **a filter expression's clauses read only the two datasets
//! that describe the entity its own SUBJECT selects** — that entity's own dataset
//! (`Items` for `ItemID`, `Actions` for `ActionID`) or the interaction dataset whose
//! records are that entity's interactions (`Interactions`, `Action_Interactions`) — so an
//! expression whose clause crosses to the other entity's datasets describes nothing the
//! expression selects and is refused where the filter is CREATED, never stored and then
//! refused at inference time.
//!
//! The pairing is the same one the inference plane applies between a stored expression
//! and the entity the operation recommends, and the subject is part of the expression, so
//! it is decidable from the expression alone — like the subject slot, the `$placeholder`
//! name and the ordering-comparison literal, every one of which the parser already
//! refuses at create.
//!
//! The rows span every (subject, clause dataset) combination of the language, both filter
//! kinds, every predicate form the grammar defines, and the POSITION of the crossing
//! clause in a multi-clause expression; the `ItemID` × `Actions` expression the issue
//! cites is one row. The agreeing combinations are asserted to be stored and then applied
//! end to end, so the refusal is not unconditional.

use serde_json::{json, Value};

use service_com_amazonaws_personalizeruntime_amazonpersonalizeruntime::state::{
    self as registry, filter, Campaign, Entity, RecipeType,
};

use crate::support::{
    actions, ids, items, Emulator, ACTION_RECOMMENDATIONS, CHANNELS, COLUMN_GENRE, GENRES,
    PERSONALIZE_RANKING, RECOMMENDATIONS,
};

/// A `USER_PERSONALIZATION` campaign, served by `GetRecommendations`.
const CAMPAIGN_USER: &str = "arn:aws:personalize:us-east-1:000000000000:campaign/clause-user";
/// A `PERSONALIZED_RANKING` campaign, served by `GetPersonalizedRanking`.
const CAMPAIGN_RANKING: &str = "arn:aws:personalize:us-east-1:000000000000:campaign/clause-ranking";
/// A `PERSONALIZED_ACTIONS` campaign, served by `GetActionRecommendations`.
const CAMPAIGN_ACTIONS: &str = "arn:aws:personalize:us-east-1:000000000000:campaign/clause-actions";

/// How many items the seeded Items catalog holds.
const CATALOG_SIZE: usize = 12;
/// How many actions the seeded Actions catalog holds.
const ACTION_CATALOG_SIZE: usize = 6;

/// The filter ARN a row registers under, one per expression.
fn filter_arn(case: usize) -> String {
    format!("arn:aws:personalize:us-east-1:000000000000:filter/clause-{case}")
}

/// A column of `dataset` a clause can read: the entity datasets' own metadata columns
/// (`GENRE` of the seeded Items catalog, `CHANNEL` of the seeded Actions one) and the
/// column both interaction datasets carry for every recorded interaction (`EVENT_TYPE`).
/// Which column a clause names never decides this rule — the DATASET does — so one per
/// dataset is enough.
fn column(dataset: &str) -> &'static str {
    match dataset {
        filter::DATASET_ITEMS => COLUMN_GENRE,
        filter::DATASET_ACTIONS => "CHANNEL",
        _ => "EVENT_TYPE",
    }
}

/// Every predicate form the expression grammar defines, so a row differs from the next
/// by the shape of the comparison as well as by its dataset: a set, a negated set, an
/// equality, an ordering comparison and a `$placeholder` operand.
const PREDICATES: [(&str, &str); 5] = [
    ("a set predicate", "IN (\"a\")"),
    ("a negated set predicate", "NOT IN (\"a\", \"b\")"),
    ("an equality comparison", "= \"a\""),
    ("an ordering comparison", ">= 1"),
    ("a placeholder operand", "IN ($VALUE)"),
];

/// Whether a clause over `dataset` describes the entity an expression selecting
/// `subject` picks from — the expectation side of the rule, read off the entity's own
/// two dataset names.
fn describes(subject: Entity, dataset: &str) -> bool {
    dataset == subject.dataset() || dataset == subject.interaction_dataset()
}

#[test]
fn a_clause_reads_only_the_datasets_that_describe_the_entity_the_subject_selects() {
    let emulator = Emulator::new();
    let engine = &*emulator.engine;
    let mut case = 0usize;

    for subject in [Entity::Items, Entity::Actions] {
        for dataset in filter::CLAUSE_DATASETS {
            for (predicate_case, predicate) in PREDICATES {
                for kind in ["INCLUDE", "EXCLUDE"] {
                    case += 1;
                    let arn = filter_arn(case);
                    let expression = format!(
                        "{kind} {} WHERE {dataset}.{} {predicate}",
                        subject.subject(),
                        column(dataset)
                    );
                    let case = format!("{expression:?} ({predicate_case})");
                    let outcome = registry::register_filter(engine, &arn, expression.clone());

                    if describes(subject, dataset) {
                        assert_eq!(
                            outcome,
                            Ok(true),
                            "case {case}: the {dataset} dataset describes the {} this \
                             expression selects, so the filter must be stored",
                            subject.subject()
                        );
                        let stored = registry::stored_filter(engine, &arn).unwrap_or_else(|| {
                            panic!("case {case}: the accepted filter must be stored")
                        });
                        assert_eq!(
                            stored.parsed.subject,
                            subject,
                            "case {case}: expected the stored expression to select {:?}, got {:?}",
                            subject,
                            stored.parsed.subject
                        );
                        let datasets: Vec<&str> = stored
                            .parsed
                            .clauses
                            .iter()
                            .map(|(_, clause)| clause.dataset.as_str())
                            .collect();
                        assert_eq!(
                            datasets,
                            vec![dataset],
                            "case {case}: expected the stored clause to read {dataset}, got \
                             {datasets:?}"
                        );
                        continue;
                    }

                    let message = match &outcome {
                        Err(message) => message.clone(),
                        Ok(_) => panic!(
                            "case {case}: the {dataset} dataset describes neither the {} this \
                             expression selects nor its interactions, so the create must be \
                             refused, got {outcome:?}",
                            subject.subject()
                        ),
                    };
                    for named in [
                        dataset,
                        subject.subject(),
                        subject.dataset(),
                        subject.interaction_dataset(),
                    ] {
                        assert!(
                            message.contains(named),
                            "case {case}: expected the refusal to name {named}, got {message:?}"
                        );
                    }
                    assert!(
                        registry::stored_filter(engine, &arn).is_none(),
                        "case {case}: a refused expression must store no filter"
                    );
                }
            }
        }
    }
}

#[test]
fn the_crossing_is_refused_whichever_clause_of_the_expression_carries_it() {
    let emulator = Emulator::new();
    let engine = &*emulator.engine;

    // Multi-clause expressions: the rule holds per clause, so the crossing is placed
    // first, last and in the middle, under both combinators and both subjects.
    let refused: [(&str, &str); 6] = [
        (
            "the crossing in the second clause, joined by AND",
            "INCLUDE ItemID WHERE Items.GENRE IN (\"Comedy\") AND Actions.CHANNEL IN (\"App\")",
        ),
        (
            "the crossing in the first clause, joined by AND",
            "INCLUDE ItemID WHERE Actions.CHANNEL IN (\"App\") AND Items.GENRE IN (\"Comedy\")",
        ),
        (
            "the crossing in the second clause, joined by OR",
            "EXCLUDE ActionID WHERE Actions.CHANNEL IN (\"App\") OR Items.GENRE IN (\"Comedy\")",
        ),
        (
            "the crossing in the middle of three clauses",
            "EXCLUDE ItemID WHERE Items.GENRE IN (\"Comedy\") AND Action_Interactions.EVENT_TYPE \
             IN (\"Taken\") OR Interactions.EVENT_TYPE IN (\"purchase\")",
        ),
        (
            "the crossing in the last of three clauses",
            "INCLUDE ActionID WHERE Actions.CHANNEL IN (\"App\") AND \
             Action_Interactions.EVENT_TYPE IN (\"Taken\") AND Interactions.EVENT_TYPE IN \
             (\"purchase\")",
        ),
        (
            "an interaction dataset crossing on its own",
            "EXCLUDE ActionID WHERE Interactions.EVENT_TYPE IN (\"purchase\")",
        ),
    ];

    for (index, (case, expression)) in refused.iter().enumerate() {
        let arn = filter_arn(1000 + index);
        let outcome = registry::register_filter(engine, &arn, *expression);
        assert!(
            outcome.is_err(),
            "case {case}: {expression:?} carries a clause over a dataset describing the other \
             entity, so the create must be refused, got {outcome:?}"
        );
        assert!(
            registry::stored_filter(engine, &arn).is_none(),
            "case {case}: a refused expression must store no filter"
        );
    }

    // The control: every clause over the subject's own two datasets, in one expression.
    let accepted: [(&str, &str); 2] = [
        (
            "both Items datasets in one expression",
            "EXCLUDE ItemID WHERE Items.GENRE IN (\"Comedy\") AND Interactions.EVENT_TYPE IN \
             (\"purchase\")",
        ),
        (
            "both Actions datasets in one expression",
            "INCLUDE ActionID WHERE Actions.CHANNEL IN (\"App\") OR \
             Action_Interactions.EVENT_TYPE IN (\"Taken\")",
        ),
    ];

    for (index, (case, expression)) in accepted.iter().enumerate() {
        let arn = filter_arn(2000 + index);
        assert_eq!(
            registry::register_filter(engine, &arn, *expression),
            Ok(true),
            "case {case}: every clause of {expression:?} describes what it selects, so the \
             filter must be stored"
        );
        let stored = registry::stored_filter(engine, &arn)
            .unwrap_or_else(|| panic!("case {case}: the accepted filter must be stored"));
        assert_eq!(
            stored.parsed.clauses.len(),
            2,
            "case {case}: expected both clauses to be stored, got {:?}",
            stored.parsed.clauses
        );
    }
}

#[test]
fn a_dataset_the_language_does_not_define_is_still_refused_naming_every_one_it_does() {
    let emulator = Emulator::new();
    let engine = &*emulator.engine;

    // A word in the dataset slot that names none of the four datasets a clause may read
    // earns its own refusal, which names all four: the subject's pairing never shadows
    // it. The rows vary the FORM of that word — another Personalize dataset type, a
    // lowercase spelling of a dataset the language does define, and a word of its own.
    let refused: [(&str, &str); 4] = [
        (
            "another dataset type of the group",
            "INCLUDE ItemID WHERE Users.AGE IN (\"30\")",
        ),
        (
            "a lowercase spelling of the subject's own dataset",
            "INCLUDE ItemID WHERE items.GENRE IN (\"Comedy\")",
        ),
        (
            "a lowercase spelling of the interaction dataset",
            "EXCLUDE ActionID WHERE action_interactions.EVENT_TYPE IN (\"Taken\")",
        ),
        (
            "a word the language does not define",
            "EXCLUDE ActionID WHERE Nonsense.COLUMN IN (\"a\")",
        ),
    ];

    for (index, (case, expression)) in refused.iter().enumerate() {
        let arn = filter_arn(3000 + index);
        let outcome = registry::register_filter(engine, &arn, *expression);
        let message = match &outcome {
            Err(message) => message.clone(),
            Ok(_) => panic!("case {case}: {expression:?} must be refused, got {outcome:?}"),
        };
        for dataset in filter::CLAUSE_DATASETS {
            assert!(
                message.contains(dataset),
                "case {case}: expected the refusal to name the {dataset} dataset, got {message:?}"
            );
        }
        assert!(
            registry::stored_filter(engine, &arn).is_none(),
            "case {case}: a refused expression must store no filter"
        );
    }
}

/// An emulator holding one campaign per operation under test.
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
                Campaign::new(arn, "clause", recipe_type, items(CATALOG_SIZE))
            ),
            "case {arn}: the campaign seam must register the campaign"
        );
    }
    assert!(
        registry::register_campaign(
            engine,
            Campaign::new_actions(CAMPAIGN_ACTIONS, "clause-actions", actions(ACTION_CATALOG_SIZE))
        ),
        "the campaign seam must register the action campaign"
    );
    emulator
}

#[tokio::test]
async fn a_stored_expression_is_one_the_operation_its_subject_names_applies() {
    let emulator = seeded();
    let engine = &*emulator.engine;

    // One row per operation that takes a `filterArn`: the expression reads the subject's
    // own entity dataset, so storing it and then applying it over the wire is the
    // round trip the create-time check guarantees.
    let rows: [(&str, &str, &str, &str, &str, Value); 3] = [
        (
            "GetRecommendations over an Items filter",
            RECOMMENDATIONS,
            "INCLUDE ItemID WHERE Items.GENRE IN (\"Comedy\")",
            "itemList",
            "itemId",
            json!({ "campaignArn": CAMPAIGN_USER, "userId": "user-1", "numResults": CATALOG_SIZE }),
        ),
        (
            "GetPersonalizedRanking over an Items filter",
            PERSONALIZE_RANKING,
            "EXCLUDE ItemID WHERE Items.GENRE IN (\"Comedy\")",
            "personalizedRanking",
            "itemId",
            json!({
                "campaignArn": CAMPAIGN_RANKING,
                "userId": "user-1",
                "inputList": ["item-0", "item-1", "item-2", "item-3"],
            }),
        ),
        (
            "GetActionRecommendations over an Actions filter",
            ACTION_RECOMMENDATIONS,
            "INCLUDE ActionID WHERE Actions.CHANNEL IN (\"App\")",
            "actionList",
            "actionId",
            json!({
                "campaignArn": CAMPAIGN_ACTIONS,
                "userId": "user-1",
                "numResults": ACTION_CATALOG_SIZE,
            }),
        ),
    ];

    for (index, (case, route, expression, list_member, id_member, body)) in
        rows.into_iter().enumerate()
    {
        let arn = filter_arn(4000 + index);
        assert_eq!(
            registry::register_filter(engine, &arn, expression),
            Ok(true),
            "case {case}: {expression:?} must be stored"
        );
        let mut body = body;
        body["filterArn"] = json!(arn);
        let response = emulator.ok(route, body).await;
        let returned = ids(&response, list_member, id_member);
        assert!(
            !returned.is_empty(),
            "case {case}: the stored filter keeps some of the catalog, got {returned:?}"
        );

        // The clause selects on the entity's own column, so what came back is what the
        // expression keeps: the first `GENRES` / `CHANNELS` entry for an INCLUDE
        // expression, and none of it for the EXCLUDE one.
        let include = expression.starts_with("INCLUDE");
        for id in &returned {
            let matches = match route {
                ACTION_RECOMMENDATIONS => actions(ACTION_CATALOG_SIZE)
                    .iter()
                    .any(|action| {
                        &action.action_id == id
                            && action.attributes.get("CHANNEL").map(String::as_str)
                                == Some(CHANNELS[0])
                    }),
                _ => items(CATALOG_SIZE).iter().any(|item| {
                    &item.item_id == id
                        && item.attributes.get(COLUMN_GENRE).map(String::as_str) == Some(GENRES[0])
                }),
            };
            assert_eq!(
                matches, include,
                "case {case}: {id} is not an entry this expression keeps, got {returned:?}"
            );
        }
    }
}

#[tokio::test]
async fn a_crossed_expression_leaves_no_filter_for_an_inference_request_to_name() {
    let emulator = seeded();
    let engine = &*emulator.engine;

    // The expression the issue cites, and its mirror: refused at create, so the ARN
    // names no resource and an inference request naming it is answered the way one
    // naming a filter that was never created is.
    let rows: [(&str, &str, &str, Value); 2] = [
        (
            "an Items expression reading the Actions dataset",
            "INCLUDE ItemID WHERE Actions.CHANNEL IN (\"App\")",
            RECOMMENDATIONS,
            json!({ "campaignArn": CAMPAIGN_USER, "userId": "user-1" }),
        ),
        (
            "an Actions expression reading the Items dataset",
            "EXCLUDE ActionID WHERE Items.GENRE IN (\"Comedy\")",
            ACTION_RECOMMENDATIONS,
            json!({ "campaignArn": CAMPAIGN_ACTIONS, "userId": "user-1" }),
        ),
    ];

    for (index, (case, expression, route, body)) in rows.into_iter().enumerate() {
        let arn = filter_arn(5000 + index);
        let outcome = registry::register_filter(engine, &arn, expression);
        assert!(
            outcome.is_err(),
            "case {case}: {expression:?} must be refused where the filter is created, got \
             {outcome:?}"
        );

        let mut body = body;
        body["filterArn"] = json!(arn);
        let refusal = emulator.refusal(route, body).await;
        let expected = format!("{arn} does not exist or is not active yet.");
        assert_eq!(
            (refusal.status, refusal.code.as_str()),
            (400, "InvalidInputException"),
            "case {case}: expected 400 InvalidInputException, got {refusal:?}"
        );
        assert_eq!(
            refusal.message, expected,
            "case {case}: expected {expected:?}, got {:?}",
            refusal.message
        );
    }
}
