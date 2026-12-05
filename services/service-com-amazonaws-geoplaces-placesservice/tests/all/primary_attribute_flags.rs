// SPDX-License-Identifier: CC0-1.0

//! `Primary` singles out ONE entry of a reported list.
//!
//! Where a result reports a list of same-kind attributes whose entries carry a
//! `Primary` flag — `FoodTypes` ("boolean which indicates if this food type is the
//! primary offered by the place. For example, if a location serves fast food, but
//! also dessert, he primary would likely be fast food", `FoodType$Primary`),
//! `Categories` ("boolean which indicates if this category is the primary offered
//! by the place", `Category$Primary`) and `AccessPoints` ("set to `true` for the
//! primary access position when the place has more than one access point",
//! `AccessPoint$Primary`) — exactly ONE entry of that list is flagged, the first
//! the place's record holds, whichever operation projects it.
//!
//! The rows differ along what the rule generalises over: the flagged member, how
//! many entries the list holds (none, one, two, three), the ORDER the record holds
//! them in, the place (four seeded places plus the whole catalog) and the operation
//! that projects it (all six that report these members, reached as real HTTP
//! through the same router the front door serves).

use serde_json::{json, Value};
use service_com_amazonaws_geoplaces_placesservice::ComAmazonawsGeoplacesPlacesserviceState as Catalog;

use crate::places_catalog::{text, Emulator, Place};

/// The reported members whose entries carry a `Primary` flag, from the Smithy
/// shapes `FoodType`, `Category` and `AccessPoint` (each declares `Primary`); no
/// other shape this service projects does.
const PRIMARY_FLAGGED: [&str; 3] = ["FoodTypes", "Categories", "AccessPoints"];

/// `AdditionalFeatures` value that makes a projection report `AccessPoints`
/// (`GetPlaceAdditionalFeature`/`GeocodeAdditionalFeature`: `Access`).
const FEATURE_ACCESS: &str = "Access";

/// One place of the table, named by the catalog record it is seeded as.
struct Row {
    name: &'static str,
    place_type: &'static str,
    /// The food types this place offers, in the order the catalog seeds them
    /// (`src/state.rs`): the FIRST is the place's primary one. An empty row is a
    /// place that offers none, which must report no `FoodTypes` at all (the
    /// modeled list is `len 1..100`).
    food_types: &'static [&'static str],
}

/// Four seeded places spanning how many food types a place offers: two offering
/// two (so the rule has something to single out), one offering a single one, and
/// one offering none while still carrying two categories.
const ROWS: [Row; 4] = [
    Row {
        name: "Founding Farmers",
        place_type: "PointOfInterest",
        food_types: &["American", "Farm to Table"],
    },
    Row {
        name: "Cafe de Flore",
        place_type: "PointOfInterest",
        food_types: &["Coffee", "French"],
    },
    Row {
        name: "STARBUCKS RESERVE ROASTERY",
        place_type: "PointOfInterest",
        food_types: &["Coffee"],
    },
    Row {
        name: "Pike Place Market",
        place_type: "PointOfInterest",
        food_types: &[],
    },
];

/// The catalog record a row names, found by the place's own name and `PlaceType`.
fn seeded(emulator: &Emulator, row: &Row) -> Place {
    emulator
        .catalog()
        .into_iter()
        .find(|place| place.name == row.name && place.place_type == row.place_type)
        .unwrap_or_else(|| panic!("the catalog seeds {:?} as a {}", row.name, row.place_type))
}

/// Every request form that projects a place and reports the flagged members, as
/// `(operation, path, body)`: the place reached by its reported title and by its
/// position, asking for the `Access` feature so `AccessPoints` is reported too.
fn projections(place: &Place) -> Vec<(&'static str, String, Option<Value>)> {
    let at = json!([place.position[0], place.position[1]]);
    vec![
        (
            "GetPlace",
            format!(
                "/v2/place/{}?additional-features={FEATURE_ACCESS}",
                place.place_id
            ),
            None,
        ),
        (
            "Geocode",
            "/v2/geocode".to_string(),
            Some(json!({
                "QueryText": place.title,
                "MaxResults": 100,
                "AdditionalFeatures": [FEATURE_ACCESS],
            })),
        ),
        (
            "ReverseGeocode",
            "/v2/reverse-geocode".to_string(),
            Some(json!({
                "QueryPosition": at,
                "QueryRadius": 1,
                "MaxResults": 100,
                "AdditionalFeatures": [FEATURE_ACCESS],
            })),
        ),
        (
            "SearchText",
            "/v2/search-text".to_string(),
            Some(json!({
                "QueryText": place.title,
                "MaxResults": 100,
                "AdditionalFeatures": [FEATURE_ACCESS],
            })),
        ),
        (
            "SearchNearby",
            "/v2/search-nearby".to_string(),
            Some(json!({
                "QueryPosition": at,
                "QueryRadius": 1,
                "MaxResults": 100,
                "AdditionalFeatures": [FEATURE_ACCESS],
            })),
        ),
        (
            "Suggest",
            "/v2/suggest".to_string(),
            Some(json!({
                "QueryText": place.title,
                "MaxResults": 100,
                "AdditionalFeatures": [FEATURE_ACCESS],
            })),
        ),
    ]
}

/// Send one projection, requiring a success.
async fn project(emulator: &Emulator, case: &str, form: &(&str, String, Option<Value>)) -> Value {
    match &form.2 {
        Some(body) => emulator.post_ok(case, &form.1, body).await,
        None => emulator.get_ok(case, &form.1).await,
    }
}

/// Every `Primary`-flagged list anywhere in a response, as `(member path,
/// entries)`: a result item's own lists, a suggestion's nested `Place`, and the
/// category lists a contact or an opening-hours entry carries.
fn flagged_lists(value: &Value, path: &str, found: &mut Vec<(String, Vec<Value>)>) {
    match value {
        Value::Object(members) => {
            for (member, nested) in members {
                let child = format!("{path}.{member}");
                if PRIMARY_FLAGGED.contains(&member.as_str()) {
                    if let Some(entries) = nested.as_array() {
                        found.push((child.clone(), entries.clone()));
                    }
                }
                flagged_lists(nested, &child, found);
            }
        }
        Value::Array(values) => {
            for (index, nested) in values.iter().enumerate() {
                flagged_lists(nested, &format!("{path}[{index}]"), found);
            }
        }
        _ => {}
    }
}

/// The `Primary` flag of each entry of a reported list, in order.
fn flags(entries: &[Value]) -> Vec<Option<bool>> {
    entries
        .iter()
        .map(|entry| entry.get("Primary").and_then(Value::as_bool))
        .collect()
}

/// The rule, on one reported list: exactly one entry is flagged primary, and it is
/// the first.
fn assert_single_primary(case: &str, path: &str, entries: &[Value]) {
    if entries.is_empty() {
        return;
    }
    let reported = flags(entries);
    let flagged = reported.iter().filter(|flag| **flag == Some(true)).count();
    assert_eq!(
        flagged, 1,
        "case {case}: expected exactly one entry of {path} to be Primary, got {reported:?}"
    );
    assert_eq!(
        reported[0],
        Some(true),
        "case {case}: expected the first entry of {path} to be the primary one, got {reported:?}"
    );
}

/// The `FoodTypes` a response reports FOR one place, as `(LocalizedName,
/// Primary)` pairs, or `None` when the place's projection carries no `FoodTypes`
/// at all. The place is found by the `PlaceId` the projection reports for it,
/// whichever member nests it (a result item's own, or a suggestion's `Place`).
fn food_types_of(value: &Value, place_id: &str) -> Option<Vec<(String, Option<bool>)>> {
    match value {
        Value::Object(members) => {
            if members.get("PlaceId").and_then(Value::as_str) == Some(place_id) {
                if let Some(entries) = members.get("FoodTypes").and_then(Value::as_array) {
                    return Some(
                        entries
                            .iter()
                            .map(|entry| {
                                (
                                    text(entry, "LocalizedName"),
                                    entry.get("Primary").and_then(Value::as_bool),
                                )
                            })
                            .collect(),
                    );
                }
            }
            members
                .values()
                .find_map(|nested| food_types_of(nested, place_id))
        }
        Value::Array(values) => values
            .iter()
            .find_map(|nested| food_types_of(nested, place_id)),
        _ => None,
    }
}

/// `(LocalizedName, Primary)` as the rule requires them for a list of food types
/// held in this order: the first is the primary one, the rest are not.
fn expected_food_types(names: &[&str]) -> Vec<(String, Option<bool>)> {
    names
        .iter()
        .enumerate()
        .map(|(rank, name)| ((*name).to_string(), Some(rank == 0)))
        .collect()
}

/// Replace one place's food types in the catalog the emulator serves, so the rule
/// can be checked on list lengths and orders the seed data does not hold.
fn set_food_types(emulator: &Emulator, place_id: &str, names: &[&str]) {
    let state = emulator.engine().state::<Catalog>();
    let mut catalog = state.lock();
    let place = catalog
        .places
        .iter_mut()
        .find(|place| place.place_id == place_id)
        .expect("the catalog holds the place under test");
    place.food_types = names.iter().map(|name| (*name).to_string()).collect();
}

/// Every operation that reports a place's food types flags exactly one of them as
/// the primary one — the first the record holds — and reports none at all for a
/// place that offers none.
///
/// The rows are four seeded places (two, two, one and no food types) crossed with
/// all six operations that project `FoodTypes`, and every `Primary`-flagged list
/// anywhere in each of those responses is held to the same rule.
#[tokio::test]
async fn every_projection_flags_exactly_one_food_type_as_the_primary_one() {
    let emulator = Emulator::new();
    let mut checked_lists = 0_usize;
    let mut multi_entry_food_types = 0_usize;
    for row in &ROWS {
        let place = seeded(&emulator, row);
        let expected = expected_food_types(row.food_types);
        for form in projections(&place) {
            let case = format!("{}/{}", row.name, form.0);
            let body = project(&emulator, &case, &form).await;

            let mut lists = Vec::new();
            flagged_lists(&body, form.0, &mut lists);
            for (path, entries) in &lists {
                assert_single_primary(&case, path, entries);
                checked_lists += 1;
            }

            let reported = food_types_of(&body, &place.place_id);
            if row.food_types.is_empty() {
                assert!(
                    reported.is_none(),
                    "case {case}: expected a place offering no food type to report no \
                     FoodTypes (the modeled list is len 1..100), got {reported:?}"
                );
                continue;
            }
            let reported = reported.unwrap_or_else(|| {
                panic!("case {case}: expected the projection to report FoodTypes for the place")
            });
            assert_eq!(
                reported, expected,
                "case {case}: expected FoodTypes {expected:?}, got {reported:?}"
            );
            if reported.len() > 1 {
                multi_entry_food_types += 1;
            }
        }
    }
    assert!(
        checked_lists >= ROWS.len() * 6,
        "expected every row to contribute Primary-flagged lists, got {checked_lists}"
    );
    assert!(
        multi_entry_food_types >= 6,
        "expected the rows to cover a place offering more than one food type in every \
         projection, got {multi_entry_food_types}"
    );
}

/// The flag follows the ORDER the record holds its food types in, for lists longer
/// and shorter than any the seed data holds: whichever food type comes first is
/// the primary one, and reordering the record moves the flag with it.
#[tokio::test]
async fn the_primary_food_type_is_the_first_one_the_record_holds() {
    let emulator = Emulator::new();
    let place = seeded(&emulator, &ROWS[0]);
    // Three orders of three food types, plus a single-entry list: list lengths and
    // orders the seeded catalog does not hold, so no row can be satisfied by a
    // rule keyed to a particular name or to a list of exactly two.
    let orders: [&[&str]; 4] = [
        &["Fast Food", "Dessert", "Pizza"],
        &["Dessert", "Pizza", "Fast Food"],
        &["Pizza", "Fast Food", "Dessert"],
        &["Dessert"],
    ];
    for names in orders {
        set_food_types(&emulator, &place.place_id, names);
        let expected = expected_food_types(names);
        for form in projections(&place) {
            let case = format!("{}/{}", names.join("+"), form.0);
            let body = project(&emulator, &case, &form).await;
            let reported = food_types_of(&body, &place.place_id).unwrap_or_else(|| {
                panic!("case {case}: expected the projection to report FoodTypes for the place")
            });
            assert_eq!(
                reported, expected,
                "case {case}: expected FoodTypes {expected:?}, got {reported:?}"
            );
        }
    }
}

/// Across the WHOLE seeded catalog, every `Primary`-flagged list a place's own
/// projection reports flags exactly one entry, the first: the rule holds for every
/// place the catalog holds, not only for the ones a row names.
#[tokio::test]
async fn no_place_in_the_catalog_reports_two_primary_entries() {
    let emulator = Emulator::new();
    let mut multi_entry_lists = 0_usize;
    for place in emulator.catalog() {
        let case = format!("{}/{}", place.name, place.place_type);
        let body = emulator
            .get_ok(
                &case,
                &format!(
                    "/v2/place/{}?additional-features={FEATURE_ACCESS}",
                    place.place_id
                ),
            )
            .await;
        let mut lists = Vec::new();
        flagged_lists(&body, "GetPlace", &mut lists);
        for (path, entries) in &lists {
            assert_single_primary(&case, path, entries);
            if entries.len() > 1 {
                multi_entry_lists += 1;
            }
        }
    }
    assert!(
        multi_entry_lists >= 2,
        "expected the catalog to hold places reporting more than one flagged entry, \
         got {multi_entry_lists}"
    );
}
