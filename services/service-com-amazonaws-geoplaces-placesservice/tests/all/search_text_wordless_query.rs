// SPDX-License-Identifier: CC0-1.0

//! SearchText reads the query member the request SENT, whatever characters it
//! spells.
//!
//! `SearchTextRequest$QueryId` states the group rule the operation enforces —
//! "Exactly one of the following fields must be set: QueryText or QueryId"
//! (smithy_query query="doc" shape="SearchTextRequest" member="QueryId") — and a
//! request carrying a `QueryText` made only of separators satisfies it: that
//! member is set, so the refusal for setting NEITHER cannot apply to it. Such a
//! query names no term, so it matches no record and is answered HTTP 200 with an
//! empty `ResultItems`, exactly as the sibling free-form query operations answer
//! it ([`crate::wordless_query_text`] spans all four).
//!
//! What this suite adds is SearchText's own shape: it is the one free-form query
//! operation that REQUIRES a search area ("Exactly one of the following fields
//! must be set: BiasPosition, Filter.BoundingBox, or Filter.Circle",
//! `SearchTextRequest$BiasPosition`) and the one that can name its query by an id
//! instead. Each test is a TABLE whose rows differ along what the rule
//! generalises over: which separator characters the caller typed, which of the
//! three ways the request named its search area, and — for the group rules —
//! whether a sibling query member accompanies the wordless one.

use serde_json::{json, Value};

// The refusal-envelope assertion and the reason constant this crate's test tree
// already shares, plus the search-area members a row only has to SET.
use crate::catalog_coverage_and_position_resolution::{
    any_circle, assert_refusal, REASON_FIELD_VALIDATION_FAILED,
};
use crate::places_catalog::{assert_success, items, Emulator, WORLD_BOX};
// The separator classes a wordless query can be made of, shared with the suite
// that spans all four free-form query operations.
use crate::wordless_query_text::WORDLESS;

/// SearchText's route (`POST /v2/search-text`, this crate's `OPERATIONS.md`).
const SEARCH_TEXT: &str = "/v2/search-text";

/// Suggest's route: the operation that mints the `QueryId` SearchText resumes.
const SUGGEST: &str = "/v2/suggest";

/// The three ways `SearchTextRequest` lets one request name its search area, one
/// of which it requires: the member names come from
/// `SearchTextRequest$BiasPosition` and `SearchTextFilter`.
fn search_areas() -> Vec<(&'static str, Value)> {
    vec![
        (
            "bias-position",
            json!({"BiasPosition": [-122.3493, 47.6205]}),
        ),
        (
            "filter-bounding-box",
            json!({"Filter": {"BoundingBox": WORLD_BOX}}),
        ),
        ("filter-circle", json!({"Filter": {"Circle": any_circle()}})),
    ]
}

/// `query` written beside the members of `area`, as one SearchText request body.
fn request(query: &Value, area: &Value) -> Value {
    let mut body = area.clone();
    let members = body.as_object_mut().expect("an object request body");
    for (name, value) in query.as_object().expect("an object query") {
        members.insert(name.clone(), value.clone());
    }
    body
}

/// A `QueryId` Suggest minted, for the rows that name the query the other way.
async fn minted_query_id(emulator: &Emulator) -> String {
    let suggested = emulator
        .post_ok("mint", SUGGEST, &json!({"QueryText": "coffee"}))
        .await;
    items(&suggested)
        .iter()
        .filter_map(|item| {
            item.get("Query")
                .and_then(|query| query.get("QueryId"))
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .find(|id| !id.is_empty())
        .unwrap_or_else(|| panic!("case mint: expected Suggest to mint a QueryId, got {suggested}"))
}

/// The `FieldList` a group refusal carries: one entry per member it implicates,
/// each stating the rule the request broke
/// (`ValidationExceptionField$Message`).
fn entries(message: &str, fields: &[&str]) -> Vec<(String, String)> {
    fields
        .iter()
        .map(|name| ((*name).to_string(), message.to_string()))
        .collect()
}

/// A `QueryText` the request SENT is a query the service read: whichever
/// separators it is made of, and whichever of the three search areas accompanies
/// it, SearchText answers HTTP 200 with an empty `ResultItems` — never the
/// refusal for a request that set neither query member.
///
/// Each area form is proved to be a live one in the same loop: a query that DOES
/// name a word, inside the very same area, answers with results. So an empty
/// `ResultItems` beside it says the wordless query matched no record, not that
/// the area or the catalog had nothing to offer.
#[tokio::test]
async fn a_wordless_search_text_query_is_matched_in_every_search_area() {
    let emulator = Emulator::new();
    for (area_name, area) in search_areas() {
        let worded = emulator
            .post_ok(
                &format!("worded-{area_name}"),
                SEARCH_TEXT,
                &request(&json!({"QueryText": "Seattle"}), &area),
            )
            .await;
        assert!(
            !items(&worded).is_empty(),
            "case worded-{area_name}: expected the search area to serve results for a query \
             naming a word, got {:?}",
            items(&worded)
        );

        for (separators, query) in WORDLESS {
            let case = format!("{separators}-{area_name}");
            let call = emulator
                .post(SEARCH_TEXT, &request(&json!({"QueryText": query}), &area))
                .await;
            assert_success(&case, &call);
            assert!(
                items(&call.json()).is_empty(),
                "case {case}: expected no results for a query naming no term, got {:?}",
                items(&call.json())
            );
        }
    }
}

/// Which separator characters a wordless query is made of changes nothing: every
/// one of them is read and matched, so all of them get the same answer as each
/// other within one search area — and that answer is the served one, HTTP 200
/// with no results, not a shared refusal.
#[tokio::test]
async fn every_wordless_search_text_query_gets_the_same_answer() {
    /// The answer a query the service READ and matched against no record gets:
    /// `SearchText` has no modelled error for a query that names no term, and
    /// `SearchTextResultItemList` is `len 0..100`, so an empty list is one.
    const MATCHED_NO_RECORD: (u16, usize) = (200, 0);

    let emulator = Emulator::new();
    for (area_name, area) in search_areas() {
        let mut answers: Vec<(String, u16, usize)> = Vec::new();
        for (separators, query) in WORDLESS {
            let call = emulator
                .post(SEARCH_TEXT, &request(&json!({"QueryText": query}), &area))
                .await;
            answers.push((
                format!("{separators}-{area_name}"),
                call.status,
                items(&call.json()).len(),
            ));
        }
        // Spelled out, so agreement between the rows cannot hold by every one of
        // them being refused alike.
        for (case, status, count) in &answers {
            assert_eq!(
                (*status, *count),
                MATCHED_NO_RECORD,
                "case {case}: expected a wordless query to be matched against no record \
                 ({MATCHED_NO_RECORD:?} as (status, results)), got ({status}, {count})"
            );
        }
        let (first_case, first_status, first_count) = answers[0].clone();
        for (case, status, count) in &answers[1..] {
            assert_eq!(
                (*status, *count),
                (first_status, first_count),
                "case {case}: a wordless query must be answered like every other one \
                 (case {first_case} got status {first_status} with {first_count} results), \
                 got status {status} with {count}"
            );
        }
    }
}

/// The two group rules SearchText enforces over its query members still hold,
/// and both read "set" as "the request sent it":
///
/// * a request that sends NEITHER member is refused on the exclusivity the model
///   states, with both members named — only then has the service read no query;
/// * a wordless `QueryText` sent BESIDE a `QueryId` names the query twice, so it
///   is refused for setting too many, not too few.
#[tokio::test]
async fn the_query_group_rules_count_a_wordless_query_text_as_set() {
    /// The exclusivity `SearchTextRequest$QueryId` states, as this service words
    /// a group rule the request satisfied through none of its members.
    const EXACTLY_ONE: &str =
        "Exactly one of the following fields must be set: 'QueryId', 'QueryText'.";
    /// The same pair, set BOTH ways by one request.
    const ONLY_ONE: &str = "Only one of the following fields may be set: 'QueryId', 'QueryText'.";

    let emulator = Emulator::new();
    let query_id = minted_query_id(&emulator).await;
    for (area_name, area) in search_areas() {
        // Neither member sent: the group rule is the one the request broke, and
        // every member it could have satisfied the rule through is named.
        let call = emulator
            .post(SEARCH_TEXT, &request(&json!({"MaxResults": 5}), &area))
            .await;
        assert_refusal(
            &format!("no-query-member-{area_name}"),
            &call,
            REASON_FIELD_VALIDATION_FAILED,
            EXACTLY_ONE,
            &entries(EXACTLY_ONE, &["QueryId", "QueryText"]),
        );

        for (separators, query) in WORDLESS {
            // Both members sent: the wordless one counts, so the request named
            // its query twice.
            let case = format!("wordless-text-and-id-{separators}-{area_name}");
            let call = emulator
                .post(
                    SEARCH_TEXT,
                    &request(
                        &json!({"QueryText": query, "QueryId": query_id.clone()}),
                        &area,
                    ),
                )
                .await;
            assert_refusal(
                &case,
                &call,
                REASON_FIELD_VALIDATION_FAILED,
                ONLY_ONE,
                &entries(ONLY_ONE, &["QueryText"]),
            );
        }
    }
}
