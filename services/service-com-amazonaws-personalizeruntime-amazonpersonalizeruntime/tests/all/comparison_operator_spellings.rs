// SPDX-License-Identifier: CC0-1.0

//! WHICH operator spellings a filter expression's comparison slot admits.
//!
//! The rule this suite pins: the comparison slot of a predicate admits exactly the
//! operator spellings the filter-expression grammar defines — `=`, `<>`, `<`, `<=`, `>`
//! and `>=` — so every other run of comparison characters is a malformed expression,
//! refused where the filter is CREATED and never stored as a clause whose operator the
//! language does not define. Two consequences are asserted end to end: each defined
//! spelling filters a ranking by the comparison it names, and an expression writing an
//! undefined spelling registers no filter at all, so no request can name it.
//!
//! The rows span the whole class rather than one expression: every defined spelling, over
//! a numerical and a categorical column, under both filter kinds and both entities; and,
//! for the undefined side, runs that double a defined character, reverse one, extend one,
//! and spell the two comparisons as another language writes them, each put in four
//! expression shapes.

use serde_json::json;

use service_com_amazonaws_personalizeruntime_amazonpersonalizeruntime::state::{
    self as registry, filter::Comparison, filter::Predicate, Campaign, Item, RecipeType,
};

use crate::support::{ids, Emulator, COLUMN_GENRE, COLUMN_YEAR, GENRES, PERSONALIZE_RANKING};

/// The `PERSONALIZED_RANKING` campaign the end-to-end rows re-rank.
const CAMPAIGN_RANKING: &str =
    "arn:aws:personalize:us-east-1:000000000000:campaign/operator-spellings";

/// How many entries the seeded Items catalog holds.
const CATALOG_SIZE: usize = 12;

/// The `YEAR` the seeded catalog's first entry carries; the column counts up by one per
/// entry, so each entry carries a distinct year and every comparison against a year
/// inside the range selects a known subset.
const FIRST_YEAR: i64 = 2000;

/// The year the comparison rows compare against: inside the seeded range, and neither
/// end of it, so every one of the six comparisons keeps some entries and drops others.
const PIVOT_YEAR: i64 = FIRST_YEAR + 5;

/// Every comparison operator the filter-expression grammar defines, each with the
/// comparison it names.
///
/// Source: the `predicate` production of the grammar Amazon Personalize documents for
/// "Filtering recommendations and user segments", which this crate's filter module states
/// verbatim — `("=" | "<>" | "<" | "<=" | ">" | ">=") value`.
const DEFINED: [(&str, Comparison); 6] = [
    ("=", Comparison::Equal),
    ("<>", Comparison::NotEqual),
    ("<", Comparison::Less),
    ("<=", Comparison::LessOrEqual),
    (">", Comparison::Greater),
    (">=", Comparison::GreaterOrEqual),
];

/// Runs of comparison characters the grammar defines no operator for: each is a spelling
/// a caller might reach for, and none is one of [`DEFINED`].
const UNDEFINED: [(&str, &str); 13] = [
    ("the C-style equality spelling", "=="),
    ("the C-style inequality spelling", "!="),
    ("that inequality spelling reversed", "=!"),
    ("a bang on its own", "!"),
    ("a doubled bang", "!!"),
    ("a doubled less-than", "<<"),
    ("a doubled greater-than", ">>"),
    ("the characters of <= swapped", "=<"),
    ("the characters of >= swapped", "=>"),
    ("the characters of <> swapped", "><"),
    ("a three-character run", "<=>"),
    ("a defined operator with a trailing equals", ">=="),
    ("a bang before an ordering character", "!<"),
];

/// The Items catalog these rows filter. `base_score` falls with the index, so the stored
/// popularity order is known to the test, and `YEAR` counts up so each entry is distinct.
fn catalog() -> Vec<Item> {
    (0..CATALOG_SIZE)
        .map(|index| {
            Item::new(format!("item-{index}"), (CATALOG_SIZE - index) as f64)
                .with_attribute(COLUMN_GENRE, GENRES[index % GENRES.len()])
                .with_attribute(COLUMN_YEAR, (FIRST_YEAR + index as i64).to_string())
        })
        .collect()
}

/// Every id the seeded catalog holds, which is the `inputList` every ranking row sends.
fn every_item() -> Vec<String> {
    catalog().iter().map(|item| item.item_id.clone()).collect()
}

/// The stored `YEAR` of one entry, as the number a clause over it compares.
fn year(item: &Item) -> i64 {
    item.attributes
        .get(COLUMN_YEAR)
        .and_then(|held| held.parse().ok())
        .unwrap_or_default()
}

/// Whether `left <op> right` holds — what the test computes the expected set with,
/// independently of the evaluator.
fn holds(op: Comparison, left: i64, right: i64) -> bool {
    match op {
        Comparison::Equal => left == right,
        Comparison::NotEqual => left != right,
        Comparison::Less => left < right,
        Comparison::LessOrEqual => left <= right,
        Comparison::Greater => left > right,
        Comparison::GreaterOrEqual => left >= right,
    }
}

/// A filter ARN naming `name`, in the account and Region these suites address.
fn filter_arn(name: &str) -> String {
    format!("arn:aws:personalize:us-east-1:000000000000:filter/{name}")
}

/// The comparison the ONE clause of the filter stored under `arn` carries.
fn stored_comparison(emulator: &Emulator, arn: &str, case: &str) -> Comparison {
    let stored = registry::stored_filter(&*emulator.engine, arn)
        .unwrap_or_else(|| panic!("case {case}: the accepted filter must be stored"));
    let clauses = &stored.parsed.clauses;
    assert_eq!(
        clauses.len(),
        1,
        "case {case}: expected one stored clause, got {} in {clauses:?}",
        clauses.len()
    );
    match &clauses[0].1.predicate {
        Predicate::Compare { op, .. } => *op,
        other => panic!("case {case}: expected a comparison predicate, got {other:?}"),
    }
}

#[test]
fn the_comparison_slot_admits_exactly_the_spellings_the_grammar_defines() {
    let emulator = Emulator::new();
    let engine = &*emulator.engine;

    // Every defined spelling is accepted and stored as the comparison it names. The rows
    // vary the filter kind, the entity the expression selects, the dataset and the form of
    // the operand, so what they share is the operator slot.
    for (index, (spelling, expected)) in DEFINED.iter().enumerate() {
        let kind = if index % 2 == 0 { "INCLUDE" } else { "EXCLUDE" };
        let rows = [
            (
                format!("{kind} ItemID over a numerical column, {spelling}"),
                format!("{kind} ItemID WHERE Items.{COLUMN_YEAR} {spelling} {PIVOT_YEAR}"),
            ),
            (
                format!("{kind} ActionID over a numerical column, {spelling}"),
                format!("{kind} ActionID WHERE Actions.VALUE {spelling} 5"),
            ),
            (
                format!("{kind} ItemID against a parameter, {spelling}"),
                format!("{kind} ItemID WHERE Items.{COLUMN_YEAR} {spelling} $YEAR"),
            ),
        ];
        for (row, (case, expression)) in rows.into_iter().enumerate() {
            let arn = filter_arn(&format!("defined-{index}-{row}"));
            assert_eq!(
                registry::register_filter(engine, &arn, expression.clone()),
                Ok(true),
                "case {case}: {expression:?} writes an operator the grammar defines, so it \
                 must be accepted"
            );
            let stored = stored_comparison(&emulator, &arn, &case);
            assert_eq!(
                stored, *expected,
                "case {case}: expected the stored clause to carry {expected:?}, got {stored:?}"
            );
        }
    }

    // The two EQUALITY spellings are defined over a categorical column too, where no
    // ordering operator is.
    for (row, (spelling, expected)) in [("=", Comparison::Equal), ("<>", Comparison::NotEqual)]
        .into_iter()
        .enumerate()
    {
        let case = format!("a categorical column compared with {spelling}");
        let expression = format!(
            "INCLUDE ItemID WHERE Items.{COLUMN_GENRE} {spelling} \"{}\"",
            GENRES[0]
        );
        let arn = filter_arn(&format!("categorical-{row}"));
        assert_eq!(
            registry::register_filter(engine, &arn, expression.clone()),
            Ok(true),
            "case {case}: {expression:?} must be accepted"
        );
        let stored = stored_comparison(&emulator, &arn, &case);
        assert_eq!(
            stored, expected,
            "case {case}: expected the stored clause to carry {expected:?}, got {stored:?}"
        );
    }

    // Every other run of comparison characters is an operator this language does not
    // define, so the expression is refused where the filter is created and nothing is
    // stored. Each run is put in four expression shapes: either filter kind, either
    // entity, and as the operator of a SECOND clause beside a well-formed first one.
    for (index, (name, run)) in UNDEFINED.iter().enumerate() {
        assert!(
            !DEFINED.iter().any(|(spelling, _)| spelling == run),
            "case {name}: {run:?} must not be one of the spellings the grammar defines"
        );
        let shapes = [
            (
                "an INCLUDE expression over a numerical column",
                format!("INCLUDE ItemID WHERE Items.{COLUMN_YEAR} {run} {PIVOT_YEAR}"),
            ),
            (
                "an EXCLUDE expression over a categorical column",
                format!(
                    "EXCLUDE ItemID WHERE Items.{COLUMN_GENRE} {run} \"{}\"",
                    GENRES[0]
                ),
            ),
            (
                "an Actions expression",
                format!("INCLUDE ActionID WHERE Actions.CHANNEL {run} \"App\""),
            ),
            (
                "the operator of a second clause",
                format!(
                    "INCLUDE ItemID WHERE Items.{COLUMN_GENRE} = \"{}\" AND \
                     Items.{COLUMN_YEAR} {run} {PIVOT_YEAR}",
                    GENRES[0]
                ),
            ),
        ];
        for (row, (shape, expression)) in shapes.into_iter().enumerate() {
            let case = format!("{name} ({run:?}) as {shape}");
            let arn = filter_arn(&format!("undefined-{index}-{row}"));
            let outcome = registry::register_filter(engine, &arn, expression.clone());
            let message = match &outcome {
                Err(message) => message.clone(),
                Ok(_) => panic!(
                    "case {case}: {expression:?} writes an operator the grammar does not \
                     define, so it must be refused, got {outcome:?}"
                ),
            };
            assert!(
                message.contains(&format!("'{run}'")),
                "case {case}: expected the refusal to name the operator as written, got \
                 {message:?}"
            );
            assert!(
                registry::stored_filter(engine, &arn).is_none(),
                "case {case}: a refused expression must store no filter"
            );
        }
    }
}

#[tokio::test]
async fn a_ranking_is_filtered_by_each_defined_operator_and_an_undefined_one_names_no_filter() {
    let emulator = Emulator::new();
    let engine = &*emulator.engine;
    assert!(
        registry::register_campaign(
            engine,
            Campaign::new(
                CAMPAIGN_RANKING,
                "operator-spellings",
                RecipeType::PersonalizedRanking,
                catalog(),
            ),
        ),
        "the campaign seam must register the campaign"
    );

    // Each defined spelling, applied to a ranking over the WHOLE catalog: the reported
    // set is exactly the set the same comparison keeps, computed from the seeded entries.
    for (index, (spelling, op)) in DEFINED.iter().enumerate() {
        let case = format!("a ranking filtered by {spelling}");
        let arn = filter_arn(&format!("ranking-{index}"));
        let expression = format!("INCLUDE ItemID WHERE Items.{COLUMN_YEAR} {spelling} {PIVOT_YEAR}");
        assert_eq!(
            registry::register_filter(engine, &arn, expression.clone()),
            Ok(true),
            "case {case}: the filter seam must accept {expression:?}"
        );

        let response = emulator
            .ok(
                PERSONALIZE_RANKING,
                json!({
                    "campaignArn": CAMPAIGN_RANKING,
                    "userId": "user-operators",
                    "inputList": every_item(),
                    "filterArn": arn,
                }),
            )
            .await;

        let mut reported = ids(&response, "personalizedRanking", "itemId");
        reported.sort();
        let mut expected: Vec<String> = catalog()
            .iter()
            .filter(|item| holds(*op, year(item), PIVOT_YEAR))
            .map(|item| item.item_id.clone())
            .collect();
        expected.sort();
        assert!(
            !expected.is_empty() && expected.len() < CATALOG_SIZE,
            "case {case}: the comparison must keep some entries and drop others, got \
             {expected:?}"
        );
        assert_eq!(
            reported, expected,
            "case {case}: expected the entries {spelling} keeps, got {reported:?}"
        );
    }

    // An undefined spelling registers no filter, so the ARN a caller would have named
    // resolves to nothing: the request is refused rather than served as if some operator
    // the grammar does define had been written.
    for (index, (name, run)) in UNDEFINED.iter().enumerate() {
        let case = format!("a ranking naming a filter written with {name} ({run:?})");
        let arn = filter_arn(&format!("unregistered-{index}"));
        let expression = format!("INCLUDE ItemID WHERE Items.{COLUMN_YEAR} {run} {PIVOT_YEAR}");
        let outcome = registry::register_filter(engine, &arn, expression.clone());
        assert!(
            outcome.is_err(),
            "case {case}: {expression:?} must be refused, got {outcome:?}"
        );

        let refusal = emulator
            .refusal(
                PERSONALIZE_RANKING,
                json!({
                    "campaignArn": CAMPAIGN_RANKING,
                    "userId": "user-operators",
                    "inputList": every_item(),
                    "filterArn": arn,
                }),
            )
            .await;
        assert_eq!(
            (refusal.status, refusal.code.as_str()),
            (400, "InvalidInputException"),
            "case {case}: expected 400 InvalidInputException, got {refusal:?}"
        );
        let expected = format!("{arn} does not exist or is not active yet.");
        assert_eq!(
            refusal.message, expected,
            "case {case}: expected {expected:?}, got {:?}",
            refusal.message
        );
    }
}
