// SPDX-License-Identifier: CC0-1.0

//! Which REQUEST ELEMENT a refusal points at.
//!
//! A constraint declared on a list's ELEMENT shape is broken by one element, so the
//! `ValidationException` — the only machine-readable pointer back at the input the
//! model gives a caller (`ValidationExceptionField$Name` is `@required`) — names
//! that element by the member path plus its zero-based position
//! (`AdditionalFeatures[0]`, `Filter.IncludeCountries[2]`), in the top-level
//! `Message` and in the `FieldList` entry alike. A constraint declared on the
//! COLLECTION itself (its `@length`, its `@uniqueItems`) is broken by the list as a
//! whole and keeps the bare member path, as does every scalar member.
//!
//! Each test is a TABLE whose rows differ along what the rule generalises over: the
//! position of the failing element, the length of the list that holds it, the
//! constraint kind the element broke (an enumerated value, a `@pattern`, a
//! `@length`), how deep the member sits (a request member, a member of a filter
//! structure), the number of elements that failed in one request, and whether the
//! rule that broke belongs to the element or to the collection.

use serde_json::{json, Value};

use crate::places_catalog::{text, Call, Emulator};

/// A whole-world `Filter.BoundingBox`, so a SearchText row carries the search area
/// that operation requires and is refused on the member it is here for.
const WORLD_BOX: [f64; 4] = [-180.0, -90.0, 180.0, 90.0];

/// A value no enum in this model declares, so an element set to it is outside its
/// own enumeration whichever list it sits in.
const OUTSIDE: &str = "NotAValueThisModelDeclares";

/// The error code every refusal this service serves carries (`ValidationException`,
/// `@httpError 400`).
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// `ValidationException$Message`, bound to the JSON member `message` (`jsonName`).
fn message(call: &Call) -> String {
    text(&call.json(), "message")
}

/// `ValidationException$FieldList` as `(name, message)` pairs, in the order the
/// response serves them. Bound to the JSON member `fieldList` (`jsonName`).
fn field_list(call: &Call) -> Vec<(String, String)> {
    call.json()
        .get("fieldList")
        .and_then(Value::as_array)
        .map(|fields| {
            fields
                .iter()
                .map(|field| (text(field, "name"), text(field, "message")))
                .collect()
        })
        .unwrap_or_default()
}

/// One violation a request must be refused on: the request element the refusal has
/// to name, and the rule that element broke.
type Clause = (String, String);

/// The clause a refusal words for one violation: `'<field path>' <rule>`.
fn clause(field: &str, rule: &str) -> Clause {
    (field.to_string(), format!("'{field}' {rule}"))
}

/// Assert the whole refusal: HTTP 400, the modelled error code, a `FieldList`
/// naming each offending element once with its own rule, and a top-level `Message`
/// stating every clause.
fn assert_elements_named(case: &str, call: &Call, expected: &[Clause]) {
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
        field_list(call),
        expected.to_vec(),
        "case {case}: expected the field list {expected:?}, got {:?}",
        field_list(call)
    );
    let expected_message = expected
        .iter()
        .map(|(_, stated)| stated.as_str())
        .collect::<Vec<_>>()
        .join("; ");
    assert_eq!(
        message(call),
        expected_message,
        "case {case}: expected the message {expected_message:?}, got {:?}",
        message(call)
    );
}

/// A row of the field-path table: a request outside the contract, and the elements
/// its refusal must name.
struct Row {
    case: &'static str,
    path: &'static str,
    body: Value,
    expected: Vec<Clause>,
}

/// A constraint an element of a list breaks is reported AT that element: the member
/// path with the element's zero-based position appended, in the `FieldList` entry's
/// `name`, in that entry's `message`, and in the top-level `Message`.
///
/// The rows span the position of the failing element (first, middle, last
/// permitted), the constraint kind it broke (an enumerated value, a `@pattern`, a
/// `@length` on the element shape), how deep the list sits (a request member, a
/// member of a `*Filter` structure), and the number of elements one request got
/// wrong.
#[tokio::test]
async fn a_constraint_a_list_element_breaks_names_that_element_by_its_position() {
    let emulator = Emulator::new();
    let rows = vec![
        Row {
            // `AutocompleteRequest$AdditionalFeatures` is a list (`@length 1..1`) of
            // `AutocompleteAdditionalFeature`: a one-element list whose only element
            // is the one at fault.
            case: "autocomplete-additional-features-first-element",
            path: "/v2/autocomplete",
            body: json!({"QueryText": "Seattl", "AdditionalFeatures": [OUTSIDE]}),
            expected: vec![clause(
                "AdditionalFeatures[0]",
                "must contain an enumerated value from AutocompleteAdditionalFeature",
            )],
        },
        Row {
            // `SearchTextRequest$AdditionalFeatures` is a list (`@length 1..5`) of
            // `SearchTextAdditionalFeature`, whose values are
            // ["TimeZone", "Phonemes", "Access", "Contact", "CrossReferences"]
            // (`smithy_query(query="shape",shape="SearchTextAdditionalFeature")`):
            // two valid elements precede the one at fault, so the position is read
            // off the request rather than fixed.
            case: "search-text-additional-features-third-element",
            path: "/v2/search-text",
            body: json!({
                "QueryText": "Space",
                "Filter": {"BoundingBox": WORLD_BOX},
                "AdditionalFeatures": ["TimeZone", "Phonemes", OUTSIDE],
            }),
            expected: vec![clause(
                "AdditionalFeatures[2]",
                "must contain an enumerated value from SearchTextAdditionalFeature",
            )],
        },
        Row {
            // `SuggestRequest$AdditionalFeatures` is a list (`@length 1..5`) of
            // `SuggestAdditionalFeature`, values
            // ["Core", "TimeZone", "Phonemes", "Access", "CrossReferences"]: the
            // LAST position the list's `@length` maximum permits.
            case: "suggest-additional-features-last-permitted-element",
            path: "/v2/suggest",
            body: json!({
                "QueryText": "Space",
                "AdditionalFeatures": ["Core", "TimeZone", "Phonemes", "Access", OUTSIDE],
            }),
            expected: vec![clause(
                "AdditionalFeatures[4]",
                "must contain an enumerated value from SuggestAdditionalFeature",
            )],
        },
        Row {
            // A list reached THROUGH a structure member:
            // `GeocodeFilter$IncludePlaceTypes` is a list (`@length 1..10`) of
            // `GeocodeFilterPlaceType`, values
            // ["Locality", "PostalCode", "Intersection", "Street", "PointAddress",
            //  "InterpolatedAddress", "SecondaryAddress", "PointOfInterest",
            //  "Country", "Region"]. The element's position attaches to the member
            // that holds it, not to the whole path.
            case: "geocode-filter-include-place-types-fourth-element",
            path: "/v2/geocode",
            body: json!({
                "QueryText": "Seattle",
                "Filter": {
                    "IncludePlaceTypes": ["Locality", "PostalCode", "Street", OUTSIDE],
                },
            }),
            expected: vec![clause(
                "Filter.IncludePlaceTypes[3]",
                "must contain an enumerated value from GeocodeFilterPlaceType",
            )],
        },
        Row {
            // A `@pattern` on the element shape rather than an enumeration:
            // `AutocompleteFilter$IncludeCountries` is a list of `CountryCode`
            // (`@pattern ^([A-Z]{2}|[A-Z]{3})$`). TWO elements are outside it, so
            // each is named by its own position and the message states both.
            case: "autocomplete-filter-include-countries-two-bad-patterns",
            path: "/v2/autocomplete",
            body: json!({
                "QueryText": "Space",
                "Filter": {"IncludeCountries": ["us", "CA", "fr"]},
            }),
            expected: vec![
                clause(
                    "Filter.IncludeCountries[0]",
                    "must match regex ^([A-Z]{2}|[A-Z]{3})$",
                ),
                clause(
                    "Filter.IncludeCountries[2]",
                    "must match regex ^([A-Z]{2}|[A-Z]{3})$",
                ),
            ],
        },
        Row {
            // A `@length` on the element shape: `CountryCode` is `@length 2..3`. No
            // string satisfies that pattern and breaks that length, so the element
            // breaks both rules — and both clauses point at the same position.
            case: "autocomplete-filter-include-countries-short-element",
            path: "/v2/autocomplete",
            body: json!({
                "QueryText": "Space",
                "Filter": {"IncludeCountries": ["US", "U"]},
            }),
            expected: vec![
                clause(
                    "Filter.IncludeCountries[1]",
                    "must have a length of at least 2",
                ),
                clause(
                    "Filter.IncludeCountries[1]",
                    "must match regex ^([A-Z]{2}|[A-Z]{3})$",
                ),
            ],
        },
    ];

    for row in rows {
        let call = emulator.post(row.path, &row.body).await;
        assert_elements_named(row.case, &call, &row.expected);
    }
}

/// A constraint declared on the COLLECTION, or on a scalar member, is NOT broken by
/// one element, so it keeps the bare member path: the position is appended only
/// where the path descended into an element.
///
/// The rows span a list `@length` broken from above and from below, `@uniqueItems`,
/// a scalar member outside its enumeration, and an absent `@required` member.
#[tokio::test]
async fn a_rule_no_single_element_broke_keeps_the_bare_member_path() {
    let emulator = Emulator::new();
    let rows = vec![
        Row {
            // `Position` is `@length 2..2`: the list is the wrong SIZE, which no one
            // element of it did.
            case: "reverse-geocode-three-element-position",
            path: "/v2/reverse-geocode",
            body: json!({"QueryPosition": [-122.3493, 47.6205, 10.0]}),
            expected: vec![clause("QueryPosition", "must have a length of at most 2")],
        },
        Row {
            // `CountryCodeList` is `@length 1..100`: an empty list breaks the
            // minimum with no element to point at.
            case: "autocomplete-empty-include-countries",
            path: "/v2/autocomplete",
            body: json!({"QueryText": "Space", "Filter": {"IncludeCountries": []}}),
            expected: vec![clause(
                "Filter.IncludeCountries",
                "must have a length of at least 1",
            )],
        },
        Row {
            // `SuggestAdditionalFeatureList` is `@uniqueItems`: a repeated value is
            // a property of the list, not of either element.
            case: "suggest-duplicate-additional-features",
            path: "/v2/suggest",
            body: json!({"QueryText": "Space", "AdditionalFeatures": ["Core", "Core"]}),
            expected: vec![clause(
                "AdditionalFeatures",
                "must not contain duplicate values",
            )],
        },
        Row {
            // A scalar member: `AutocompleteRequest$IntendedUse` targets
            // `AutocompleteIntendedUse`, whose only value is `SingleUse`.
            case: "autocomplete-scalar-intended-use",
            path: "/v2/autocomplete",
            body: json!({"QueryText": "Space", "IntendedUse": OUTSIDE}),
            expected: vec![clause(
                "IntendedUse",
                "must contain an enumerated value from AutocompleteIntendedUse",
            )],
        },
        Row {
            // An absent `@required` member: `SuggestRequest$QueryText`.
            case: "suggest-without-query-text",
            path: "/v2/suggest",
            body: json!({"MaxResults": 5}),
            expected: vec![clause("QueryText", "is a required field")],
        },
    ];

    for row in rows {
        let call = emulator.post(row.path, &row.body).await;
        assert_elements_named(row.case, &call, &row.expected);
    }
}

/// The position a refusal states is the one the request put the failing element at —
/// EVERY position the list's `@length` maximum permits, not just the first.
///
/// `AutocompleteFilter$IncludePlaceTypes` is a list (`@length 1..8`, `@uniqueItems`)
/// of `AutocompleteFilterPlaceType`, whose eight values are listed below from
/// `smithy_query(query="shape",shape="AutocompleteFilterPlaceType")`. Each case
/// fills the list with valid values and replaces the one at position `index`, so the
/// list stays within its bound and its elements stay unique while the offending
/// position moves across the whole range.
#[tokio::test]
async fn the_position_stated_is_the_position_the_request_put_the_element_at() {
    /// The values of `AutocompleteFilterPlaceType`
    /// (`smithy_query(query="shape",shape="AutocompleteFilterPlaceType")`), which is
    /// also the longest list `AutocompleteFilterPlaceTypeList` (`@length 1..8`)
    /// accepts.
    const PLACE_TYPES: [&str; 8] = [
        "Locality",
        "PostalCode",
        "Street",
        "Intersection",
        "PointAddress",
        "InterpolatedAddress",
        "Country",
        "Region",
    ];

    let emulator = Emulator::new();
    for index in 0..PLACE_TYPES.len() {
        let mut types: Vec<&str> = PLACE_TYPES.to_vec();
        types[index] = OUTSIDE;
        let case = format!("autocomplete-include-place-types-element-{index}");
        let call = emulator
            .post(
                "/v2/autocomplete",
                &json!({
                    "QueryText": "Space",
                    "Filter": {"IncludePlaceTypes": types},
                }),
            )
            .await;
        let expected = vec![clause(
            &format!("Filter.IncludePlaceTypes[{index}]"),
            "must contain an enumerated value from AutocompleteFilterPlaceType",
        )];
        assert_elements_named(&case, &call, &expected);
    }
}
