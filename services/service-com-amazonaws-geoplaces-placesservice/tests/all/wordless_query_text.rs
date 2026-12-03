// SPDX-License-Identifier: CC0-1.0

//! Whether a query member was SUPPLIED, as against what its value spells.
//!
//! A member the request sent is a value the service read, whatever characters it
//! carries: a query made only of separators satisfies its modelled `@length` and
//! so is matched — against no record, because it names no term — rather than
//! reported as an input that is missing. Only a request that sends no query member
//! at all is refused on the group rule that one of them had to be set.
//!
//! Each test is a TABLE whose rows differ along what the rule generalises over:
//! which separator characters the caller typed (spaces, tabs, newlines,
//! punctuation, a mix), which operation read them, how the member is modelled
//! (`@required` on Autocomplete and Suggest, optional on Geocode and SearchText),
//! whether a sibling query member accompanies it, and whether the wordless value
//! sits in the free-form text or in a structured address component.

use serde_json::{json, Value};

use crate::places_catalog::{assert_success, items, text, Call, Emulator};

const GEOCODE: &str = "/v2/geocode";
const SEARCH_TEXT: &str = "/v2/search-text";
const AUTOCOMPLETE: &str = "/v2/autocomplete";
const SUGGEST: &str = "/v2/suggest";

/// The error code every refusal this service serves carries (`ValidationException`,
/// `@httpError 400`).
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// `ValidationExceptionReason$MISSING` — "The required input is missing"
/// (smithy_query shape=ValidationExceptionReason).
const REASON_MISSING: &str = "Missing";

/// Values that satisfy the modelled `@length` of a query member (`1..200` on
/// Geocode, SearchText, Autocomplete and Suggest alike) while spelling no word at
/// all: the separator classes a caller can type.
const WORDLESS: [(&str, &str); 6] = [
    ("spaces", "   "),
    ("single-space", " "),
    ("tab-and-newline", "\t\n"),
    ("period", "."),
    ("comma-and-dash", ", -"),
    ("spaces-around-punctuation", "  ,  "),
];

/// `ValidationException$FieldList` as `(name, message)` pairs, in the order the
/// response serves them (bound to the JSON member `fieldList`).
fn field_names(call: &Call) -> Vec<String> {
    call.json()
        .get("fieldList")
        .and_then(Value::as_array)
        .map(|fields| fields.iter().map(|field| text(field, "name")).collect())
        .unwrap_or_default()
}

/// Assert the modelled refusal, naming the reason and the fields it points at.
fn assert_refused(case: &str, call: &Call, reason: &str, fields: &[&str]) {
    assert_eq!(
        call.status,
        400,
        "case {case}: expected HTTP 400, got {} with {}",
        call.status,
        String::from_utf8_lossy(&call.body)
    );
    assert_eq!(
        call.error_code(),
        VALIDATION_EXCEPTION,
        "case {case}: expected the modelled ValidationException, got {:?}",
        call.error_code()
    );
    assert_eq!(
        text(&call.json(), "reason"),
        reason,
        "case {case}: expected the reason {reason:?}, got {:?}",
        text(&call.json(), "reason")
    );
    assert_eq!(
        field_names(call),
        fields.iter().map(|f| f.to_string()).collect::<Vec<_>>(),
        "case {case}: expected the field list {fields:?}, got {:?}",
        field_names(call)
    );
}

/// A `QueryText` the request SENT is never reported as an input that is missing:
/// one that spells no word matches no record, so the query is answered with an
/// empty `ResultItems`.
///
/// The rows span the separator class typed and the operation that read it —
/// including the two operations where the member is `@required`, which already
/// answer this way, so the same input gets the same answer whichever of the four
/// free-form query operations reads it.
#[tokio::test]
async fn a_query_text_that_spells_no_word_matches_no_record() {
    let emulator = Emulator::new();
    for (separators, query) in WORDLESS {
        for path in [GEOCODE, SEARCH_TEXT, AUTOCOMPLETE, SUGGEST] {
            let case = format!("{separators}{path}");
            let body = emulator
                .post_ok(&case, path, &json!({"QueryText": query}))
                .await;
            assert!(
                items(&body).is_empty(),
                "case {case}: expected no results for a query naming no term, got {:?}",
                items(&body)
            );
        }
    }
}

/// Which separator characters a wordless query is made of changes nothing about
/// the answer: every one of them is a value the service read and matched, so they
/// all get the same status and the same (empty) result list — whether the query
/// stands alone or is accompanied by a sibling member.
#[tokio::test]
async fn every_wordless_query_gets_the_same_answer() {
    let emulator = Emulator::new();
    // A structured component that DOES name a place, so the accompanying-member
    // rows differ from the standalone ones only in the wordless text beside it.
    let with_components = json!({"QueryComponents": {"Locality": "Seattle"}});
    for (label, extra) in [("alone", json!({})), ("with-components", with_components)] {
        let mut answers: Vec<(String, u16, usize)> = Vec::new();
        for (separators, query) in WORDLESS {
            let case = format!("geocode-{label}-{separators}");
            let mut body = extra.clone();
            body["QueryText"] = json!(query);
            let call = emulator.post(GEOCODE, &body).await;
            let count = items(&call.json()).len();
            answers.push((case, call.status, count));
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

/// A wordless value in a STRUCTURED component is supplied too: the request is
/// answered, not refused, and the component names no text for its address level to
/// match, so nothing matches — while the same component naming a place still
/// resolves it, read back through GetPlace.
#[tokio::test]
async fn a_wordless_address_component_is_supplied_and_matches_no_record() {
    let emulator = Emulator::new();
    for (case, components) in [
        ("blank-locality", json!({"Locality": "   "})),
        ("blank-country", json!({"Country": " "})),
        ("punctuation-street", json!({"Street": "."})),
        (
            "blank-locality-and-blank-region",
            json!({"Locality": " ", "Region": "\t"}),
        ),
    ] {
        let body = emulator
            .post_ok(case, GEOCODE, &json!({"QueryComponents": components}))
            .await;
        assert!(
            items(&body).is_empty(),
            "case {case}: expected no results for components naming no text, got {:?}",
            items(&body)
        );
    }

    // The same structured query naming a place resolves it, and the handle it
    // hands out resolves in GetPlace.
    let body = emulator
        .post_ok(
            "locality",
            GEOCODE,
            &json!({"QueryComponents": {"Locality": "Seattle"}, "MaxResults": 1}),
        )
        .await;
    let item = items(&body).first().cloned().unwrap_or(Value::Null);
    let place_id = text(&item, "PlaceId");
    assert!(
        !place_id.is_empty(),
        "case locality: expected a geocoded place, got {:?}",
        items(&body)
    );
    let place = emulator
        .get_ok("locality-round-trip", &format!("/v2/place/{place_id}"))
        .await;
    assert_eq!(
        text(&place, "PlaceId"),
        place_id,
        "case locality-round-trip: expected GetPlace to resolve the handle Geocode served, \
         got {:?}",
        text(&place, "PlaceId")
    );
}

/// The group rule still refuses a request that sends NO query member: only then
/// has the service read no query, which is the input the reason "Missing"
/// describes, and the `FieldList` names every member the caller could have
/// satisfied the rule through.
#[tokio::test]
async fn a_request_that_sends_no_query_member_is_still_refused() {
    let emulator = Emulator::new();
    let rows = [
        ("geocode-nothing", json!({})),
        ("geocode-other-members-only", json!({"MaxResults": 5})),
        ("geocode-empty-components", json!({"QueryComponents": {}})),
        (
            "geocode-filter-only",
            json!({"Filter": {"IncludeCountries": ["USA"]}}),
        ),
    ];
    for (case, body) in rows {
        let call = emulator.post(GEOCODE, &body).await;
        assert_refused(
            case,
            &call,
            REASON_MISSING,
            &["QueryText", "QueryComponents"],
        );
    }

    // SearchText words the same rule over its own pair of query members, and a
    // wordless `QueryText` satisfies it there too.
    let call = emulator.post(SEARCH_TEXT, &json!({"MaxResults": 5})).await;
    assert_eq!(
        call.status,
        400,
        "case search-text-nothing: expected HTTP 400, got {} with {}",
        call.status,
        String::from_utf8_lossy(&call.body)
    );
    let call = emulator
        .post(
            SEARCH_TEXT,
            &json!({"QueryText": "  ", "Filter": {"BoundingBox": [-180.0, -90.0, 180.0, 90.0]}}),
        )
        .await;
    assert_success("search-text-wordless", &call);
    assert!(
        items(&call.json()).is_empty(),
        "case search-text-wordless: expected no results for a query naming no term, got {:?}",
        items(&call.json())
    );
}
