// SPDX-License-Identifier: CC0-1.0

//! What a result's HANDLE identifies when a `PoliticalView` reattributes the
//! place it names.
//!
//! A place over which a territorial claim is unresolved is a different record
//! under a different view — "the political view applies to the results of the
//! request to represent unresolved territorial claims through the point of view of
//! the specified country" (`ReverseGeocodeRequest$PoliticalView`) — so the handle
//! a result carries identifies the place AS THAT VIEW ATTRIBUTES IT: a token of
//! its own, not the place's default-view one, and one that `GET /v2/place/{PlaceId}`
//! resolves back to that view's attribution.
//!
//! Each test is a TABLE: the rows are every attribution the catalog's own data
//! holds (read out of the catalog, not named here) crossed with every operation
//! that projects a place and accepts a political view, both accepted code forms of
//! that view, and the places no view reattributes as the contrast rows.

use std::collections::BTreeSet;

use serde_json::{json, Value};
use service_com_amazonaws_geoplaces_placesservice::state::country_alpha3;
use service_com_amazonaws_geoplaces_placesservice::ComAmazonawsGeoplacesPlacesserviceState as Catalog;

use crate::places_catalog::{text, Emulator};

/// GetPlace's route (`GET /v2/place/{PlaceId}`, this crate's `OPERATIONS.md`).
const PLACE: &str = "/v2/place";

/// Political views to apply to a place no claim is unresolved over: alpha-3 codes
/// ISO 3166-1 assigns, which is the register the modeled `CountryCode` draws a
/// `PoliticalView` from (`smithy_query` query=shape shape=CountryCode).
///
/// The list spans countries that claim territory in this catalog and countries
/// that claim none, because an undisputed place must answer alike under all of
/// them.
const VIEWS: [&str; 6] = ["RUS", "UKR", "USA", "FRA", "JPN", "MAR"];

/// One attribution the catalog's place data holds under a political view: the
/// place, the handle and country of its default attribution, and the handle and
/// country that view gives it.
#[derive(Debug, Clone)]
struct Attributed {
    title: String,
    position: [f64; 2],
    default_place_id: String,
    default_country: String,
    /// The view's alpha-3 country code, as the catalog keys an attribution by.
    view: String,
    view_place_id: String,
    view_country: String,
}

/// Every attribution the catalog holds, one row per (place, political view).
///
/// The rows come out of the catalog itself, so a record the data starts or stops
/// reattributing changes the table rather than escaping it.
fn attributions() -> Vec<Attributed> {
    let catalog = Catalog::default();
    let rows: Vec<Attributed> = catalog
        .places
        .iter()
        .flat_map(|place| {
            place
                .political_attributions
                .iter()
                .map(move |(view, attribution)| Attributed {
                    title: place.title.clone(),
                    position: place.position,
                    default_place_id: place.place_id.clone(),
                    default_country: place.address.country_code2.clone(),
                    view: view.clone(),
                    view_place_id: attribution.place_id.clone(),
                    view_country: attribution.address.country_code2.clone(),
                })
        })
        .collect();
    assert!(
        !rows.is_empty(),
        "case fixture: the catalog must hold a place a political view reattributes, \
         or these rules are never tested"
    );
    rows
}

/// Every place the catalog reattributes under NO view, one per `PlaceType`: the
/// contrast rows, where a view changes nothing about the place's identity.
fn undisputed() -> Vec<(String, String, [f64; 2], String)> {
    let catalog = Catalog::default();
    let mut by_type: std::collections::BTreeMap<String, (String, String, [f64; 2], String)> =
        std::collections::BTreeMap::new();
    for place in &catalog.places {
        if !place.political_attributions.is_empty() {
            continue;
        }
        by_type.entry(place.place_type.clone()).or_insert((
            place.title.clone(),
            place.place_type.clone(),
            place.position,
            place.place_id.clone(),
        ));
    }
    by_type.into_values().collect()
}

/// Both code forms one political view can be asked with: the alpha-3 code the
/// catalog keys the attribution by and the alpha-2 code of the same country
/// ("the alpha-2 or alpha-3 character code for the political view of a country").
///
/// A claimant attributes the territory to ITSELF, so the attribution's own country
/// code is that view's country in alpha-2 form; the service's own ISO 3166-1
/// lookup pins the identification rather than a code written out here.
fn code_forms(row: &Attributed) -> Vec<String> {
    assert_eq!(
        country_alpha3(&row.view_country),
        Some(row.view.as_str()),
        "case {}-{}: the attributed country must be the viewing country, got {:?}",
        row.title,
        row.view,
        country_alpha3(&row.view_country)
    );
    vec![row.view.clone(), row.view_country.clone()]
}

/// Every request form that projects a place and accepts a `PoliticalView`, as
/// `(operation, path, body)`: the place reached by its name and by its position,
/// under `view` when one is given.
fn projections(row: &Attributed, view: Option<&str>) -> Vec<(&'static str, &'static str, Value)> {
    let at = json!([row.position[0], row.position[1]]);
    let forms: Vec<(&'static str, &'static str, Value)> = vec![
        (
            "Geocode",
            "/v2/geocode",
            json!({"QueryText": row.title, "MaxResults": 100}),
        ),
        (
            "ReverseGeocode",
            "/v2/reverse-geocode",
            json!({"QueryPosition": at, "MaxResults": 100}),
        ),
        (
            "SearchText",
            "/v2/search-text",
            json!({"QueryText": row.title, "MaxResults": 100}),
        ),
        (
            "SearchNearby",
            "/v2/search-nearby",
            json!({"QueryPosition": at, "QueryRadius": 1, "MaxResults": 100}),
        ),
        (
            // `AutocompleteRequest$MaxResults` is `range(min 1, max 20)`.
            "Autocomplete",
            "/v2/autocomplete",
            json!({"QueryText": row.title, "MaxResults": 20}),
        ),
        (
            "Suggest",
            "/v2/suggest",
            json!({"QueryText": row.title, "MaxResults": 100}),
        ),
    ];
    forms
        .into_iter()
        .map(|(operation, path, mut body)| {
            if let Some(view) = view {
                body["PoliticalView"] = json!(view);
            }
            (operation, path, body)
        })
        .collect()
}

/// Every `PlaceId` anywhere in a response, whatever member nests it: a result
/// item's own, a suggestion's place, or GetPlace's.
fn handles(value: &Value) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    collect_handles(value, &mut found);
    found
}

fn collect_handles(value: &Value, found: &mut BTreeSet<String>) {
    match value {
        Value::Object(members) => {
            for (member, nested) in members {
                match nested.as_str() {
                    Some(handle) if member == "PlaceId" => {
                        found.insert(handle.to_string());
                    }
                    _ => collect_handles(nested, found),
                }
            }
        }
        Value::Array(values) => {
            for nested in values {
                collect_handles(nested, found);
            }
        }
        _ => {}
    }
}

/// `Address.Country.Code2` of a response or result item.
fn country_code2(value: &Value) -> String {
    value
        .get("Address")
        .and_then(|address| address.get("Country"))
        .map(|country| text(country, "Code2"))
        .unwrap_or_default()
}

/// A result served under a political view that reattributes the place carries
/// THAT VIEW's handle for it: a token distinct from the place's default-view
/// handle, the same one whichever operation and whichever accepted code form of
/// the view produced it, and never the default one; with no view asked for, the
/// place's own handle comes back and the view's never does.
///
/// The rows are every attribution the catalog holds, crossed with every operation
/// that projects a place and both code forms of the view.
#[tokio::test]
async fn a_result_under_a_political_view_carries_that_views_handle() {
    let emulator = Emulator::new();
    for row in attributions() {
        assert_ne!(
            row.view_place_id, row.default_place_id,
            "case {}-{}: the place data must hold a handle of its own for the \
             view-attributed place, got the default-view one {:?}",
            row.title, row.view, row.view_place_id
        );
        // One token class, whatever attribution the handle names: the same fixed
        // version prefix and the same length as the place's own handle.
        assert_eq!(
            (
                row.view_place_id.len(),
                row.view_place_id.chars().take(8).collect::<String>()
            ),
            (
                row.default_place_id.len(),
                row.default_place_id.chars().take(8).collect::<String>()
            ),
            "case {}-{}: a view handle is a handle of the same token class, got {:?}",
            row.title,
            row.view,
            row.view_place_id
        );

        for form in code_forms(&row) {
            for (operation, path, body) in projections(&row, Some(&form)) {
                let case = format!("{}-{}-{operation}-{form}", row.title, row.view);
                let reported = handles(&emulator.post_ok(&case, path, &body).await);
                assert!(
                    reported.contains(&row.view_place_id),
                    "case {case}: expected the view's own handle {:?} among the \
                     handles reported, got {reported:?}",
                    row.view_place_id
                );
                assert!(
                    !reported.contains(&row.default_place_id),
                    "case {case}: a result served under the view must not carry the \
                     place's default-view handle {:?}, got {reported:?}",
                    row.default_place_id
                );
                // The handle is a property of the place under that view, not of the
                // call: asking again reports the same one.
                let again = handles(&emulator.post_ok(&case, path, &body).await);
                assert_eq!(
                    reported, again,
                    "case {case}: the handles a request reports are stable across \
                     calls, got {reported:?} then {again:?}"
                );
            }
        }

        for (operation, path, body) in projections(&row, None) {
            let case = format!("{}-{}-{operation}-no-view", row.title, row.view);
            let reported = handles(&emulator.post_ok(&case, path, &body).await);
            assert!(
                reported.contains(&row.default_place_id),
                "case {case}: with no view asked for, the place's own handle {:?} is \
                 reported, got {reported:?}",
                row.default_place_id
            );
            assert!(
                !reported.contains(&row.view_place_id),
                "case {case}: a view's handle {:?} is reported only under that view, \
                 got {reported:?}",
                row.view_place_id
            );
        }
    }
}

/// A handle resolves back to the attribution it names: GetPlace answers a view's
/// handle with that view's attribution — its country and its own handle — and the
/// place's own handle with the default attribution, which is the round trip a
/// client makes with an id it captured from an earlier result.
///
/// The rows are every attribution the catalog holds, read back with no view asked
/// for and under both code forms of the view.
#[tokio::test]
async fn getplace_resolves_a_handle_to_the_attribution_it_names() {
    let emulator = Emulator::new();
    for row in attributions() {
        let forms = code_forms(&row);
        // The view's handle names the place as that view attributes it, so it
        // re-fetches that attribution even when the read asks for no view.
        let mut reads = vec![(
            format!("{}-{}-view-handle", row.title, row.view),
            row.view_place_id.clone(),
            String::new(),
            row.view_place_id.clone(),
            row.view_country.clone(),
            Some(row.view.clone()),
        )];
        for form in &forms {
            reads.push((
                format!("{}-{}-view-handle-under-{form}", row.title, row.view),
                row.view_place_id.clone(),
                format!("?political-view={form}"),
                row.view_place_id.clone(),
                row.view_country.clone(),
                Some(row.view.clone()),
            ));
            // The place's own handle read under the view: the result is served
            // under that view, so it is the view's attribution and its handle.
            reads.push((
                format!("{}-{}-own-handle-under-{form}", row.title, row.view),
                row.default_place_id.clone(),
                format!("?political-view={form}"),
                row.view_place_id.clone(),
                row.view_country.clone(),
                Some(row.view.clone()),
            ));
        }
        reads.push((
            format!("{}-{}-own-handle", row.title, row.view),
            row.default_place_id.clone(),
            String::new(),
            row.default_place_id.clone(),
            row.default_country.clone(),
            None,
        ));

        for (case, asked, query, expected_handle, expected_country, expected_view) in reads {
            let read = emulator
                .get_ok(&case, &format!("{PLACE}/{asked}{query}"))
                .await;
            assert_eq!(
                (
                    text(&read, "PlaceId"),
                    country_code2(&read),
                    read.get("PoliticalView").and_then(Value::as_str).map(str::to_string)
                ),
                (
                    expected_handle.clone(),
                    expected_country.clone(),
                    expected_view.clone()
                ),
                "case {case}: expected the attribution {expected_country:?} under \
                 view {expected_view:?} reported with handle {expected_handle:?}, got \
                 {:?}",
                read
            );
        }
    }
}

/// Every handle the catalog hands out — each place's own and each attribution's —
/// is DISTINCT: a client that de-duplicates results on `PlaceId` keeps two
/// attributions of one place apart, and no handle names two places.
#[tokio::test]
async fn every_handle_the_catalog_hands_out_is_distinct() {
    let catalog = Catalog::default();
    let mut all: Vec<(String, String)> = Vec::new();
    for place in &catalog.places {
        all.push((place.title.clone(), place.place_id.clone()));
        for (view, attribution) in &place.political_attributions {
            all.push((
                format!("{}-{view}", place.title),
                attribution.place_id.clone(),
            ));
        }
    }
    let distinct: BTreeSet<&String> = all.iter().map(|(_, handle)| handle).collect();
    assert_eq!(
        distinct.len(),
        all.len(),
        "case distinct: expected one handle per attribution, got {} distinct of {} \
         attributions",
        distinct.len(),
        all.len()
    );
    // And every handle resolves: the emulator serves what the catalog holds.
    let emulator = Emulator::new();
    for (case, handle) in all {
        let read = emulator.get_ok(&case, &format!("{PLACE}/{handle}")).await;
        assert_eq!(
            text(&read, "PlaceId"),
            handle,
            "case {case}: a handle the catalog holds resolves to itself, got {:?}",
            text(&read, "PlaceId")
        );
    }
}

/// A place no claim is unresolved over has ONE handle: every political view
/// reports the place's own handle and its own country, because no view
/// reattributes it.
///
/// The rows are a place of every `PlaceType` the catalog holds undisputed records
/// at, crossed with views of countries that claim territory in this catalog and
/// countries that claim none.
#[tokio::test]
async fn an_undisputed_place_reports_its_own_handle_under_every_view() {
    let emulator = Emulator::new();
    let rows = undisputed();
    assert!(
        rows.len() >= 5,
        "case granularities: expected undisputed places at several granularities, \
         got {}",
        rows.len()
    );
    for (title, place_type, position, place_id) in rows {
        let plain = emulator
            .get_ok(&title, &format!("{PLACE}/{place_id}"))
            .await;
        for view in VIEWS {
            let case = format!("{title}-{place_type}-{view}");
            let read = emulator
                .get_ok(&case, &format!("{PLACE}/{place_id}?political-view={view}"))
                .await;
            assert_eq!(
                (text(&read, "PlaceId"), country_code2(&read)),
                (place_id.clone(), country_code2(&plain)),
                "case {case}: no view reattributes this place, so its own handle and \
                 country stand, got {:?} and {:?}",
                text(&read, "PlaceId"),
                country_code2(&read)
            );
            let at = json!([position[0], position[1]]);
            let reported = handles(
                &emulator
                    .post_ok(
                        &case,
                        "/v2/reverse-geocode",
                        &json!({"QueryPosition": at, "MaxResults": 100, "PoliticalView": view}),
                    )
                    .await,
            );
            assert!(
                reported.contains(&place_id),
                "case {case}: the place at this position keeps its own handle {place_id:?} \
                 under every view, got {reported:?}"
            );
        }
    }
}
