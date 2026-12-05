// SPDX-License-Identifier: CC0-1.0

//! `AddressNamesMode`: which of the names the catalog holds for an address
//! component a result reports.
//!
//! "Specifies how address names are returned. If not set, the service returns
//! normalized (official) names by default. … When set to `Administrative`, the
//! service returns the official administrative names for address components.
//! `Administrative` currently applies only to addresses in the United States"
//! (`GeocodeRequest$AddressNamesMode`, and the same text on
//! `GetPlaceRequest$AddressNamesMode` and
//! `ReverseGeocodeRequest$AddressNamesMode`).
//!
//! So the member CHOOSES a naming, and the choice shows in the address
//! components: by default a US county comes back as "name for the county or
//! sub-region" (`Address$SubRegion$Name`) — the bare name — and under
//! `Administrative` as the official administrative name of that county, the
//! division word included. Nothing else about the response changes with it.
//!
//! Each test is a TABLE whose rows differ along what the rule generalises over —
//! the country of the address, whether its sub-region carries a division word, the
//! granularity of the place, the language the text is rendered in, and the
//! operation that reports the address — rather than along one request.

use serde_json::{json, Value};

use crate::places_catalog::{items, text, Emulator, Place};
use crate::result_item_composition::address;

/// The `AddressNamesMode` value that asks for administrative names, as the model's
/// `GetPlaceAddressNamesMode` / `ReverseGeocodeAddressNamesMode` /
/// `GeocodeAddressNamesMode` enums spell it.
const ADMINISTRATIVE: &str = "Administrative";

/// One row of the naming table: a place in the catalog, and the sub-region name it
/// reports under each naming.
struct NamingRow {
    case: &'static str,
    /// The place the row reads, by its catalog name and `PlaceType` (the catalog
    /// holds some names at more than one level).
    place: (&'static str, &'static str),
    /// `Language` the row asks the text to be rendered in, where it asks for one.
    language: Option<&'static str>,
    /// `Address.SubRegion.Name` with no `AddressNamesMode`: the normalized name.
    normalized: &'static str,
    /// `Address.SubRegion.Name` under `AddressNamesMode: Administrative`.
    administrative: &'static str,
}

/// The rows: every kind of sub-region the catalog holds, in three countries.
///
/// SOURCE of the names: the catalog's own seeded areas (`us_area` with `county()`
/// or `bare_sub_region()`, and the French and Ukrainian records, in
/// `crate::state`'s seed). A US county is held as `(bare name, division word)`, so
/// its administrative name is the two written together; an area the seed holds
/// under no division word, and any area outside the United States, has one name
/// only.
fn rows() -> Vec<NamingRow> {
    vec![
        NamingRow {
            case: "us-county-point-of-interest",
            place: ("Space Needle", "PointOfInterest"),
            language: None,
            normalized: "King",
            administrative: "King County",
        },
        NamingRow {
            case: "us-county-city-district",
            place: ("Capitol Hill", "District"),
            language: None,
            normalized: "King",
            administrative: "King County",
        },
        NamingRow {
            case: "us-county-the-sub-region-itself",
            place: ("King County", "SubRegion"),
            language: None,
            normalized: "King",
            administrative: "King County",
        },
        NamingRow {
            case: "us-county-point-address",
            place: ("400 Broad Street", "PointAddress"),
            language: None,
            normalized: "King",
            administrative: "King County",
        },
        NamingRow {
            case: "us-county-named-like-its-locality",
            place: ("Empire State Building", "PointOfInterest"),
            language: None,
            normalized: "New York",
            administrative: "New York County",
        },
        NamingRow {
            case: "us-county-named-unlike-its-locality",
            place: ("Lamar County", "SubRegion"),
            language: None,
            normalized: "Lamar",
            administrative: "Lamar County",
        },
        NamingRow {
            case: "us-county-in-another-region",
            place: ("Golden Gate Bridge", "PointOfInterest"),
            language: None,
            normalized: "San Francisco",
            administrative: "San Francisco County",
        },
        NamingRow {
            // A federal district is its own county-equivalent under no division
            // word, so its administrative name IS its bare name.
            case: "us-sub-region-with-no-division-word",
            place: ("White House", "PointOfInterest"),
            language: None,
            normalized: "District of Columbia",
            administrative: "District of Columbia",
        },
        NamingRow {
            // "Administrative currently applies only to addresses in the United
            // States".
            case: "non-us-address",
            place: ("Tour Eiffel", "PointOfInterest"),
            language: None,
            normalized: "Paris",
            administrative: "Paris",
        },
        NamingRow {
            case: "non-us-address-in-another-script",
            place: ("Сімферополь", "Locality"),
            language: None,
            normalized: "Автономна Республіка Крим",
            administrative: "Автономна Республіка Крим",
        },
        NamingRow {
            // The naming is chosen on top of the language rendering, not instead
            // of it: a non-US address keeps the name the requested language gives
            // it under either naming.
            case: "non-us-address-rendered-in-another-language",
            place: ("Сімферополь", "Locality"),
            language: Some("en"),
            normalized: "Autonomous Republic of Crimea",
            administrative: "Autonomous Republic of Crimea",
        },
    ]
}

/// The catalog record a row names.
fn seeded(emulator: &Emulator, (name, place_type): (&str, &str)) -> Place {
    emulator
        .catalog()
        .into_iter()
        .find(|place| place.name == name && place.place_type == place_type)
        .unwrap_or_else(|| panic!("case fixture: the catalog seeds {name:?} as a {place_type}"))
}

/// `Address.SubRegion.Name` of one result item or GetPlace body, or the empty
/// string where the place has no sub-region.
fn sub_region_name(item: &Value) -> String {
    address(item)
        .get("SubRegion")
        .map(|sub_region| text(sub_region, "Name"))
        .unwrap_or_default()
}

/// `Address.SubRegion.Name` overwritten with `name`: the one member the naming is
/// allowed to change, so that two bodies differing in nothing else compare equal.
fn with_sub_region_name(item: &Value, name: &str) -> Value {
    let mut rewritten = item.clone();
    if let Some(sub_region) = rewritten
        .get_mut("Address")
        .and_then(|address| address.get_mut("SubRegion"))
    {
        sub_region["Name"] = json!(name);
    }
    rewritten
}

/// GetPlace reports the sub-region under the naming the request's
/// `AddressNamesMode` asks for — the bare name by default, the official
/// administrative name of a US county under `Administrative` — and changes NOTHING
/// else in the response.
#[tokio::test]
async fn get_place_names_the_address_components_as_address_names_mode_asks() {
    let emulator = Emulator::new();
    for row in rows() {
        let place = seeded(&emulator, row.place);
        // `Language` rides the same query string as `AddressNamesMode`, so the two
        // calls differ in the naming alone.
        let language = row
            .language
            .map(|language| format!("language={language}"))
            .unwrap_or_default();
        let asked: Vec<&str> = ["address-names-mode=Administrative", &language]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect();
        let defaulted = emulator
            .get_ok(row.case, &format!("/v2/place/{}?{language}", place.place_id))
            .await;
        let administrative = emulator
            .get_ok(
                row.case,
                &format!("/v2/place/{}?{}", place.place_id, asked.join("&")),
            )
            .await;

        assert_eq!(
            sub_region_name(&defaulted),
            row.normalized,
            "case {}: with no AddressNamesMode the sub-region is the normalized name, got {:?}",
            row.case,
            sub_region_name(&defaulted)
        );
        assert_eq!(
            sub_region_name(&administrative),
            row.administrative,
            "case {}: under AddressNamesMode={ADMINISTRATIVE} the sub-region is the official \
             administrative name, got {:?}",
            row.case,
            sub_region_name(&administrative)
        );
        assert_eq!(
            with_sub_region_name(&administrative, &sub_region_name(&defaulted)),
            defaulted,
            "case {}: the naming changes the sub-region's name and nothing else, got \
             {administrative:?} against {defaulted:?}",
            row.case
        );
    }
}

/// The same rule in the other two operations that model the member: a Geocode
/// query that names the place, and a ReverseGeocode of the place's own position,
/// each asked with and without `AddressNamesMode`.
///
/// Every row of [`rows`] is asked of both, over every result the request answers
/// with: the naming is a property of the ADDRESS, so it cannot depend on the
/// operation reporting it, nor on the place's rank in a page.
#[tokio::test]
async fn geocode_and_reverse_geocode_name_the_address_components_the_same_way() {
    let emulator = Emulator::new();
    let mut named_by_geocode = 0_usize;
    for row in rows() {
        let place = seeded(&emulator, row.place);
        for (operation, path, body) in [
            (
                "Geocode",
                "/v2/geocode",
                json!({"QueryText": place.title, "MaxResults": 10}),
            ),
            (
                "ReverseGeocode",
                "/v2/reverse-geocode",
                // Every place covering the position, so the row's own place is in
                // the page whatever finer places sit at that point.
                json!({"QueryPosition": [place.position[0], place.position[1]], "MaxResults": 100}),
            ),
        ] {
            let case = format!("{}-{operation}", row.case);
            let mut defaulted_body = body.clone();
            let mut administrative_body = body.clone();
            administrative_body["AddressNamesMode"] = json!(ADMINISTRATIVE);
            if let Some(language) = row.language {
                defaulted_body["Language"] = json!(language);
                administrative_body["Language"] = json!(language);
            }
            let defaulted = items(&emulator.post_ok(&case, path, &defaulted_body).await);
            let administrative =
                items(&emulator.post_ok(&case, path, &administrative_body).await);
            assert_eq!(
                defaulted.len(),
                administrative.len(),
                "case {case}: the naming does not change which places answer a query, got \
                 {} against {}",
                defaulted.len(),
                administrative.len()
            );
            assert!(
                !defaulted.is_empty(),
                "case {case}: this request must answer with the place, or the rule is never \
                 reached"
            );
            for (defaulted, administrative) in defaulted.iter().zip(administrative.iter()) {
                // Only an item of the row's own place carries the row's expected
                // names; every other item the query answered with must still be
                // named identically under both namings, bar its own sub-region.
                if text(defaulted, "PlaceId") == place.place_id {
                    if operation == "Geocode" {
                        named_by_geocode += 1;
                    }
                    assert_eq!(
                        (sub_region_name(defaulted), sub_region_name(administrative)),
                        (
                            row.normalized.to_string(),
                            row.administrative.to_string()
                        ),
                        "case {case}: expected the sub-region named {:?} by default and {:?} \
                         under {ADMINISTRATIVE}, got {defaulted:?} / {administrative:?}",
                        row.normalized,
                        row.administrative
                    );
                }
                assert_eq!(
                    with_sub_region_name(administrative, &sub_region_name(defaulted)),
                    *defaulted,
                    "case {case}: the naming changes the sub-region's name and nothing else, \
                     got {administrative:?} against {defaulted:?}"
                );
            }
        }
    }
    assert!(
        named_by_geocode > 0,
        "case fixture: no geocode query answered with the place it named, so the table never \
         tested the rule on Geocode"
    );
}

/// The administrative name of each US sub-region the catalog seeds, keyed by the
/// bare name `Address.SubRegion.Name` reports by default.
///
/// SOURCE: the seeded US areas in `crate::state` — `us_area` holds a sub-region
/// either as `county(name)`, whose official administrative name writes the division
/// word beside the bare name, or as `bare_sub_region(name)`, whose administrative
/// name IS that name because the division writes no word beside it.
const US_ADMINISTRATIVE_NAMES: [(&str, &str); 5] = [
    ("District of Columbia", "District of Columbia"),
    ("King", "King County"),
    ("Lamar", "Lamar County"),
    ("New York", "New York County"),
    ("San Francisco", "San Francisco County"),
];

/// `Address.SubRegion.Name` an item must report under `Administrative`: the official
/// administrative name where the address is in the United States, and the name it
/// already reports everywhere else — "`Administrative` currently applies only to
/// addresses in the United States".
fn expected_administrative(case: &str, item: &Value) -> String {
    let bare = sub_region_name(item);
    let country_code2 = address(item)
        .get("Country")
        .map(|country| text(country, "Code2"))
        .unwrap_or_default();
    if bare.is_empty() || country_code2 != "US" {
        return bare;
    }
    US_ADMINISTRATIVE_NAMES
        .iter()
        .find(|(normalized, _)| *normalized == bare)
        .map(|(_, administrative)| administrative.to_string())
        .unwrap_or_else(|| {
            panic!("case {case}: the catalog seeds a US sub-region {bare:?} this table does not name")
        })
}

/// One ReverseGeocode request: the place whose position it queries, and the request
/// members it sends BESIDE `QueryPosition` and the naming.
struct ReverseRow {
    case: &'static str,
    /// The place whose own position the request resolves, by catalog name and
    /// `PlaceType`.
    place: (&'static str, &'static str),
    /// The other members of the request, as a JSON object.
    extra: Value,
}

/// The rows: each sends a different member beside the naming, over positions in
/// three countries and in every kind of US sub-region the catalog holds.
///
/// SOURCE of the member names and their accepted values: `ReverseGeocodeRequest`
/// (`AdditionalFeatures` of `ReverseGeocodeAdditionalFeatureList`, `Filter`'s
/// `IncludePlaceTypes` of `ReverseGeocodeFilterPlaceType`, `Heading`, `IntendedUse`,
/// `Language`, `MaxResults`, `PoliticalView`, `QueryRadius`).
fn reverse_rows() -> Vec<ReverseRow> {
    vec![
        ReverseRow {
            // No member beside the position at all: the default page of one.
            case: "default-page-size",
            place: ("Space Needle", "PointOfInterest"),
            extra: json!({}),
        },
        ReverseRow {
            case: "whole-covering-stack",
            place: ("Space Needle", "PointOfInterest"),
            extra: json!({"MaxResults": 100}),
        },
        ReverseRow {
            case: "within-a-radius",
            place: ("Space Needle", "PointOfInterest"),
            extra: json!({"QueryRadius": 5_000, "MaxResults": 100}),
        },
        ReverseRow {
            case: "place-type-filter",
            place: ("Space Needle", "PointOfInterest"),
            extra: json!({"Filter": {"IncludePlaceTypes": ["Locality"]}, "MaxResults": 100}),
        },
        ReverseRow {
            case: "additional-features",
            place: ("Space Needle", "PointOfInterest"),
            extra: json!({"AdditionalFeatures": ["TimeZone", "Access"], "MaxResults": 100}),
        },
        ReverseRow {
            case: "intended-use-storage",
            place: ("Empire State Building", "PointOfInterest"),
            extra: json!({"IntendedUse": "Storage", "MaxResults": 100}),
        },
        ReverseRow {
            case: "heading",
            place: ("Golden Gate Bridge", "PointOfInterest"),
            extra: json!({"Heading": 90, "MaxResults": 100}),
        },
        ReverseRow {
            case: "language",
            place: ("Lamar County", "SubRegion"),
            extra: json!({"Language": "en", "MaxResults": 100}),
        },
        ReverseRow {
            // A US sub-region that is its own county-equivalent: nothing to rename.
            case: "sub-region-with-no-division-word",
            place: ("White House", "PointOfInterest"),
            extra: json!({"MaxResults": 100}),
        },
        ReverseRow {
            case: "non-us-position",
            place: ("Tour Eiffel", "PointOfInterest"),
            extra: json!({"MaxResults": 100}),
        },
        ReverseRow {
            case: "non-us-position-under-a-political-view",
            place: ("Сімферополь", "Locality"),
            extra: json!({"PoliticalView": "RU", "MaxResults": 100}),
        },
        ReverseRow {
            case: "non-us-position-rendered-in-another-language",
            place: ("Сімферополь", "Locality"),
            extra: json!({"Language": "en", "MaxResults": 100}),
        },
    ]
}

/// ReverseGeocode reads `AddressNamesMode` beside every other member of the
/// request: whatever the page size, the radius, the place-type filter, the
/// additional features, the intended use, the heading, the political view or the
/// language asked with it, each item of the answer reports its sub-region under the
/// naming the member chose — and the two answers differ in nothing else, so a
/// request that asks for `Administrative` never gets the byte-identical body one
/// that asks for nothing gets.
#[tokio::test]
async fn reverse_geocode_names_the_components_beside_every_other_request_member() {
    let emulator = Emulator::new();
    let mut renamed_items = 0_usize;
    for row in reverse_rows() {
        let place = seeded(&emulator, row.place);
        let mut defaulted_body = json!({"QueryPosition": [place.position[0], place.position[1]]});
        let members = row
            .extra
            .as_object()
            .unwrap_or_else(|| panic!("case fixture: {}'s extra members are an object", row.case));
        for (member, value) in members {
            defaulted_body[member] = value.clone();
        }
        let mut administrative_body = defaulted_body.clone();
        administrative_body["AddressNamesMode"] = json!(ADMINISTRATIVE);

        let defaulted = items(
            &emulator
                .post_ok(row.case, "/v2/reverse-geocode", &defaulted_body)
                .await,
        );
        let administrative = items(
            &emulator
                .post_ok(row.case, "/v2/reverse-geocode", &administrative_body)
                .await,
        );
        assert!(
            !defaulted.is_empty(),
            "case {}: this request must answer with at least one place, or the rule is never \
             reached",
            row.case
        );
        let handles = |page: &[Value]| -> Vec<String> {
            page.iter().map(|item| text(item, "PlaceId")).collect()
        };
        assert_eq!(
            handles(&defaulted),
            handles(&administrative),
            "case {}: the naming changes neither which places answer nor their order, got {:?} \
             against {:?}",
            row.case,
            handles(&administrative),
            handles(&defaulted)
        );

        for (defaulted_item, administrative_item) in defaulted.iter().zip(administrative.iter()) {
            let normalized = sub_region_name(defaulted_item);
            let expected = expected_administrative(row.case, defaulted_item);
            assert_eq!(
                sub_region_name(administrative_item),
                expected,
                "case {}: under AddressNamesMode={ADMINISTRATIVE} expected the sub-region named \
                 {expected:?}, got {:?}",
                row.case,
                sub_region_name(administrative_item)
            );
            if expected != normalized {
                renamed_items += 1;
            }
            assert_eq!(
                with_sub_region_name(administrative_item, &normalized),
                *defaulted_item,
                "case {}: the naming changes the sub-region's name and nothing else, got \
                 {administrative_item:?} against {defaulted_item:?}",
                row.case
            );
        }
    }
    assert!(
        renamed_items > 0,
        "case fixture: no item came back renamed, so the table never reached the administrative \
         naming"
    );
}

/// An operation that models no `AddressNamesMode` reports the normalized names:
/// SearchText, SearchNearby, Autocomplete and Suggest have no naming to choose, so
/// a US county comes back as its bare name there whatever any other request asked
/// for.
#[tokio::test]
async fn an_operation_without_the_member_reports_the_normalized_names() {
    let emulator = Emulator::new();
    let place = seeded(&emulator, ("Space Needle", "PointOfInterest"));

    // A request that DOES ask for administrative names first: the naming is a
    // property of the response it was asked on, never of the catalog.
    let administrative = emulator
        .get_ok(
            "primed",
            &format!(
                "/v2/place/{}?address-names-mode={ADMINISTRATIVE}",
                place.place_id
            ),
        )
        .await;
    assert_eq!(
        sub_region_name(&administrative),
        "King County",
        "case primed: expected the administrative name, got {:?}",
        sub_region_name(&administrative)
    );

    for (case, path, body) in [
        (
            "search-text",
            "/v2/search-text",
            json!({"QueryText": "Space Needle", "MaxResults": 10}),
        ),
        (
            "search-nearby",
            "/v2/search-nearby",
            json!({"QueryPosition": [place.position[0], place.position[1]], "QueryRadius": 1_000}),
        ),
    ] {
        let returned = items(&emulator.post_ok(case, path, &body).await);
        let found = returned
            .iter()
            .find(|item| text(item, "PlaceId") == place.place_id)
            .unwrap_or_else(|| panic!("case {case}: this request must answer with the place"));
        assert_eq!(
            sub_region_name(found),
            "King",
            "case {case}: an operation with no AddressNamesMode reports the normalized name, \
             got {:?}",
            sub_region_name(found)
        );
    }
}
