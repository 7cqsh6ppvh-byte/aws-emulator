// SPDX-License-Identifier: CC0-1.0

//! A result reports each food type it offers as a `FoodType` carrying both a
//! `LocalizedName` and an `Id`, and SearchNearby's `Filter.IncludeFoodTypes` /
//! `Filter.ExcludeFoodTypes` name a food type by EITHER of those two reported
//! values: a client that feeds back the `Id` it was just handed filters on the
//! same set of places as one that feeds back the name.
//!
//! The rows differ along what the rule generalises over: the locality asked from
//! (so the places carrying food types differ), the food type itself (single-word
//! and multi-word names, hence an `Id` that differs from the name by more than
//! case), the FORM the filter names it in (the reported name, the reported id, and
//! both case-folded, since the filter is not case sensitive), and the direction of
//! the filter (inclusion and exclusion). The expected set for every row is read
//! out of the UNFILTERED answer for the same query, so no row can be satisfied by
//! a page that merely has the right length.

use std::collections::BTreeSet;

use serde_json::{json, Value};

use crate::places_catalog::{items, text, Emulator};

const SEARCH_NEARBY: &str = "/v2/search-nearby";

/// `MaxResults` is `@range 1..100`; the widest page the model allows, so paging
/// never hides a place the filter should have kept.
const WHOLE_PAGE: i64 = 100;

/// A locality a nearby query is asked from: a position and a `QueryRadius`
/// (`DistanceMeters`, `@range 1..21000000`) wide enough to reach the places the
/// catalog seeds around it, narrow enough that the unfiltered answer fits one page.
#[derive(Debug, Clone, Copy)]
struct Area {
    case: &'static str,
    /// `[longitude, latitude]`, the order every modeled `Position` carries.
    position: [f64; 2],
    radius: i64,
}

/// Four localities on three continents, each seeded with places that offer food
/// types and places that offer none.
const AREAS: [Area; 4] = [
    Area {
        case: "washington-dc",
        position: [-77.036_871, 38.907_192],
        radius: 3_000,
    },
    Area {
        case: "seattle",
        position: [-122.349_300, 47.620_500],
        radius: 4_000,
    },
    Area {
        case: "san-francisco",
        position: [-122.419_416, 37.774_929],
        radius: 5_000,
    },
    Area {
        case: "paris",
        position: [2.332_900, 48.854_100],
        radius: 4_000,
    },
];

/// This file's own oracle for a reported `FoodType.Id`: the food type's name
/// lowercased, with every run of non-alphanumeric characters standing in for a
/// separator, joined by `_` — one token, so it survives a round trip through a
/// filter value.
fn expected_id(name: &str) -> String {
    name.to_lowercase()
        .split(|character: char| !character.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect::<Vec<&str>>()
        .join("_")
}

/// One result item's `FoodTypes` as `(LocalizedName, Id)` pairs.
fn food_types(item: &Value) -> Vec<(String, String)> {
    item.get("FoodTypes")
        .and_then(Value::as_array)
        .map(|found| {
            found
                .iter()
                .map(|food_type| {
                    (
                        text(food_type, "LocalizedName"),
                        text(food_type, "Id"),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The unfiltered answer for one area: every place inside its radius.
async fn places_in(emulator: &Emulator, area: &Area) -> Vec<Value> {
    let body = emulator
        .post_ok(
            area.case,
            SEARCH_NEARBY,
            &json!({
                "QueryPosition": [area.position[0], area.position[1]],
                "QueryRadius": area.radius,
                "MaxResults": WHOLE_PAGE,
            }),
        )
        .await;
    items(&body)
}

/// The `PlaceId`s of a set of items, as a set: a filter changes WHICH places
/// answer, which is what every row below compares.
fn ids(items: &[Value]) -> BTreeSet<String> {
    items.iter().map(|item| text(item, "PlaceId")).collect()
}

/// Every reported food type carries an `Id` that is the token form of its own
/// `LocalizedName`, so the id a client reads is derived from the name it reads
/// beside it rather than from anything else.
///
/// The table is the whole seeded catalog as the four areas reach it, and it also
/// pins that the catalog holds a food type whose name is more than one word — the
/// case in which an id and a name are not the same string up to case.
#[tokio::test]
async fn a_reported_food_type_id_is_the_token_form_of_its_reported_name() {
    let emulator = Emulator::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    for area in AREAS {
        for item in places_in(&emulator, &area).await {
            let title = text(&item, "Title");
            for (name, id) in food_types(&item) {
                assert!(
                    !name.is_empty(),
                    "case {}/{title}: FoodTypes$LocalizedName is @required, got {:?}",
                    area.case,
                    item.get("FoodTypes")
                );
                assert_eq!(
                    id,
                    expected_id(&name),
                    "case {}/{title}: expected the Id of food type {name:?} to be {:?}, got {id:?}",
                    area.case,
                    expected_id(&name)
                );
                seen.insert(name);
            }
        }
    }
    assert!(
        seen.iter().any(|name| name.split_whitespace().count() > 1),
        "expected the catalog to hold a food type whose name is more than one word, got {seen:?}"
    );
}

/// Both filter directions, named in all four reported forms, select the SAME
/// places: inclusion keeps exactly the places offering the named food type and
/// exclusion keeps exactly the rest, whether the filter names the food type by the
/// `LocalizedName` or by the `Id` the same response handed out, in either case.
#[tokio::test]
async fn food_type_filters_accept_the_reported_name_and_the_reported_id() {
    let emulator = Emulator::new();
    let mut rows = 0_usize;
    for area in AREAS {
        let unfiltered = places_in(&emulator, &area).await;
        // Every food type the catalog reports in this area, with the places
        // offering it — the oracle each filtered page below is read against.
        let mut vocabulary: BTreeSet<(String, String)> = BTreeSet::new();
        for item in &unfiltered {
            vocabulary.extend(food_types(item));
        }
        assert!(
            !vocabulary.is_empty(),
            "case {}: expected the area to hold a place offering a food type, got {:?}",
            area.case,
            unfiltered
                .iter()
                .map(|item| text(item, "Title"))
                .collect::<Vec<String>>()
        );

        for (name, id) in vocabulary {
            let offering: Vec<Value> = unfiltered
                .iter()
                .filter(|item| {
                    food_types(item)
                        .iter()
                        .any(|(reported, _)| reported.eq_ignore_ascii_case(&name))
                })
                .cloned()
                .collect();
            let wanted = ids(&offering);
            let rest: BTreeSet<String> = ids(&unfiltered).difference(&wanted).cloned().collect();
            assert!(
                !wanted.is_empty() && !rest.is_empty(),
                "case {}/{name}: the area must hold both places offering the food type \
                 and places that do not, got {wanted:?} and {rest:?}",
                area.case
            );

            for form in [
                name.clone(),
                id.clone(),
                name.to_uppercase(),
                id.to_uppercase(),
            ] {
                for (direction, member, expected) in [
                    ("include", "IncludeFoodTypes", &wanted),
                    ("exclude", "ExcludeFoodTypes", &rest),
                ] {
                    let case = format!("{}/{name}/{form}/{direction}", area.case);
                    let body = emulator
                        .post_ok(
                            &case,
                            SEARCH_NEARBY,
                            &json!({
                                "QueryPosition": [area.position[0], area.position[1]],
                                "QueryRadius": area.radius,
                                "MaxResults": WHOLE_PAGE,
                                "Filter": { member: [form.clone()] },
                            }),
                        )
                        .await;
                    let answered = ids(&items(&body));
                    assert_eq!(
                        &answered, expected,
                        "case {case}: expected the {direction} filter named by {form:?} to \
                         answer {expected:?}, got {answered:?}"
                    );
                    rows += 1;
                }
            }
        }
    }
    assert!(
        rows >= AREAS.len() * 8,
        "expected every area to contribute rows in all four forms and both directions, \
         got {rows} rows"
    );
}

/// A food type no place offers keeps nothing and excludes nothing: the filter
/// answers 200 with an empty list for inclusion and the whole unfiltered set for
/// exclusion, so an id that names no food type is not silently ignored.
#[tokio::test]
async fn a_food_type_no_place_offers_keeps_nothing_and_excludes_nothing() {
    let emulator = Emulator::new();
    // Neither a name nor an id of any food type the catalog holds, in both spelled
    // forms a client could send.
    for unknown in ["Molecular Gastronomy", "molecular_gastronomy"] {
        for area in AREAS {
            let everything = ids(&places_in(&emulator, &area).await);
            for (direction, member, expected) in [
                ("include", "IncludeFoodTypes", BTreeSet::new()),
                ("exclude", "ExcludeFoodTypes", everything.clone()),
            ] {
                let case = format!("{}/{unknown}/{direction}", area.case);
                let body = emulator
                    .post_ok(
                        &case,
                        SEARCH_NEARBY,
                        &json!({
                            "QueryPosition": [area.position[0], area.position[1]],
                            "QueryRadius": area.radius,
                            "MaxResults": WHOLE_PAGE,
                            "Filter": { member: [unknown] },
                        }),
                    )
                    .await;
                let answered = ids(&items(&body));
                assert_eq!(
                    answered, expected,
                    "case {case}: expected the {direction} filter named by an unknown food \
                     type to answer {expected:?}, got {answered:?}"
                );
            }
        }
    }
}
