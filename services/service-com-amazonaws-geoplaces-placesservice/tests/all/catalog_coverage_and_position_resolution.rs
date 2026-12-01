// SPDX-License-Identifier: CC0-1.0

//! What the Places operations must be able to ANSWER, and how they refuse.
//!
//! Five rules, each a table whose rows differ along what the rule generalises over
//! rather than along one recorded request:
//!
//! 1. A query naming a landmark or an address is answered out of the catalog, in
//!    every country and region it covers, and the `PlaceId` it hands out resolves
//!    through GetPlace to the same place (rows: landmarks in four countries, two of
//!    them named in a language other than the record's).
//! 2. A result set is SELECTED by the filters the model declares — country,
//!    place type, bounding box, radius — so each filter has both matches to keep
//!    and matches to drop (rows: the homonym pairs, every `PlaceType` the catalog
//!    holds plus types it does not, several boxes, several radius ladders).
//! 3. `MaxResults` fills the page when the catalog holds that many matches.
//! 4. A position resolves to the places that COVER it, and to nothing else — a
//!    position no place covers answers with an empty list (rows: landmark
//!    positions on three continents, a disputed territory, open ocean).
//! 5. A `PoliticalView` is accepted for any country, echoed in alpha-3 form, and
//!    reattributes the places a claim is unresolved over; every refusal names the
//!    member at fault and the rule it broke (rows: the five validation paths the
//!    service words, plus a bound at each end).

use serde_json::{json, Value};

use crate::places_catalog::{assert_success, items, place_ids, position, text, Call, Emulator};
use crate::result_item_composition::{address, titles};

/// A nested string member of a result item's address, e.g. `Country`/`Code3`.
fn address_part(item: &Value, group: &str, member: &str) -> String {
    address(item)
        .get(group)
        .map(|group| text(group, member))
        .unwrap_or_default()
}

/// `MapView`, as `[west, south, east, north]`.
fn map_view(item: &Value) -> Vec<f64> {
    item.get("MapView")
        .and_then(Value::as_array)
        .map(|values| values.iter().filter_map(Value::as_f64).collect())
        .unwrap_or_default()
}

/// The message a refusal carries. `ValidationException$Message` is bound to the
/// JSON member `message` (`jsonName`), which is also where a refusal the framework
/// made before any handler ran puts it.
fn message(call: &Call) -> String {
    text(&call.json(), "message")
}

// ---------------------------------------------------------------------------
// 1. Coverage: the places these operations are expected to answer over
// ---------------------------------------------------------------------------

/// A row of the landmark table: a free-form query, and the place it must resolve
/// to.
struct LandmarkRow {
    case: &'static str,
    query: &'static str,
    /// The `Title` the service must report: a point of interest's own name, or the
    /// assembled label of a place that has no name of its own.
    title: &'static str,
    /// The `Title` GetPlace must report for the SAME record. A `PlaceId` names no
    /// place by name and this row asks for no `Language`, so a place queried by the
    /// name another language gives it is read back under the entry's own name.
    detail_title: &'static str,
    /// `Address.Country.Code3` of that place.
    country: &'static str,
}

/// A query naming a place is answered out of the catalog wherever that place is,
/// and the `PlaceId` it hands out resolves through GetPlace to the same record —
/// the chain a client doing "geocode, then fetch" walks.
///
/// The rows differ along the COUNTRY and region the place sits in, and along the
/// name it is queried by: two of them are queried by a name the record does not
/// carry as its title but is known by (`Eiffel Tower` for `Tour Eiffel`).
#[tokio::test]
async fn a_query_naming_a_place_resolves_to_it_and_round_trips_through_get_place() {
    let emulator = Emulator::new();
    let rows = [
        LandmarkRow {
            case: "golden-gate-bridge",
            query: "Golden Gate Bridge, San Francisco, CA, USA",
            title: "Golden Gate Bridge",
            detail_title: "Golden Gate Bridge",
            country: "USA",
        },
        LandmarkRow {
            case: "statue-of-liberty",
            query: "Statue of Liberty, New York",
            title: "Statue of Liberty",
            detail_title: "Statue of Liberty",
            country: "USA",
        },
        LandmarkRow {
            case: "empire-state-building",
            query: "Empire State Building",
            title: "Empire State Building",
            detail_title: "Empire State Building",
            country: "USA",
        },
        LandmarkRow {
            case: "space-needle",
            query: "Space Needle",
            title: "Space Needle",
            detail_title: "Space Needle",
            country: "USA",
        },
        LandmarkRow {
            case: "pier-39",
            query: "Pier 39, San Francisco",
            title: "Pier 39",
            detail_title: "Pier 39",
            country: "USA",
        },
        LandmarkRow {
            // Queried by its English name, which the record holds beside its own
            // French one: with no `Language` asked for, the result is named the way
            // the query named it, while the record itself keeps its own name.
            case: "eiffel-tower-by-english-name",
            query: "Eiffel Tower",
            title: "Eiffel Tower",
            detail_title: "Tour Eiffel",
            country: "FRA",
        },
        LandmarkRow {
            case: "louvre-by-english-name",
            query: "Louvre Museum",
            title: "Louvre Museum",
            detail_title: "Musee du Louvre",
            country: "FRA",
        },
        LandmarkRow {
            // A place with no name of its own: its `Title` is the assembled label.
            // Queried by its English name, which the entry holds beside its own
            // text: a place that has no name of its own has no name to answer
            // under, so the label comes back in the entry's own language, "the
            // default language for the entry".
            case: "simferopol",
            query: "Simferopol",
            title: "Сімферополь, Україна",
            detail_title: "Сімферополь, Україна",
            country: "UKR",
        },
    ];

    for row in rows {
        let geocoded = emulator
            .post_ok(
                row.case,
                "/v2/geocode",
                &json!({"QueryText": row.query, "MaxResults": 1}),
            )
            .await;
        let found = items(&geocoded);
        let item = found.first().cloned().unwrap_or(Value::Null);
        assert_eq!(
            text(&item, "Title"),
            row.title,
            "case {}: expected the query to resolve to {:?}, got {:?}",
            row.case,
            row.title,
            titles(&geocoded)
        );
        assert_eq!(
            address_part(&item, "Country", "Code3"),
            row.country,
            "case {}: expected the place in {}, got {:?}",
            row.case,
            row.country,
            address(&item)
        );

        // The same query through SearchText finds the same place.
        let searched = emulator
            .post_ok(
                row.case,
                "/v2/search-text",
                &json!({"QueryText": row.query, "MaxResults": 5}),
            )
            .await;
        assert!(
            place_ids(&searched).contains(&text(&item, "PlaceId")),
            "case {}: SearchText must find the place Geocode returned, got {:?}",
            row.case,
            titles(&searched)
        );

        // The round trip: the id resolves to the same record.
        let detail = emulator
            .get_ok(row.case, &format!("/v2/place/{}", text(&item, "PlaceId")))
            .await;
        assert_eq!(
            (text(&detail, "Title"), position(&detail)),
            (row.detail_title.to_string(), position(&item)),
            "case {}: GetPlace must report the same record at the same Position, got {:?}",
            row.case,
            (text(&detail, "Title"), position(&detail))
        );
    }
}

// ---------------------------------------------------------------------------
// 2. Selection: a filter has both matches to keep and matches to drop
// ---------------------------------------------------------------------------

/// A row of the country-filter table: a query, the countries it is restricted to,
/// and the `Code3` every surviving item must carry.
struct CountryRow {
    case: &'static str,
    path: &'static str,
    query: &'static str,
    /// `Filter.IncludeCountries`, in the alpha-2 or alpha-3 form the member takes.
    countries: &'static [&'static str],
    /// `Address.Country.Code3` every item must carry, or `None` when the filter
    /// leaves no match at all.
    expected: Option<&'static str>,
}

/// `Filter.IncludeCountries` DISAMBIGUATES a name several countries hold: the
/// filtered page holds that country's match, not an empty page.
///
/// The rows differ along the country asked for (each form of the code), along the
/// operation, and along what the query names (a homonymous locality, a category);
/// a country the catalog holds no match in returns no items rather than a match
/// from elsewhere.
#[tokio::test]
async fn a_country_filter_selects_the_homonym_in_that_country() {
    let emulator = Emulator::new();

    // Unfiltered, the better-known homonym leads.
    let unfiltered = emulator
        .post_ok(
            "unfiltered",
            "/v2/geocode",
            &json!({"QueryText": "Paris", "MaxResults": 5}),
        )
        .await;
    let first = items(&unfiltered).first().cloned().unwrap_or(Value::Null);
    assert_eq!(
        address_part(&first, "Country", "Code3"),
        "FRA",
        "case unfiltered: expected Paris, France to lead an unfiltered query, got {:?}",
        titles(&unfiltered)
    );

    let rows = [
        CountryRow {
            case: "geocode-paris-usa-alpha3",
            path: "/v2/geocode",
            query: "Paris",
            countries: &["USA"],
            expected: Some("USA"),
        },
        CountryRow {
            case: "geocode-paris-us-alpha2",
            path: "/v2/geocode",
            query: "Paris",
            countries: &["US"],
            expected: Some("USA"),
        },
        CountryRow {
            case: "geocode-paris-fra",
            path: "/v2/geocode",
            query: "Paris",
            countries: &["FRA"],
            expected: Some("FRA"),
        },
        CountryRow {
            case: "search-text-paris-usa",
            path: "/v2/search-text",
            query: "Paris",
            countries: &["USA"],
            expected: Some("USA"),
        },
        CountryRow {
            case: "search-text-coffee-fra",
            path: "/v2/search-text",
            query: "coffee",
            countries: &["FRA"],
            expected: Some("FRA"),
        },
        CountryRow {
            case: "search-text-coffee-usa",
            path: "/v2/search-text",
            query: "coffee",
            countries: &["USA"],
            expected: Some("USA"),
        },
        CountryRow {
            // A country the catalog holds no Paris in: no items, never a match
            // from another country.
            case: "geocode-paris-jpn",
            path: "/v2/geocode",
            query: "Paris",
            countries: &["JPN"],
            expected: None,
        },
    ];

    for row in rows {
        let body = emulator
            .post_ok(
                row.case,
                row.path,
                &json!({
                    "QueryText": row.query,
                    "MaxResults": 100,
                    "Filter": {"IncludeCountries": row.countries},
                }),
            )
            .await;
        let returned = items(&body);
        match row.expected {
            None => assert!(
                returned.is_empty(),
                "case {}: a country with no match must answer with no items, got {:?}",
                row.case,
                titles(&body)
            ),
            Some(country) => {
                assert!(
                    !returned.is_empty(),
                    "case {}: expected the {country} match, got no items",
                    row.case
                );
                for item in returned {
                    assert_eq!(
                        address_part(&item, "Country", "Code3"),
                        country,
                        "case {}: every filtered item must be in {country}, got {:?}",
                        row.case,
                        text(&item, "Title")
                    );
                }
            }
        }
    }
}

/// Every `PlaceType` the catalog holds a record at is REPORTED, every one of them
/// that `Filter.IncludePlaceTypes` can name is selectable through it, the filtered
/// page is exactly the unfiltered page's items of that type, and a type the catalog
/// holds no record at answers with no items.
///
/// The rows are the `GeocodeFilterPlaceType` values — the enum the member's own
/// list targets, which is a SUBSET of `PlaceType` — crossed with queries that match
/// places at several levels at once. An unfiltered query for an ambiguous name
/// answers at MORE than one level, so a client branching on `PlaceType` sees the
/// administrative hierarchy and not one slice of it.
#[tokio::test]
async fn every_place_type_the_catalog_holds_is_selectable_and_reported() {
    // `GeocodeFilterPlaceType`, the enum `GeocodeFilter$IncludePlaceTypes` targets,
    // split into the types this catalog seeds a record at and the types it does not.
    const SELECTABLE_AND_SEEDED: [&str; 5] = [
        "Country",
        "Region",
        "Locality",
        "PointAddress",
        "PointOfInterest",
    ];
    const SELECTABLE_AND_NOT_SEEDED: [&str; 5] = [
        "PostalCode",
        "Intersection",
        "Street",
        "InterpolatedAddress",
        "SecondaryAddress",
    ];
    /// Levels the catalog seeds and `PlaceType` names, which the geocode filter's
    /// own enum cannot name: they are REPORTED, not selected.
    const SEEDED_AND_NOT_SELECTABLE: [&str; 2] = ["SubRegion", "District"];

    let emulator = Emulator::new();
    let mut reported: Vec<String> = Vec::new();
    for query in ["Washington", "Seattle", "New York", "France"] {
        let unfiltered = emulator
            .post_ok(
                query,
                "/v2/geocode",
                &json!({"QueryText": query, "MaxResults": 100}),
            )
            .await;
        let all = items(&unfiltered);
        reported.extend(all.iter().map(|item| text(item, "PlaceType")));

        for place_type in SELECTABLE_AND_SEEDED {
            let case = format!("{query}-{place_type}");
            let expected: Vec<String> = all
                .iter()
                .filter(|item| text(item, "PlaceType") == place_type)
                .map(|item| text(item, "PlaceId"))
                .collect();
            let body = emulator
                .post_ok(
                    &case,
                    "/v2/geocode",
                    &json!({
                        "QueryText": query,
                        "MaxResults": 100,
                        "Filter": {"IncludePlaceTypes": [place_type]},
                    }),
                )
                .await;
            assert_eq!(
                place_ids(&body),
                expected,
                "case {case}: the filtered page must be exactly the unfiltered items of \
                 that type, got {:?}",
                titles(&body)
            );
            for item in items(&body) {
                assert_eq!(
                    text(&item, "PlaceType"),
                    place_type,
                    "case {case}: every item must carry the requested PlaceType, got {:?}",
                    text(&item, "Title")
                );
            }
        }

        for place_type in SELECTABLE_AND_NOT_SEEDED {
            let case = format!("{query}-{place_type}");
            let body = emulator
                .post_ok(
                    &case,
                    "/v2/geocode",
                    &json!({
                        "QueryText": query,
                        "MaxResults": 100,
                        "Filter": {"IncludePlaceTypes": [place_type]},
                    }),
                )
                .await;
            assert!(
                items(&body).is_empty(),
                "case {case}: the catalog holds no place of this type, so the honest \
                 answer is no items, got {:?}",
                titles(&body)
            );
        }
    }

    for place_type in SELECTABLE_AND_SEEDED
        .into_iter()
        .chain(SEEDED_AND_NOT_SELECTABLE)
    {
        assert!(
            reported.iter().any(|seen| seen == place_type),
            "case reported-{place_type}: the catalog must answer with a place of every \
             level it seeds, got {reported:?}"
        );
    }

    // An ambiguous name answers at several levels at once: the city, the state it
    // shares its name with, and the places inside them.
    let ambiguous = emulator
        .post_ok(
            "ambiguous-name",
            "/v2/geocode",
            &json!({"QueryText": "Washington", "MaxResults": 5}),
        )
        .await;
    let types: Vec<String> = items(&ambiguous)
        .iter()
        .map(|item| text(item, "PlaceType"))
        .collect();
    for expected in ["Region", "Locality"] {
        assert!(
            types.iter().any(|place_type| place_type == expected),
            "case ambiguous-name: expected a {expected} among the first results for an \
             ambiguous name, got {types:?}"
        );
    }
}

/// A row of the bounding-box table: a box, and the category word searched inside
/// it.
struct BoxRow {
    case: &'static str,
    /// `Filter.BoundingBox`, `[west, south, east, north]`.
    area: [f64; 4],
    query: &'static str,
    /// How many places the box must hold for this query.
    expected: usize,
}

/// `Filter.BoundingBox` keeps exactly the matches whose `Position` lies inside the
/// box: the same query answers with different places in different boxes, and with
/// none where the box holds none.
///
/// The rows differ along the box (a downtown, a neighbourhood, another country, open
/// water) and along the query, and each is cross-checked against the unfiltered
/// result set filtered by the box itself.
#[tokio::test]
async fn a_bounding_box_keeps_the_matches_inside_it() {
    let emulator = Emulator::new();
    let rows = [
        BoxRow {
            case: "downtown-seattle-coffee",
            area: [-122.36, 47.60, -122.33, 47.62],
            query: "coffee",
            expected: 5,
        },
        BoxRow {
            case: "capitol-hill-coffee",
            area: [-122.33, 47.60, -122.30, 47.63],
            query: "coffee",
            expected: 2,
        },
        BoxRow {
            case: "central-paris-coffee",
            area: [2.25, 48.83, 2.40, 48.88],
            query: "coffee",
            expected: 1,
        },
        BoxRow {
            case: "downtown-seattle-tourist-attraction",
            area: [-122.36, 47.60, -122.33, 47.62],
            query: "tourist attraction",
            expected: 1,
        },
        BoxRow {
            case: "open-water-coffee",
            area: [-40.0, -40.0, -30.0, -30.0],
            query: "coffee",
            expected: 0,
        },
    ];

    for row in rows {
        // What the query matches anywhere, so the box can be checked against the
        // set it is selecting from.
        let everywhere = emulator
            .post_ok(
                row.case,
                "/v2/search-text",
                &json!({"QueryText": row.query, "MaxResults": 100}),
            )
            .await;
        let inside: Vec<String> = items(&everywhere)
            .iter()
            .filter(|item| {
                let place = position(item);
                place.len() == 2
                    && place[0] >= row.area[0]
                    && place[0] <= row.area[2]
                    && place[1] >= row.area[1]
                    && place[1] <= row.area[3]
            })
            .map(|item| text(item, "PlaceId"))
            .collect();

        let body = emulator
            .post_ok(
                row.case,
                "/v2/search-text",
                &json!({
                    "QueryText": row.query,
                    "MaxResults": 100,
                    "Filter": {"BoundingBox": row.area},
                }),
            )
            .await;
        let returned = place_ids(&body);
        assert_eq!(
            returned.len(),
            row.expected,
            "case {}: expected {} place(s) inside the box, got {:?}",
            row.case,
            row.expected,
            titles(&body)
        );
        assert_eq!(
            returned, inside,
            "case {}: the box must keep exactly the matches inside it, got {:?}",
            row.case,
            titles(&body)
        );
    }
}

/// A row of the radius table: an anchor position, and the radii to compare.
struct RadiusRow {
    case: &'static str,
    anchor: [f64; 2],
    /// Radii in metres, narrowest first (`QueryRadius`, `range 1..21000000`).
    ladder: &'static [i64],
    /// How many places each radius of the ladder must reach: the density the
    /// catalog has to hold around this anchor for a radius to select at all.
    expected: &'static [usize],
}

/// `QueryRadius` SELECTS between the places around a position: a wider radius
/// keeps every place a narrower one returned and reaches further ones, and every
/// reported `Distance` is inside the radius asked for.
///
/// The rows differ along the anchor (a dense city block, a city centre, another
/// country) and along the scale of the ladder, so no single result set satisfies
/// them: the catalog has to hold records at varied distances around each anchor.
#[tokio::test]
async fn widening_the_query_radius_reaches_more_places() {
    let emulator = Emulator::new();
    let rows = [
        RadiusRow {
            // Around the Space Needle, metres apart.
            case: "space-needle-block",
            anchor: [-122.3493, 47.6205],
            ladder: &[20, 40, 85, 2_000],
            expected: &[2, 3, 5, 13],
        },
        RadiusRow {
            case: "seattle-city",
            anchor: [-122.330_062, 47.603_832],
            ladder: &[100, 2_000, 20_000],
            expected: &[2, 9, 17],
        },
        RadiusRow {
            case: "paris-city",
            anchor: [2.352_222, 48.856_613],
            ladder: &[500, 2_000, 10_000],
            expected: &[1, 3, 4],
        },
    ];

    for row in rows {
        let mut previous: Vec<String> = Vec::new();
        let mut counts: Vec<usize> = Vec::new();
        for radius in row.ladder {
            let case = format!("{}-radius-{radius}", row.case);
            let body = emulator
                .post_ok(
                    &case,
                    "/v2/search-nearby",
                    &json!({
                        "QueryPosition": [row.anchor[0], row.anchor[1]],
                        "QueryRadius": radius,
                        "MaxResults": 100,
                    }),
                )
                .await;
            let returned = place_ids(&body);
            for item in items(&body) {
                let reported = item.get("Distance").and_then(Value::as_i64).unwrap_or(0);
                assert!(
                    reported <= *radius,
                    "case {case}: every result must lie inside the radius, got {reported} m \
                     for {:?}",
                    text(&item, "Title")
                );
            }
            for kept in &previous {
                assert!(
                    returned.contains(kept),
                    "case {case}: a wider radius must keep every place a narrower one \
                     returned, got {:?}",
                    titles(&body)
                );
            }
            counts.push(returned.len());
            previous = returned;
        }
        assert!(
            counts.windows(2).all(|pair| pair[0] <= pair[1]),
            "case {}: a wider radius cannot return fewer places, got {counts:?}",
            row.case
        );
        assert_eq!(
            counts,
            row.expected.to_vec(),
            "case {}: expected the radii {:?} to reach {:?} places, got {counts:?}",
            row.case,
            row.ladder,
            row.expected
        );
        assert!(
            counts.windows(2).all(|pair| pair[1] > pair[0]),
            "case {}: every widening step must reach a further place, got {counts:?}",
            row.case
        );
    }
}

// ---------------------------------------------------------------------------
// 3. Page size
// ---------------------------------------------------------------------------

/// `MaxResults` — "an optional limit for the number of results returned in a
/// single call" — is a LIMIT: a page holds as many matches as the catalog has, up
/// to the limit asked for, and the capped page is the prefix of the uncapped one.
///
/// The rows differ along the query (a business chain, a category, a city) and along
/// the operation, so the rule is not read off one result set; each query matches
/// several places, which is what makes a limit observable at all.
#[tokio::test]
async fn max_results_fills_the_page_with_as_many_matches_as_there_are() {
    let emulator = Emulator::new();
    let rows: Vec<(&str, &str, Value)> = vec![
        (
            "chain-biased",
            "/v2/search-text",
            json!({"QueryText": "Starbucks", "BiasPosition": [-122.3493, 47.6205]}),
        ),
        (
            "category",
            "/v2/search-text",
            json!({"QueryText": "coffee"}),
        ),
        (
            "city",
            "/v2/geocode",
            json!({"QueryText": "Seattle"}),
        ),
        (
            "nearby",
            "/v2/search-nearby",
            json!({"QueryPosition": [-122.330_062, 47.603_832], "QueryRadius": 20_000}),
        ),
    ];

    for (case, path, body) in rows {
        let mut uncapped = body.clone();
        uncapped["MaxResults"] = json!(100);
        let whole = emulator.post_ok(case, path, &uncapped).await;
        let all = place_ids(&whole);
        assert!(
            all.len() >= 3,
            "case {case}: this query must match at least three places for a page size to \
             be observable, got {:?}",
            titles(&whole)
        );

        for max_results in [1_usize, 2, 3, all.len(), all.len() + 1] {
            let case = format!("{case}-max-results-{max_results}");
            let mut capped = body.clone();
            capped["MaxResults"] = json!(max_results);
            let page = emulator.post_ok(&case, path, &capped).await;
            let returned = place_ids(&page);
            assert_eq!(
                returned.len(),
                max_results.min(all.len()),
                "case {case}: expected a page of {} items, got {:?}",
                max_results.min(all.len()),
                titles(&page)
            );
            assert_eq!(
                returned,
                all[..returned.len()].to_vec(),
                "case {case}: a capped page must be the prefix of the uncapped result"
            );
        }
    }
}

// ---------------------------------------------------------------------------
// 4. Position resolution
// ---------------------------------------------------------------------------

/// A row of the reverse-geocode table: a position, and what it must resolve to.
struct PositionRow {
    case: &'static str,
    /// `QueryPosition`, `[longitude, latitude]`.
    at: [f64; 2],
    /// `(Title, Locality, Region.Code, Country.Code2)` of the place the position
    /// must resolve to, or `None` when no place covers it.
    expected: Option<(&'static str, &'static str, &'static str, &'static str)>,
}

/// ReverseGeocode answers out of the places that COVER the queried position: every
/// returned place's own extent (`MapView`) contains the query, and a position no
/// place covers answers with an empty `ResultItems` list rather than the nearest
/// record the catalog happens to hold.
///
/// The rows differ along where the position is (landmarks on two continents, a city
/// street, a disputed territory, open ocean at two latitudes), so a result that
/// ignored the position would answer at least one of them with an address in
/// another country.
#[tokio::test]
async fn a_position_resolves_only_to_the_places_that_cover_it() {
    let emulator = Emulator::new();
    let rows = [
        PositionRow {
            case: "statue-of-liberty",
            at: [-74.0445, 40.6892],
            expected: Some(("Statue of Liberty", "New York", "NY", "US")),
        },
        PositionRow {
            case: "space-needle",
            at: [-122.349_358, 47.620_506],
            expected: Some(("Space Needle", "Seattle", "WA", "US")),
        },
        PositionRow {
            case: "golden-gate-bridge",
            at: [-122.478_255, 37.819_929],
            expected: Some(("Golden Gate Bridge", "San Francisco", "CA", "US")),
        },
        PositionRow {
            case: "eiffel-tower",
            at: [2.294_481, 48.858_370],
            expected: Some(("Tour Eiffel", "Paris", "IDF", "FR")),
        },
        PositionRow {
            // Inland Crimea: the rural district covering it is the finest place
            // that does, named in the entry's own language.
            case: "crimea",
            at: [33.958_76, 45.468_24],
            expected: Some(("Первомайський район, Україна", "Первомайський район", "43", "UA")),
        },
        PositionRow {
            case: "south-atlantic",
            at: [-30.0, -40.0],
            expected: None,
        },
        PositionRow {
            case: "antarctic-ocean",
            at: [0.0, -85.0],
            expected: None,
        },
    ];

    for row in rows {
        let body = emulator
            .post_ok(
                row.case,
                "/v2/reverse-geocode",
                &json!({"QueryPosition": [row.at[0], row.at[1]], "MaxResults": 1}),
            )
            .await;
        let returned = items(&body);
        let Some((title, locality, region, country)) = row.expected else {
            assert!(
                returned.is_empty(),
                "case {}: a position no place covers must answer with no items, got {:?}",
                row.case,
                titles(&body)
            );
            continue;
        };
        let item = returned.first().cloned().unwrap_or(Value::Null);
        assert_eq!(
            (
                text(&item, "Title"),
                text(&address(&item), "Locality"),
                address_part(&item, "Region", "Code"),
                address_part(&item, "Country", "Code2"),
            ),
            (
                title.to_string(),
                locality.to_string(),
                region.to_string(),
                country.to_string(),
            ),
            "case {}: expected the place at the queried position, got {:?}",
            row.case,
            address(&item)
        );
        // The rule itself: the place REPORTED covers the position asked about.
        let view = map_view(&item);
        assert!(
            view.len() == 4
                && row.at[0] >= view[0]
                && row.at[0] <= view[2]
                && row.at[1] >= view[1]
                && row.at[1] <= view[3],
            "case {}: the resolved place's own extent must contain the queried \
             position, got MapView {view:?} for {:?}",
            row.case,
            row.at
        );
    }
}

// ---------------------------------------------------------------------------
// 5. PoliticalView, and how a refusal is worded
// ---------------------------------------------------------------------------

/// A `PoliticalView` is accepted for ANY country the modeled `CountryCode` names —
/// the member is a point of view on the answer, not a place in the catalog — and is
/// echoed on every result item in the alpha-3 form the items model
/// (`CountryCode3`, `pattern ^[A-Z]{3}$`), whichever accepted form it was asked
/// with.
///
/// The rows are both accepted forms of several countries, including ones the
/// catalog holds no place in at all.
#[tokio::test]
async fn any_country_is_an_accepted_political_view_and_is_echoed_in_alpha_three() {
    let emulator = Emulator::new();
    for (case, requested, expected) in [
        ("alpha-2-us", "US", "USA"),
        ("alpha-3-us", "USA", "USA"),
        ("alpha-2-fr", "FR", "FRA"),
        ("alpha-2-ru", "RU", "RUS"),
        ("alpha-3-ru", "RUS", "RUS"),
        ("alpha-2-ua", "UA", "UKR"),
        ("alpha-3-ua", "UKR", "UKR"),
        // Countries the catalog holds no place in: a political view is still a
        // point of view the request may take.
        ("alpha-3-jp", "JPN", "JPN"),
        ("alpha-2-jp", "JP", "JPN"),
        ("alpha-3-in", "IND", "IND"),
        ("alpha-2-ma", "MA", "MAR"),
    ] {
        for (operation, path, body) in [
            (
                "Geocode",
                "/v2/geocode",
                json!({"QueryText": "Space Needle", "PoliticalView": requested}),
            ),
            (
                "SearchText",
                "/v2/search-text",
                json!({"QueryText": "Space Needle", "PoliticalView": requested}),
            ),
            (
                "ReverseGeocode",
                "/v2/reverse-geocode",
                json!({
                    "QueryPosition": [-122.349_358, 47.620_506],
                    "MaxResults": 1,
                    "PoliticalView": requested,
                }),
            ),
            (
                "SearchNearby",
                "/v2/search-nearby",
                json!({
                    "QueryPosition": [-122.349_358, 47.620_506],
                    "QueryRadius": 100,
                    "PoliticalView": requested,
                }),
            ),
        ] {
            let case = format!("{case}-{operation}");
            let response = emulator.post_ok(&case, path, &body).await;
            let returned = items(&response);
            assert!(
                !returned.is_empty(),
                "case {case}: a political view must not empty the result set"
            );
            for item in returned {
                assert_eq!(
                    text(&item, "PoliticalView"),
                    expected,
                    "case {case}: expected the view echoed as {expected}, got {:?}",
                    text(&item, "PoliticalView")
                );
            }
        }
    }
}

/// A row of the political-attribution table: the view asked for, and the country
/// the disputed position is attributed to under it.
struct AttributionRow {
    case: &'static str,
    /// `PoliticalView`, or `None` for a request that asks for no view.
    view: Option<&'static str>,
    /// `Address.Country.Code2` and `Country.Name` the result must carry.
    country: (&'static str, &'static str),
}

/// A `PoliticalView` REATTRIBUTES the places a territorial claim is unresolved
/// over — "to represent unresolved territorial claims through the point of view of
/// the specified country" — and leaves every other place as it is.
///
/// The rows are the views that claim the territory and one that does not, plus the
/// same views applied to an undisputed place, which must answer alike under all of
/// them. Each attribution's country is named in that attribution's OWN language,
/// because no `Language` is asked for and the entry's own is the fallback.
#[tokio::test]
async fn a_political_view_reattributes_only_the_disputed_places() {
    /// A position inland in Crimea, which the catalog holds a region record for.
    const DISPUTED: [f64; 2] = [33.958_76, 45.468_24];
    /// An undisputed position: no view changes what covers it.
    const UNDISPUTED: [f64; 2] = [-122.349_358, 47.620_506];

    let emulator = Emulator::new();
    let rows = [
        AttributionRow {
            case: "no-view",
            view: None,
            country: ("UA", "Україна"),
        },
        AttributionRow {
            case: "ukrainian-view-alpha3",
            view: Some("UKR"),
            country: ("UA", "Україна"),
        },
        AttributionRow {
            case: "ukrainian-view-alpha2",
            view: Some("UA"),
            country: ("UA", "Україна"),
        },
        AttributionRow {
            case: "russian-view-alpha3",
            view: Some("RUS"),
            country: ("RU", "Россия"),
        },
        AttributionRow {
            case: "russian-view-alpha2",
            view: Some("RU"),
            country: ("RU", "Россия"),
        },
        AttributionRow {
            // A third country's view takes no side the record knows of, so the
            // default attribution stands.
            case: "japanese-view",
            view: Some("JPN"),
            country: ("UA", "Україна"),
        },
    ];

    for row in rows {
        for (label, at, expected) in [
            ("disputed", DISPUTED, row.country),
            ("undisputed", UNDISPUTED, ("US", "United States")),
        ] {
            let case = format!("{}-{label}", row.case);
            let mut body = json!({"QueryPosition": [at[0], at[1]], "MaxResults": 1});
            if let Some(view) = row.view {
                body["PoliticalView"] = json!(view);
            }
            let response = emulator.post_ok(&case, "/v2/reverse-geocode", &body).await;
            let item = items(&response).first().cloned().unwrap_or(Value::Null);
            assert_eq!(
                (
                    address_part(&item, "Country", "Code2"),
                    address_part(&item, "Country", "Name"),
                ),
                (expected.0.to_string(), expected.1.to_string()),
                "case {case}: expected the position attributed to {:?}, got {:?}",
                expected,
                address(&item)
            );
            assert!(
                text(&address(&item), "Label").ends_with(expected.1),
                "case {case}: the assembled label must name the attributed country, \
                 got {:?}",
                text(&address(&item), "Label")
            );
        }
    }
}

/// A row of the refusal table: a request outside the contract, and the sentence the
/// service words that refusal with.
struct MessageRow {
    case: &'static str,
    method: &'static str,
    path: &'static str,
    body: Option<Value>,
    /// The expected `message`: the single-quoted member at fault and the rule it
    /// broke, or the alternatives a request had to satisfy one of.
    expected: &'static str,
}

/// Every refusal is the modeled `ValidationException` (HTTP 400) worded the way
/// geo-places words one: the single-quoted name of the member at fault followed by
/// the rule it broke, derived from the request and the member's modeled constraint
/// — never the generic constraint-validator sentence, and never per-call-site
/// prose.
///
/// The rows span the constraint KINDS and both the paths a refusal is found on:
/// inside a handler (an unresolvable id, an unusable cursor, a rule over several
/// members) and at the boundary before any handler runs (a `@pattern`, both ends of
/// a `@range`, a `@length`, an absent `@required` member).
#[tokio::test]
async fn a_refusal_names_the_member_at_fault_and_the_rule_it_broke() {
    let emulator = Emulator::new();
    let rows = vec![
        MessageRow {
            case: "geocode-no-query",
            method: "POST",
            path: "/v2/geocode",
            body: Some(json!({"MaxResults": 5})),
            expected: "At least one of the following fields must be set: 'QueryText', \
                       'QueryComponents'.",
        },
        MessageRow {
            case: "search-text-no-query",
            method: "POST",
            path: "/v2/search-text",
            body: Some(json!({"MaxResults": 5})),
            expected: "Exactly one of the following fields must be set: 'QueryId', \
                       'QueryText'.",
        },
        MessageRow {
            case: "get-place-unknown-id",
            method: "GET",
            path: "/v2/place/NOTAPLACEIDTHISSERVICEEVERISSUED00000000",
            body: None,
            expected: "'PlaceId' must be a valid ID.",
        },
        MessageRow {
            case: "search-nearby-garbage-next-token",
            method: "POST",
            path: "/v2/search-nearby",
            body: Some(json!({
                "QueryPosition": [-122.330_062, 47.603_832],
                "NextToken": "not-a-real-next-token",
            })),
            expected: "'NextToken' must be a valid token.",
        },
        MessageRow {
            case: "search-text-garbage-next-token",
            method: "POST",
            path: "/v2/search-text",
            body: Some(json!({
                "QueryText": "Seattle",
                "NextToken": "not-a-real-next-token",
                // SearchText requires a search area, so the row names one that
                // excludes nothing and the cursor is what it is refused on.
                "Filter": {"BoundingBox": [-180.0, -90.0, 180.0, 90.0]},
            })),
            expected: "'NextToken' must be a valid token.",
        },
        MessageRow {
            // `PoliticalView` is `CountryCode`, `@pattern ^([A-Z]{2}|[A-Z]{3})$`.
            case: "geocode-political-view-lowercase",
            method: "POST",
            path: "/v2/geocode",
            body: Some(json!({"QueryText": "Seattle, WA", "PoliticalView": "us"})),
            expected: "'PoliticalView' must match regex ^([A-Z]{2}|[A-Z]{3})$",
        },
        MessageRow {
            // `QueryRadius` is `DistanceMeters`, `@range 1..21000000`.
            case: "reverse-geocode-radius-below-range",
            method: "POST",
            path: "/v2/reverse-geocode",
            body: Some(json!({
                "QueryPosition": [-122.3493, 47.6205],
                "QueryRadius": 0,
            })),
            expected: "'QueryRadius' must not be less than 1",
        },
        MessageRow {
            case: "reverse-geocode-radius-above-range",
            method: "POST",
            path: "/v2/reverse-geocode",
            body: Some(json!({
                "QueryPosition": [-122.3493, 47.6205],
                "QueryRadius": 21_000_001_i64,
            })),
            expected: "'QueryRadius' must not be greater than 21000000",
        },
        MessageRow {
            // `MaxResults` is `@range 1..100`.
            case: "geocode-max-results-below-range",
            method: "POST",
            path: "/v2/geocode",
            body: Some(json!({"QueryText": "Seattle", "MaxResults": 0})),
            expected: "'MaxResults' must not be less than 1",
        },
        MessageRow {
            case: "geocode-max-results-above-range",
            method: "POST",
            path: "/v2/geocode",
            body: Some(json!({"QueryText": "Seattle", "MaxResults": 101})),
            expected: "'MaxResults' must not be greater than 100",
        },
        MessageRow {
            // `Language` is `LanguageTag`, `@length 2..35`.
            case: "geocode-language-too-short",
            method: "POST",
            path: "/v2/geocode",
            body: Some(json!({"QueryText": "Seattle", "Language": "e"})),
            expected: "'Language' must have a length of at least 2",
        },
        MessageRow {
            // `QueryPosition` is `Position`, `@length 2..2`.
            case: "reverse-geocode-one-element-position",
            method: "POST",
            path: "/v2/reverse-geocode",
            body: Some(json!({"QueryPosition": [-122.3493]})),
            expected: "'QueryPosition' must have a length of at least 2",
        },
        MessageRow {
            case: "reverse-geocode-three-element-position",
            method: "POST",
            path: "/v2/reverse-geocode",
            body: Some(json!({"QueryPosition": [-122.3493, 47.6205, 10.0]})),
            expected: "'QueryPosition' must have a length of at most 2",
        },
        MessageRow {
            // `QueryPosition` is `@required`.
            case: "search-nearby-without-position",
            method: "POST",
            path: "/v2/search-nearby",
            body: Some(json!({"QueryRadius": 100})),
            expected: "'QueryPosition' is a required field",
        },
        MessageRow {
            // Well formed against the pattern, but not a country ISO 3166-1
            // assigns, so no alpha-3 form of it exists to echo.
            case: "geocode-political-view-not-a-country",
            method: "POST",
            path: "/v2/geocode",
            body: Some(json!({"QueryText": "Seattle", "PoliticalView": "ZZ"})),
            expected: "'PoliticalView' must be an ISO 3166-1 alpha-2 or alpha-3 country code.",
        },
    ];

    for row in rows {
        let call = match row.method {
            "GET" => emulator.get(row.path).await,
            _ => {
                emulator
                    .post(row.path, row.body.as_ref().unwrap_or(&Value::Null))
                    .await
            }
        };
        assert_eq!(
            call.status, 400,
            "case {}: expected HTTP 400, got {} with {}",
            row.case,
            call.status,
            String::from_utf8_lossy(&call.body)
        );
        assert_eq!(
            call.error_code(),
            "ValidationException",
            "case {}: expected the modeled ValidationException, got {:?}",
            row.case,
            call.error_code()
        );
        assert_eq!(
            message(&call),
            row.expected,
            "case {}: expected the message {:?}, got {:?}",
            row.case,
            row.expected,
            message(&call)
        );
    }

    // A request inside the contract is still answered, so the table above is not
    // refusing everything.
    let call = emulator
        .post(
            "/v2/reverse-geocode",
            &json!({"QueryPosition": [-122.3493, 47.6205], "QueryRadius": 1}),
        )
        .await;
    assert_success("control-inside-the-contract", &call);
}

// ---------------------------------------------------------------------------
// 6. The `ValidationException` envelope every refusal carries
// ---------------------------------------------------------------------------

/// The error code every refusal this service serves is named by, in the body's
/// `__type` and in the `x-amzn-errortype` header restJson1 resolves the error
/// shape from: its own modeled `ValidationException` (`@httpError 400`).
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// `ValidationExceptionReason` values, from the model's enum of the same name
/// (its value set is the crate's generated `VALIDATION_EXCEPTION_REASON_VALUES`).
const REASON_MISSING: &str = "Missing";
/// See [`REASON_MISSING`].
const REASON_FIELD_VALIDATION_FAILED: &str = "FieldValidationFailed";

/// A whole-world `Filter.BoundingBox`: a search area that excludes nothing.
const WORLD_BOX: [f64; 4] = [-180.0, -90.0, 180.0, 90.0];

/// A `Filter.Circle` big enough to exclude nothing, for a row that only has to
/// SET the member.
fn any_circle() -> Value {
    json!({"Center": [0.0, 0.0], "Radius": 21_000_000_i64})
}

/// `ValidationException$Reason`, bound to the JSON member `reason` (`jsonName`).
fn reason(call: &Call) -> String {
    text(&call.json(), "reason")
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

/// Assert the whole refusal envelope of one case: status, error code (header and
/// body), message, reason, and the `FieldList` as `(name, message)` pairs.
fn assert_refusal(
    case: &str,
    call: &Call,
    expected_reason: &str,
    expected_message: &str,
    expected_fields: &[(String, String)],
) {
    assert_eq!(
        call.status,
        400,
        "case {case}: expected HTTP 400, got {} with {}",
        call.status,
        String::from_utf8_lossy(&call.body)
    );
    assert_eq!(
        call.header("x-amzn-errortype"),
        VALIDATION_EXCEPTION,
        "case {case}: expected the x-amzn-errortype header to name the error shape, \
         got {:?}",
        call.header("x-amzn-errortype")
    );
    assert_eq!(
        call.error_code(),
        VALIDATION_EXCEPTION,
        "case {case}: expected the modeled ValidationException, got {:?}",
        call.error_code()
    );
    assert_eq!(
        message(call),
        expected_message,
        "case {case}: expected the message {expected_message:?}, got {:?}",
        message(call)
    );
    assert_eq!(
        reason(call),
        expected_reason,
        "case {case}: expected reason {expected_reason:?}, got {:?}",
        reason(call)
    );
    assert_eq!(
        field_list(call),
        expected_fields,
        "case {case}: expected the field list {expected_fields:?}, got {:?}",
        field_list(call)
    );
}

/// A row of the envelope table: a request outside the contract, and the whole
/// `ValidationException` it must answer with. Every entry of the `FieldList`
/// repeats the top-level message, so a row names only the members it lists.
struct EnvelopeRow {
    case: &'static str,
    method: &'static str,
    path: &'static str,
    body: Option<Value>,
    reason: &'static str,
    expected: &'static str,
    fields: &'static [&'static str],
}

/// EVERY refusal carries all three `ValidationException` members: the `Message`,
/// the `Reason` the model marks `@required`, and the `FieldList` it also marks
/// `@required` — naming the member at fault once per violated rule — whether the
/// violation was found at the framework boundary or inside a handler.
///
/// The rows span the constraint KINDS the model declares (an absent `@required`
/// member, both ends of a `@range`, a `@length`, a `@pattern`, a value outside an
/// enumerated type, an enumerated type reached through a list) across every
/// operation that declares one, so a refusal stated for one member cannot be a
/// per-call-site special case. An absent required member is the one row class
/// reported under `Missing`; every other kind is a field validation failure.
#[tokio::test]
async fn every_refusal_carries_the_reason_and_the_field_list_the_model_requires() {
    let emulator = Emulator::new();
    let rows = vec![
        EnvelopeRow {
            // `SuggestRequest$QueryText` is `@required`.
            case: "suggest-without-query-text",
            method: "POST",
            path: "/v2/suggest",
            body: Some(json!({"MaxResults": 5})),
            reason: REASON_MISSING,
            expected: "'QueryText' is a required field",
            fields: &["QueryText"],
        },
        EnvelopeRow {
            // `SearchNearbyRequest$QueryPosition` is `@required`: the same rule on
            // another operation and another member.
            case: "search-nearby-without-query-position",
            method: "POST",
            path: "/v2/search-nearby",
            body: Some(json!({"QueryRadius": 100})),
            reason: REASON_MISSING,
            expected: "'QueryPosition' is a required field",
            fields: &["QueryPosition"],
        },
        EnvelopeRow {
            // `AutocompleteRequest$MaxResults` is `@range 1..20` — its own ceiling,
            // lower than its siblings'.
            case: "autocomplete-max-results-above-range",
            method: "POST",
            path: "/v2/autocomplete",
            body: Some(json!({"QueryText": "Space", "MaxResults": 21})),
            reason: REASON_FIELD_VALIDATION_FAILED,
            expected: "'MaxResults' must not be greater than 20",
            fields: &["MaxResults"],
        },
        EnvelopeRow {
            // `SearchTextRequest$MaxResults` is `@range 1..100`.
            case: "search-text-max-results-below-range",
            method: "POST",
            path: "/v2/search-text",
            body: Some(json!({"QueryText": "Space", "MaxResults": 0})),
            reason: REASON_FIELD_VALIDATION_FAILED,
            expected: "'MaxResults' must not be less than 1",
            fields: &["MaxResults"],
        },
        EnvelopeRow {
            // `SuggestRequest$MaxQueryRefinements` is `@range 1..10`.
            case: "suggest-max-query-refinements-above-range",
            method: "POST",
            path: "/v2/suggest",
            body: Some(json!({"QueryText": "Space", "MaxQueryRefinements": 11})),
            reason: REASON_FIELD_VALIDATION_FAILED,
            expected: "'MaxQueryRefinements' must not be greater than 10",
            fields: &["MaxQueryRefinements"],
        },
        EnvelopeRow {
            // `AutocompleteRequest$IntendedUse` targets `AutocompleteIntendedUse`,
            // whose only value is `SingleUse`: `Storage` is a value a SIBLING
            // operation's enum accepts, so the refusal has to name the enum this
            // operation's member targets rather than the value.
            case: "autocomplete-intended-use-outside-its-enum",
            method: "POST",
            path: "/v2/autocomplete",
            body: Some(json!({"QueryText": "Space", "IntendedUse": "Storage"})),
            reason: REASON_FIELD_VALIDATION_FAILED,
            expected: "'IntendedUse' must contain an enumerated value from \
                       AutocompleteIntendedUse",
            fields: &["IntendedUse"],
        },
        EnvelopeRow {
            // `SuggestRequest$TravelMode` targets `SuggestTravelMode`.
            case: "suggest-travel-mode-outside-its-enum",
            method: "POST",
            path: "/v2/suggest",
            body: Some(json!({"QueryText": "Space", "TravelMode": "Hovercraft"})),
            reason: REASON_FIELD_VALIDATION_FAILED,
            expected: "'TravelMode' must contain an enumerated value from SuggestTravelMode",
            fields: &["TravelMode"],
        },
        EnvelopeRow {
            // `GeocodeRequest$AddressNamesMode` targets `GeocodeAddressNamesMode`.
            case: "geocode-address-names-mode-outside-its-enum",
            method: "POST",
            path: "/v2/geocode",
            body: Some(json!({"QueryText": "Seattle", "AddressNamesMode": "Preferred"})),
            reason: REASON_FIELD_VALIDATION_FAILED,
            expected: "'AddressNamesMode' must contain an enumerated value from \
                       GeocodeAddressNamesMode",
            fields: &["AddressNamesMode"],
        },
        EnvelopeRow {
            // An enum reached through a LIST member:
            // `AutocompleteFilter$IncludePlaceTypes` is a list of
            // `AutocompleteFilterPlaceType`. The rule belongs to the list's ELEMENT
            // shape, so the refusal names the element by its zero-based position
            // rather than the list that holds it.
            case: "autocomplete-include-place-type-outside-its-enum",
            method: "POST",
            path: "/v2/autocomplete",
            body: Some(json!({
                "QueryText": "Space",
                "Filter": {"IncludePlaceTypes": ["Continent"]},
            })),
            reason: REASON_FIELD_VALIDATION_FAILED,
            expected: "'Filter.IncludePlaceTypes[0]' must contain an enumerated value from \
                       AutocompleteFilterPlaceType",
            fields: &["Filter.IncludePlaceTypes[0]"],
        },
        EnvelopeRow {
            // `CountryCode` is `@pattern ^([A-Z]{2}|[A-Z]{3})$`.
            case: "suggest-political-view-outside-its-pattern",
            method: "POST",
            path: "/v2/suggest",
            body: Some(json!({"QueryText": "Space", "PoliticalView": "us"})),
            reason: REASON_FIELD_VALIDATION_FAILED,
            expected: "'PoliticalView' must match regex ^([A-Z]{2}|[A-Z]{3})$",
            fields: &["PoliticalView"],
        },
        EnvelopeRow {
            // `LanguageTag` is `@length 2..35`.
            case: "autocomplete-language-too-short",
            method: "POST",
            path: "/v2/autocomplete",
            body: Some(json!({"QueryText": "Space", "Language": "e"})),
            reason: REASON_FIELD_VALIDATION_FAILED,
            expected: "'Language' must have a length of at least 2",
            fields: &["Language"],
        },
        EnvelopeRow {
            // `ReverseGeocodeRequest$QueryRadius` is `@range 1..21000000`.
            case: "reverse-geocode-radius-below-range",
            method: "POST",
            path: "/v2/reverse-geocode",
            body: Some(json!({
                "QueryPosition": [-122.3493, 47.6205],
                "QueryRadius": 0,
            })),
            reason: REASON_FIELD_VALIDATION_FAILED,
            expected: "'QueryRadius' must not be less than 1",
            fields: &["QueryRadius"],
        },
        EnvelopeRow {
            // Found INSIDE a handler rather than at the boundary: an id this
            // service never issued carries the modeled shape just the same.
            case: "get-place-unknown-id",
            method: "GET",
            path: "/v2/place/NOTAPLACEIDTHISSERVICEEVERISSUED00000000",
            body: None,
            reason: "CannotParse",
            expected: "'PlaceId' must be a valid ID.",
            fields: &["PlaceId"],
        },
    ];

    for row in rows {
        let call = match row.method {
            "GET" => emulator.get(row.path).await,
            _ => {
                emulator
                    .post(row.path, row.body.as_ref().unwrap_or(&Value::Null))
                    .await
            }
        };
        let expected_fields: Vec<(String, String)> = row
            .fields
            .iter()
            .map(|name| ((*name).to_string(), row.expected.to_string()))
            .collect();
        assert_refusal(row.case, &call, row.reason, row.expected, &expected_fields);
    }
}

/// A row of the search-area table: which members of the group the request set, and
/// what the operation answers.
struct AreaRow {
    case: &'static str,
    path: &'static str,
    /// `BiasPosition`, `Filter.BoundingBox`, `Filter.Circle`, in the group's order.
    set: [bool; 3],
    /// `None` when the operation answers the request rather than refusing it.
    expected: Option<&'static str>,
}

/// The `BiasPosition` / `Filter.BoundingBox` / `Filter.Circle` group is refused
/// with a message naming the WHOLE group and a `FieldList` naming only the members
/// the request actually set — and with the sentence the operation's own arity calls
/// for: SearchText and Suggest word it as a requirement, Autocomplete, which does
/// not require a search area, as a permission.
///
/// The rows are every combination of the group an operation can be sent (none, each
/// pair, all three) on each of the three operations that declare it, so no row's
/// outcome can come from matching one recorded request's shape.
#[tokio::test]
async fn an_area_refusal_names_the_group_and_only_the_members_the_request_set() {
    const ONLY_ONE: &str = "Only one of the following fields may be set: 'BiasPosition', \
                            'Filter.BoundingBox', 'Filter.Circle'.";
    const EXACTLY_ONE: &str = "Exactly one of the following fields must be set: \
                               'BiasPosition', 'Filter.BoundingBox', 'Filter.Circle'.";

    let emulator = Emulator::new();
    let rows = [
        // Autocomplete: the group is exclusive but not required.
        AreaRow {
            case: "autocomplete-none",
            path: "/v2/autocomplete",
            set: [false, false, false],
            expected: None,
        },
        AreaRow {
            case: "autocomplete-bias-and-box",
            path: "/v2/autocomplete",
            set: [true, true, false],
            expected: Some(ONLY_ONE),
        },
        AreaRow {
            case: "autocomplete-bias-and-circle",
            path: "/v2/autocomplete",
            set: [true, false, true],
            expected: Some(ONLY_ONE),
        },
        AreaRow {
            case: "autocomplete-box-and-circle",
            path: "/v2/autocomplete",
            set: [false, true, true],
            expected: Some(ONLY_ONE),
        },
        AreaRow {
            case: "autocomplete-all-three",
            path: "/v2/autocomplete",
            set: [true, true, true],
            expected: Some(ONLY_ONE),
        },
        // SearchText: "Exactly one of the following fields must be set"
        // (`SearchTextRequest$BiasPosition`), so none is as wrong as two.
        AreaRow {
            case: "search-text-none",
            path: "/v2/search-text",
            set: [false, false, false],
            expected: Some(EXACTLY_ONE),
        },
        AreaRow {
            case: "search-text-bias-only",
            path: "/v2/search-text",
            set: [true, false, false],
            expected: None,
        },
        AreaRow {
            case: "search-text-box-only",
            path: "/v2/search-text",
            set: [false, true, false],
            expected: None,
        },
        AreaRow {
            case: "search-text-circle-only",
            path: "/v2/search-text",
            set: [false, false, true],
            expected: None,
        },
        AreaRow {
            case: "search-text-bias-and-box",
            path: "/v2/search-text",
            set: [true, true, false],
            expected: Some(EXACTLY_ONE),
        },
        AreaRow {
            case: "search-text-box-and-circle",
            path: "/v2/search-text",
            set: [false, true, true],
            expected: Some(EXACTLY_ONE),
        },
        AreaRow {
            case: "search-text-all-three",
            path: "/v2/search-text",
            set: [true, true, true],
            expected: Some(EXACTLY_ONE),
        },
        // Suggest: the recorded refusal for this group is worded as SearchText's.
        AreaRow {
            case: "suggest-none",
            path: "/v2/suggest",
            set: [false, false, false],
            expected: None,
        },
        AreaRow {
            case: "suggest-bias-and-circle",
            path: "/v2/suggest",
            set: [true, false, true],
            expected: Some(EXACTLY_ONE),
        },
        AreaRow {
            case: "suggest-bias-and-box",
            path: "/v2/suggest",
            set: [true, true, false],
            expected: Some(EXACTLY_ONE),
        },
        AreaRow {
            case: "suggest-all-three",
            path: "/v2/suggest",
            set: [true, true, true],
            expected: Some(EXACTLY_ONE),
        },
    ];

    for row in rows {
        let mut body = json!({"QueryText": "Space Needle"});
        let members = body.as_object_mut().expect("an object body");
        if row.set[0] {
            members.insert("BiasPosition".to_string(), json!([-122.3493, 47.6205]));
        }
        let mut filter = json!({});
        let filter_members = filter.as_object_mut().expect("an object filter");
        if row.set[1] {
            filter_members.insert("BoundingBox".to_string(), json!(WORLD_BOX));
        }
        if row.set[2] {
            filter_members.insert("Circle".to_string(), any_circle());
        }
        if !filter_members.is_empty() {
            members.insert("Filter".to_string(), filter);
        }

        let call = emulator.post(row.path, &body).await;
        let Some(expected) = row.expected else {
            assert_success(row.case, &call);
            continue;
        };
        // Only the members the request set, in the group's own order.
        let group = ["BiasPosition", "Filter.BoundingBox", "Filter.Circle"];
        let present: Vec<&str> = group
            .iter()
            .zip(row.set)
            .filter(|(_, set)| *set)
            .map(|(member, _)| *member)
            .collect();
        // A request that set NONE of them could have satisfied the rule through any
        // one of them, so all three are named.
        let named = if present.is_empty() {
            group.to_vec()
        } else {
            present
        };
        let expected_fields: Vec<(String, String)> = named
            .iter()
            .map(|name| ((*name).to_string(), expected.to_string()))
            .collect();
        assert_refusal(
            row.case,
            &call,
            REASON_FIELD_VALIDATION_FAILED,
            expected,
            &expected_fields,
        );
    }
}

/// A row of the enumerated-member table: a request that sets one enum-typed member
/// to a value its target enum does not declare, and the enum shape the refusal must
/// name.
struct EnumRow {
    method: &'static str,
    path: &'static str,
    body: Option<Value>,
    /// The request element the refusal names: the member as the MODEL spells it,
    /// plus the zero-based position of the failing element when the enum is
    /// reached through a list.
    field: &'static str,
    /// The shape the member targets — for a list member, its element shape.
    enumeration: &'static str,
}

/// EVERY enum-typed request member this service declares names the enum SHAPE it
/// targets when a value outside that enumeration is refused — never the permitted
/// value list, and never a generic constraint sentence.
///
/// The rows are one per (operation, member) pair the model declares an enum target
/// for, taken from `smithy_query(query="operation")` for all seven operations plus
/// their `*Filter` shapes: four operations spell `IntendedUse` against FOUR
/// different enums, two spell `TravelMode` against two, and four reach an enum only
/// through a list, so a member-to-enum mapping with a missing or wrong row fails
/// here rather than silently falling back. A member reached through a list is named
/// by the position of the element at fault, which the enum shape is NOT keyed by.
#[tokio::test]
async fn every_enumerated_request_member_names_the_enum_shape_it_targets() {
    /// A value no enum in this model declares, so every row is outside its own.
    const OUTSIDE: &str = "NotAValueThisModelDeclares";

    let emulator = Emulator::new();
    let position = json!([-122.3493, 47.6205]);
    let rows = vec![
        // Autocomplete
        EnumRow {
            method: "POST",
            path: "/v2/autocomplete",
            body: Some(json!({"QueryText": "Space", "IntendedUse": OUTSIDE})),
            field: "IntendedUse",
            enumeration: "AutocompleteIntendedUse",
        },
        EnumRow {
            method: "POST",
            path: "/v2/autocomplete",
            body: Some(json!({"QueryText": "Space", "PostalCodeMode": OUTSIDE})),
            field: "PostalCodeMode",
            enumeration: "PostalCodeMode",
        },
        EnumRow {
            method: "POST",
            path: "/v2/autocomplete",
            body: Some(json!({"QueryText": "Space", "AdditionalFeatures": [OUTSIDE]})),
            field: "AdditionalFeatures[0]",
            enumeration: "AutocompleteAdditionalFeature",
        },
        EnumRow {
            method: "POST",
            path: "/v2/autocomplete",
            body: Some(json!({
                "QueryText": "Space",
                "Filter": {"IncludePlaceTypes": [OUTSIDE]},
            })),
            field: "Filter.IncludePlaceTypes[0]",
            enumeration: "AutocompleteFilterPlaceType",
        },
        // Geocode
        EnumRow {
            method: "POST",
            path: "/v2/geocode",
            body: Some(json!({"QueryText": "Seattle", "IntendedUse": OUTSIDE})),
            field: "IntendedUse",
            enumeration: "GeocodeIntendedUse",
        },
        EnumRow {
            method: "POST",
            path: "/v2/geocode",
            body: Some(json!({"QueryText": "Seattle", "PostalCodeMode": OUTSIDE})),
            field: "PostalCodeMode",
            enumeration: "PostalCodeMode",
        },
        EnumRow {
            method: "POST",
            path: "/v2/geocode",
            body: Some(json!({"QueryText": "Seattle", "AddressNamesMode": OUTSIDE})),
            field: "AddressNamesMode",
            enumeration: "GeocodeAddressNamesMode",
        },
        EnumRow {
            method: "POST",
            path: "/v2/geocode",
            body: Some(json!({"QueryText": "Seattle", "AdditionalFeatures": [OUTSIDE]})),
            field: "AdditionalFeatures[0]",
            enumeration: "GeocodeAdditionalFeature",
        },
        EnumRow {
            method: "POST",
            path: "/v2/geocode",
            body: Some(json!({"QueryText": "Seattle", "AddressTranslations": [OUTSIDE]})),
            field: "AddressTranslations[0]",
            enumeration: "AddressTranslationComponent",
        },
        EnumRow {
            method: "POST",
            path: "/v2/geocode",
            body: Some(json!({
                "QueryText": "Seattle",
                "Filter": {"IncludePlaceTypes": [OUTSIDE]},
            })),
            field: "Filter.IncludePlaceTypes[0]",
            enumeration: "GeocodeFilterPlaceType",
        },
        // GetPlace, whose enum members are bound to the query string.
        EnumRow {
            method: "GET",
            path: "/v2/place/NOTAPLACEID?intended-use=NotAValueThisModelDeclares",
            body: None,
            field: "IntendedUse",
            enumeration: "GetPlaceIntendedUse",
        },
        EnumRow {
            method: "GET",
            path: "/v2/place/NOTAPLACEID?address-names-mode=NotAValueThisModelDeclares",
            body: None,
            field: "AddressNamesMode",
            enumeration: "GetPlaceAddressNamesMode",
        },
        EnumRow {
            method: "GET",
            path: "/v2/place/NOTAPLACEID?additional-features=NotAValueThisModelDeclares",
            body: None,
            field: "AdditionalFeatures[0]",
            enumeration: "GetPlaceAdditionalFeature",
        },
        // ReverseGeocode
        EnumRow {
            method: "POST",
            path: "/v2/reverse-geocode",
            body: Some(json!({"QueryPosition": position, "IntendedUse": OUTSIDE})),
            field: "IntendedUse",
            enumeration: "ReverseGeocodeIntendedUse",
        },
        EnumRow {
            method: "POST",
            path: "/v2/reverse-geocode",
            body: Some(json!({"QueryPosition": position, "AddressNamesMode": OUTSIDE})),
            field: "AddressNamesMode",
            enumeration: "ReverseGeocodeAddressNamesMode",
        },
        EnumRow {
            method: "POST",
            path: "/v2/reverse-geocode",
            body: Some(json!({"QueryPosition": position, "AdditionalFeatures": [OUTSIDE]})),
            field: "AdditionalFeatures[0]",
            enumeration: "ReverseGeocodeAdditionalFeature",
        },
        EnumRow {
            method: "POST",
            path: "/v2/reverse-geocode",
            body: Some(json!({
                "QueryPosition": position,
                "Filter": {"IncludePlaceTypes": [OUTSIDE]},
            })),
            field: "Filter.IncludePlaceTypes[0]",
            enumeration: "ReverseGeocodeFilterPlaceType",
        },
        // SearchNearby
        EnumRow {
            method: "POST",
            path: "/v2/search-nearby",
            body: Some(json!({"QueryPosition": position, "IntendedUse": OUTSIDE})),
            field: "IntendedUse",
            enumeration: "SearchNearbyIntendedUse",
        },
        EnumRow {
            method: "POST",
            path: "/v2/search-nearby",
            body: Some(json!({"QueryPosition": position, "AdditionalFeatures": [OUTSIDE]})),
            field: "AdditionalFeatures[0]",
            enumeration: "SearchNearbyAdditionalFeature",
        },
        // SearchText
        EnumRow {
            method: "POST",
            path: "/v2/search-text",
            body: Some(json!({"QueryText": "Space", "IntendedUse": OUTSIDE})),
            field: "IntendedUse",
            enumeration: "SearchTextIntendedUse",
        },
        EnumRow {
            method: "POST",
            path: "/v2/search-text",
            body: Some(json!({"QueryText": "Space", "TravelMode": OUTSIDE})),
            field: "TravelMode",
            enumeration: "SearchTextTravelMode",
        },
        EnumRow {
            method: "POST",
            path: "/v2/search-text",
            body: Some(json!({"QueryText": "Space", "AdditionalFeatures": [OUTSIDE]})),
            field: "AdditionalFeatures[0]",
            enumeration: "SearchTextAdditionalFeature",
        },
        // Suggest
        EnumRow {
            method: "POST",
            path: "/v2/suggest",
            body: Some(json!({"QueryText": "Space", "IntendedUse": OUTSIDE})),
            field: "IntendedUse",
            enumeration: "SuggestIntendedUse",
        },
        EnumRow {
            method: "POST",
            path: "/v2/suggest",
            body: Some(json!({"QueryText": "Space", "TravelMode": OUTSIDE})),
            field: "TravelMode",
            enumeration: "SuggestTravelMode",
        },
        EnumRow {
            method: "POST",
            path: "/v2/suggest",
            body: Some(json!({"QueryText": "Space", "AdditionalFeatures": [OUTSIDE]})),
            field: "AdditionalFeatures[0]",
            enumeration: "SuggestAdditionalFeature",
        },
    ];

    for row in rows {
        let case = format!("{}-{}", row.path, row.field);
        let call = match row.method {
            "GET" => emulator.get(row.path).await,
            _ => {
                emulator
                    .post(row.path, row.body.as_ref().unwrap_or(&Value::Null))
                    .await
            }
        };
        let expected = format!(
            "'{}' must contain an enumerated value from {}",
            row.field, row.enumeration
        );
        assert_refusal(
            &case,
            &call,
            REASON_FIELD_VALIDATION_FAILED,
            &expected,
            &[(row.field.to_string(), expected.clone())],
        );
    }
}

/// A row of the `QueryId` table: the request, and the `FieldList` it must answer
/// with as `(name, message)` pairs, in the order the response serves them.
struct QueryIdRow {
    case: &'static str,
    body: Value,
    fields: Vec<(String, String)>,
}

/// A `QueryId` resumes a query Suggest already shaped, so a request that sets one
/// may carry no member that would re-shape it: each such member is reported as its
/// OWN pair with `QueryId`, so a caller learns about every field it has to drop —
/// and the id itself is reported beside them when this service never issued it.
///
/// The rows differ along WHICH members accompany the id (one, several, each kind of
/// search area), along whether the id is one this service minted, and along the
/// request that sets neither member of the `QueryId`/`QueryText` group.
#[tokio::test]
async fn a_query_id_is_refused_pairwise_with_every_member_a_resumed_query_cannot_carry() {
    let emulator = Emulator::new();

    // A `QueryId` the service really issued, so the rows below are refused on the
    // members beside it rather than on the id.
    let suggested = emulator
        .post_ok("mint", "/v2/suggest", &json!({"QueryText": "coffee shop"}))
        .await;
    let minted = items(&suggested)
        .iter()
        .filter_map(|item| item.get("Query").map(|query| text(query, "QueryId")))
        .find(|id| !id.is_empty())
        .expect("Suggest mints a QueryId for a query suggestion");

    // The resumed query on its own is answered, and needs no search area: the
    // query it resumes already carries one.
    let resumed = emulator
        .post_ok("query-id-alone", "/v2/search-text", &json!({"QueryId": minted}))
        .await;
    assert!(
        !items(&resumed).is_empty(),
        "case query-id-alone: expected the resumed query to answer with places"
    );

    let pair = |member: &str| {
        format!("Only one of the following fields may be set: 'QueryId', '{member}'.")
    };
    let invalid_id = "'QueryId' must be a valid ID.".to_string();
    let rows: Vec<QueryIdRow> = vec![
        QueryIdRow {
            case: "query-id-with-query-text",
            body: json!({"QueryId": minted, "QueryText": "coffee"}),
            fields: vec![("QueryText".to_string(), pair("QueryText"))],
        },
        QueryIdRow {
            case: "query-id-with-max-results",
            body: json!({"QueryId": minted, "MaxResults": 5}),
            fields: vec![("MaxResults".to_string(), pair("MaxResults"))],
        },
        QueryIdRow {
            case: "query-id-with-bias-position",
            body: json!({"QueryId": minted, "BiasPosition": [-122.3493, 47.6205]}),
            fields: vec![("BiasPosition".to_string(), pair("BiasPosition"))],
        },
        QueryIdRow {
            case: "query-id-with-bounding-box",
            body: json!({"QueryId": minted, "Filter": {"BoundingBox": WORLD_BOX}}),
            fields: vec![("Filter.BoundingBox".to_string(), pair("Filter.BoundingBox"))],
        },
        QueryIdRow {
            case: "query-id-with-circle",
            body: json!({"QueryId": minted, "Filter": {"Circle": any_circle()}}),
            fields: vec![("Filter.Circle".to_string(), pair("Filter.Circle"))],
        },
        QueryIdRow {
            // Every member at once: one entry each, in the order
            // `SearchTextRequest` declares them.
            case: "query-id-with-query-text-max-results-and-bias",
            body: json!({
                "QueryId": minted,
                "QueryText": "coffee",
                "MaxResults": 5,
                "BiasPosition": [-122.3493, 47.6205],
            }),
            fields: vec![
                ("QueryText".to_string(), pair("QueryText")),
                ("MaxResults".to_string(), pair("MaxResults")),
                ("BiasPosition".to_string(), pair("BiasPosition")),
            ],
        },
        QueryIdRow {
            // An id this service never issued, reported BESIDE the conflict: the
            // request is wrong on both counts and is told both.
            case: "unissued-query-id-with-max-results",
            body: json!({"QueryId": "NOTANIDTHISSERVICEEVERISSUED", "MaxResults": 5}),
            fields: vec![
                ("QueryId".to_string(), invalid_id.clone()),
                ("MaxResults".to_string(), pair("MaxResults")),
            ],
        },
    ];

    for row in rows {
        let call = emulator.post("/v2/search-text", &row.body).await;
        // The top-level message is the first of the pairs, in the order
        // `SearchTextRequest` declares the members.
        let first_conflict = row
            .fields
            .iter()
            .find(|(name, _)| name != "QueryId")
            .map(|(_, message)| message.clone())
            .expect("every row conflicts on at least one member");
        assert_refusal(
            row.case,
            &call,
            REASON_FIELD_VALIDATION_FAILED,
            &first_conflict,
            &row.fields,
        );
    }

    // Neither member of the group: the model requires exactly one of them, so the
    // refusal names both as places the request could have satisfied it.
    let call = emulator.post("/v2/search-text", &json!({"MaxResults": 5})).await;
    let expected = "Exactly one of the following fields must be set: 'QueryId', 'QueryText'.";
    assert_refusal(
        "neither-query-id-nor-query-text",
        &call,
        REASON_FIELD_VALIDATION_FAILED,
        expected,
        &[
            ("QueryId".to_string(), expected.to_string()),
            ("QueryText".to_string(), expected.to_string()),
        ],
    );
}
