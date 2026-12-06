// SPDX-License-Identifier: CC0-1.0

//! `AddressTranslations`: the names an address component is KNOWN by, beside the
//! one name the component itself reports.
//!
//! "Specifies which address components to include translations for. Translations
//! include all name variants and alternative names for the requested fields in all
//! available languages. Valid values are District, Locality, Region, and SubRegion"
//! (`GeocodeRequest$AddressTranslations`), answered in "all name translations and
//! alternative names for the requested address fields in all available languages"
//! (`GeocodeResultItem$Translations`).
//!
//! So a request that names components gets, for each of them, every name the catalog
//! holds for that component of the result's OWN address: the primary names — the one
//! the entry's own language gives it and the one each language variant gives it —
//! and the alternative names the record for that very area is known by. A component
//! the result's address does not name has no name to report, and a component the
//! request did not ask for is not translated.
//!
//! Each test is a TABLE whose rows differ along what the rule generalises over — the
//! component asked for, how many languages the catalog holds the component in, how
//! many other names the area is known by, the country and the script of the names,
//! the granularity of the result, and the political view the result is served under
//! — rather than along one request.

use std::collections::BTreeSet;

use serde_json::{json, Value};
use service_com_amazonaws_geoplaces_placesservice::state::PlaceRecord;
use service_com_amazonaws_geoplaces_placesservice::ComAmazonawsGeoplacesPlacesserviceState as Catalog;

use crate::places_catalog::{items, text, Emulator};

/// Geocode's route (this crate's `OPERATIONS.md`).
const GEOCODE: &str = "/v2/geocode";

/// Every component translations can be asked for.
///
/// SOURCE: `com.amazonaws.geoplaces#AddressTranslationComponent`
/// (`smithy_query(query="shape",shape="AddressTranslationComponent")`): District,
/// Locality, Region, SubRegion — which are also the members
/// `TranslationDetails` carries.
const COMPONENTS: [&str; 4] = ["District", "Locality", "Region", "SubRegion"];

/// `TranslationName$Type` values.
///
/// SOURCE: `com.amazonaws.geoplaces#TranslationNameType`: Abbreviation, AreaCode,
/// BaseName, Exonym, Shortened, Synonym.
const NAME_TYPES: [&str; 6] = [
    "Abbreviation",
    "AreaCode",
    "BaseName",
    "Exonym",
    "Shortened",
    "Synonym",
];

/// `AdminNames$Preference` values.
///
/// SOURCE: `com.amazonaws.geoplaces#AdminNamesPreference`: Alternative, Primary.
const PREFERENCES: [&str; 2] = ["Alternative", "Primary"];

/// One reported `TranslationName`, as `(Value, Language, Type, Primary)`. An absent
/// `Language` reads as the empty string, which no name the catalog holds spells.
type Name = (String, String, String, bool);

/// One reported `AdminNames`: its `Preference` and its names, in the order the
/// response lists them.
type Group = (String, Vec<Name>);

/// The name a language of its own gives the component.
fn base(value: &str, language: &str) -> Name {
    (
        value.to_string(),
        language.to_string(),
        "BaseName".to_string(),
        true,
    )
}

/// The name ANOTHER language gives the component.
fn exonym(value: &str, language: &str) -> Name {
    (
        value.to_string(),
        language.to_string(),
        "Exonym".to_string(),
        true,
    )
}

/// Another name the same area is known by. `language` is empty where the catalog
/// records none for it.
fn synonym(value: &str, language: &str) -> Name {
    (
        value.to_string(),
        language.to_string(),
        "Synonym".to_string(),
        false,
    )
}

/// The `Translations` groups one result item reports for a component, empty when it
/// reports none.
fn groups(item: &Value, component: &str) -> Vec<Group> {
    item.get("Translations")
        .and_then(|translations| translations.get(component))
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .map(|group| (text(group, "Preference"), names(group)))
                .collect()
        })
        .unwrap_or_default()
}

/// The `Names` of one `AdminNames` group, in order.
fn names(group: &Value) -> Vec<Name> {
    group
        .get("Names")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .map(|name| {
                    (
                        text(name, "Value"),
                        text(name, "Language"),
                        text(name, "Type"),
                        name.get("Primary").and_then(Value::as_bool).unwrap_or(false),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The components a result item reports translations for at all.
fn translated(item: &Value) -> BTreeSet<String> {
    COMPONENTS
        .iter()
        .filter(|component| !groups(item, component).is_empty())
        .map(|component| (*component).to_string())
        .collect()
}

/// `Address.<component>` as the item reports it: the one name the component itself
/// carries, or the empty string where the address names no such component.
fn component_value(item: &Value, component: &str) -> String {
    let address = item.get("Address").cloned().unwrap_or(Value::Null);
    match component {
        "Region" => address.get("Region").map(|region| text(region, "Name")),
        "SubRegion" => address
            .get("SubRegion")
            .map(|sub_region| text(sub_region, "Name")),
        "Locality" => Some(text(&address, "Locality")),
        "District" => Some(text(&address, "District")),
        _ => None,
    }
    .unwrap_or_default()
}

/// One row of the translation table: a seeded place, the political view the request
/// asks for, and the groups each component must come back with when every component
/// is asked for.
struct Row {
    case: &'static str,
    /// The place the row reads: catalog name, `PlaceType` and `Address.Country.Code2`
    /// (the catalog holds some names at more than one level and in more than one
    /// country).
    place: (&'static str, &'static str, &'static str),
    /// The `PoliticalView` the request asks for, as an alpha-3 code, where it asks
    /// for one.
    view: Option<&'static str>,
    /// The expected `(component, groups)` pairs. A component left out of this list
    /// must be absent from the response: the address names it under no name.
    expected: Vec<(&'static str, Vec<Group>)>,
}

/// The rows.
///
/// SOURCE of the names: the catalog's own seeded records (`crate::state`'s seed) —
/// `us_area`, which holds a US area under one language (`en`) and a county as
/// `(bare name, division word)`; the French records, written in `fr`; and the
/// Ukrainian/Russian records, which hold each administrative level in the
/// attribution's own language plus an `en` variant, and the areas' other names as
/// alternate names. The rows span a POI, an address-bearing landmark and an
/// administrative area, in three countries, two scripts, one and two languages per
/// component, zero to three alternative names, and both attributions of a disputed
/// territory.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "us-point-of-interest",
            place: ("Space Needle", "PointOfInterest", "US"),
            view: None,
            expected: vec![
                ("Region", vec![("Primary".to_string(), vec![base("Washington", "en")])]),
                (
                    "SubRegion",
                    vec![
                        ("Primary".to_string(), vec![base("King", "en")]),
                        (
                            "Alternative".to_string(),
                            vec![synonym("King County", "en")],
                        ),
                    ],
                ),
                ("Locality", vec![("Primary".to_string(), vec![base("Seattle", "en")])]),
                (
                    "District",
                    vec![("Primary".to_string(), vec![base("Lower Queen Anne", "en")])],
                ),
            ],
        },
        Row {
            // A sub-region whose name is its own administrative name: there is no
            // division word to name it a second way.
            case: "us-sub-region-with-no-division-word",
            place: ("White House", "PointOfInterest", "US"),
            view: None,
            expected: vec![
                (
                    "Region",
                    vec![(
                        "Primary".to_string(),
                        vec![base("District of Columbia", "en")],
                    )],
                ),
                (
                    "SubRegion",
                    vec![(
                        "Primary".to_string(),
                        vec![base("District of Columbia", "en")],
                    )],
                ),
                ("Locality", vec![("Primary".to_string(), vec![base("Washington", "en")])]),
            ],
        },
        Row {
            case: "us-district-of-a-landmark",
            place: ("Empire State Building", "PointOfInterest", "US"),
            view: None,
            expected: vec![
                ("Region", vec![("Primary".to_string(), vec![base("New York", "en")])]),
                (
                    "SubRegion",
                    vec![
                        ("Primary".to_string(), vec![base("New York", "en")]),
                        (
                            "Alternative".to_string(),
                            vec![synonym("New York County", "en")],
                        ),
                    ],
                ),
                ("Locality", vec![("Primary".to_string(), vec![base("New York", "en")])]),
                ("District", vec![("Primary".to_string(), vec![base("Manhattan", "en")])]),
            ],
        },
        Row {
            // The US homonym of Paris, France: the county the US locality sits in is
            // named a second way, and nothing of the French record reaches it.
            case: "us-homonym-of-a-foreign-locality",
            place: ("Paris", "Locality", "US"),
            view: None,
            expected: vec![
                ("Region", vec![("Primary".to_string(), vec![base("Texas", "en")])]),
                (
                    "SubRegion",
                    vec![
                        ("Primary".to_string(), vec![base("Lamar", "en")]),
                        (
                            "Alternative".to_string(),
                            vec![synonym("Lamar County", "en")],
                        ),
                    ],
                ),
                ("Locality", vec![("Primary".to_string(), vec![base("Paris", "en")])]),
            ],
        },
        Row {
            case: "foreign-locality-of-the-same-name",
            place: ("Paris", "Locality", "FR"),
            view: None,
            expected: vec![
                (
                    "Region",
                    vec![("Primary".to_string(), vec![base("Ile-de-France", "fr")])],
                ),
                ("SubRegion", vec![("Primary".to_string(), vec![base("Paris", "fr")])]),
                ("Locality", vec![("Primary".to_string(), vec![base("Paris", "fr")])]),
            ],
        },
        Row {
            case: "foreign-district-of-a-landmark",
            place: ("Tour Eiffel", "PointOfInterest", "FR"),
            view: None,
            expected: vec![
                (
                    "Region",
                    vec![("Primary".to_string(), vec![base("Ile-de-France", "fr")])],
                ),
                ("SubRegion", vec![("Primary".to_string(), vec![base("Paris", "fr")])]),
                ("Locality", vec![("Primary".to_string(), vec![base("Paris", "fr")])]),
                (
                    "District",
                    vec![("Primary".to_string(), vec![base("7e Arrondissement", "fr")])],
                ),
            ],
        },
        Row {
            // A locality the catalog holds in two languages, inside a sub-region it
            // holds in two languages and under three other names. The region level
            // is unnamed on this record, so it is absent.
            case: "two-languages-and-other-names",
            place: ("Сімферополь", "Locality", "UA"),
            view: None,
            expected: vec![
                (
                    "SubRegion",
                    vec![
                        (
                            "Primary".to_string(),
                            vec![
                                base("Автономна Республіка Крим", "uk"),
                                exonym("Autonomous Republic of Crimea", "en"),
                            ],
                        ),
                        (
                            "Alternative".to_string(),
                            vec![
                                synonym("Crimea", ""),
                                synonym("Krym", ""),
                                synonym("Крым", ""),
                            ],
                        ),
                    ],
                ),
                (
                    "Locality",
                    vec![
                        (
                            "Primary".to_string(),
                            vec![
                                base("Сімферополь", "uk"),
                                exonym("Simferopol", "en"),
                            ],
                        ),
                        (
                            "Alternative".to_string(),
                            vec![synonym("Симферополь", "")],
                        ),
                    ],
                ),
            ],
        },
        Row {
            // The same place under the view that reattributes it: every level is
            // named as that attribution names it, and the names of the default
            // attribution become the alternatives.
            case: "under-a-political-view",
            place: ("Сімферополь", "Locality", "UA"),
            view: Some("RUS"),
            expected: vec![
                (
                    "Region",
                    vec![(
                        "Primary".to_string(),
                        vec![
                            base("Южный федеральный округ", "ru"),
                            exonym("Southern Federal District", "en"),
                        ],
                    )],
                ),
                (
                    "SubRegion",
                    vec![
                        (
                            "Primary".to_string(),
                            vec![
                                base("Республика Крым", "ru"),
                                exonym("Republic of Crimea", "en"),
                            ],
                        ),
                        (
                            "Alternative".to_string(),
                            vec![
                                synonym("Автономна Республіка Крим", "uk"),
                                synonym("Crimea", ""),
                                synonym("Krym", ""),
                                synonym("Крым", ""),
                            ],
                        ),
                    ],
                ),
                (
                    "Locality",
                    vec![
                        (
                            "Primary".to_string(),
                            vec![
                                base("Симферополь", "ru"),
                                exonym("Simferopol", "en"),
                            ],
                        ),
                        (
                            "Alternative".to_string(),
                            vec![synonym("Сімферополь", "uk")],
                        ),
                    ],
                ),
            ],
        },
        Row {
            case: "two-other-names",
            place: ("Первомайський район", "Locality", "UA"),
            view: None,
            expected: vec![
                (
                    "SubRegion",
                    vec![
                        (
                            "Primary".to_string(),
                            vec![
                                base("Автономна Республіка Крим", "uk"),
                                exonym("Autonomous Republic of Crimea", "en"),
                            ],
                        ),
                        (
                            "Alternative".to_string(),
                            vec![
                                synonym("Crimea", ""),
                                synonym("Krym", ""),
                                synonym("Крым", ""),
                            ],
                        ),
                    ],
                ),
                (
                    "Locality",
                    vec![
                        (
                            "Primary".to_string(),
                            vec![
                                base("Первомайський район", "uk"),
                                exonym("Pervomaiske Raion", "en"),
                            ],
                        ),
                        (
                            "Alternative".to_string(),
                            vec![
                                synonym("Pervomaiske", ""),
                                synonym("Первомайский район", ""),
                            ],
                        ),
                    ],
                ),
            ],
        },
    ]
}

/// The seeded record a row names, read out of the catalog itself.
fn seeded(row: &Row) -> PlaceRecord {
    let (name, place_type, country_code2) = row.place;
    let catalog = Catalog::default();
    catalog
        .places
        .iter()
        .find(|place| {
            place.title == name
                && place.place_type == place_type
                && place.address.country_code2 == country_code2
        })
        .cloned()
        .unwrap_or_else(|| {
            panic!(
                "case fixture: the catalog seeds {name:?} as a {place_type} in {country_code2}"
            )
        })
}

/// The handle the row's place is served under: the one the political view attributes
/// it by, where the row asks for a view, and the record's own otherwise.
fn served_handle(row: &Row, place: &PlaceRecord) -> String {
    match row.view {
        None => place.place_id.clone(),
        Some(view) => place
            .political_attributions
            .get(view)
            .map(|attribution| attribution.place_id.clone())
            .unwrap_or_else(|| {
                panic!(
                    "case fixture: the catalog must reattribute {:?} under {view}",
                    place.title
                )
            }),
    }
}

/// A Geocode request for the row's place, asking for translations of `asked`.
fn request(row: &Row, place: &PlaceRecord, asked: &[&str]) -> Value {
    let mut body = json!({"QueryText": place.title, "MaxResults": 100});
    if !asked.is_empty() {
        body["AddressTranslations"] = json!(asked);
    }
    if let Some(view) = row.view {
        body["PoliticalView"] = json!(view);
    }
    body
}

/// The item of the row's place in a response.
fn served(case: &str, body: &Value, handle: &str) -> Value {
    items(body)
        .iter()
        .find(|item| text(item, "PlaceId") == handle)
        .cloned()
        .unwrap_or_else(|| {
            panic!("case {case}: this query must answer with the place it names ({handle})")
        })
}

/// A request that asks for translations of every component gets, for each component
/// the result's address names, every name the catalog holds for it: the primary
/// names — one per available language — and the other names the record for that area
/// is known by. A component the address does not name is absent.
#[tokio::test]
async fn translations_report_every_name_the_catalog_holds_for_the_component() {
    let emulator = Emulator::new();
    for row in rows() {
        let place = seeded(&row);
        let handle = served_handle(&row, &place);
        let body = emulator
            .post_ok(row.case, GEOCODE, &request(&row, &place, &COMPONENTS))
            .await;
        let item = served(row.case, &body, &handle);

        for (component, expected) in &row.expected {
            assert_eq!(
                groups(&item, component),
                *expected,
                "case {}-{component}: expected the names {expected:?}, got {:?}",
                row.case,
                groups(&item, component)
            );
        }
        let named: BTreeSet<String> = row
            .expected
            .iter()
            .map(|(component, _)| (*component).to_string())
            .collect();
        assert_eq!(
            translated(&item),
            named,
            "case {}: a component the address does not name has no name to report, got {:?}",
            row.case,
            item.get("Translations")
        );
    }
}

/// Only the components the request NAMED are translated: asking for one component
/// reports that one and no other, and asking for none reports no `Translations` at
/// all — while nothing else about the result changes.
#[tokio::test]
async fn only_the_components_the_request_asked_for_are_translated() {
    let emulator = Emulator::new();
    for row in rows() {
        let place = seeded(&row);
        let handle = served_handle(&row, &place);
        let plain = served(
            row.case,
            &emulator
                .post_ok(row.case, GEOCODE, &request(&row, &place, &[]))
                .await,
            &handle,
        );
        assert!(
            plain.get("Translations").is_none(),
            "case {}: a request that asks for no translations gets none, got {:?}",
            row.case,
            plain.get("Translations")
        );

        for asked in COMPONENTS {
            let case = format!("{}-{asked}", row.case);
            let item = served(
                &case,
                &emulator
                    .post_ok(&case, GEOCODE, &request(&row, &place, &[asked]))
                    .await,
                &handle,
            );
            let expected: BTreeSet<String> = row
                .expected
                .iter()
                .filter(|(component, _)| *component == asked)
                .map(|(component, _)| (*component).to_string())
                .collect();
            assert_eq!(
                translated(&item),
                expected,
                "case {case}: only the component asked for is translated, got {:?}",
                item.get("Translations")
            );
            assert_eq!(
                groups(&item, asked),
                groups_of(&row, asked),
                "case {case}: the names of one component do not depend on which others \
                 were asked for, got {:?}",
                groups(&item, asked)
            );
            // The member adds the translations and changes nothing else.
            let mut stripped = item.clone();
            stripped
                .as_object_mut()
                .expect("a result item is a JSON object")
                .remove("Translations");
            assert_eq!(
                stripped, plain,
                "case {case}: asking for translations changes nothing else about the \
                 result, got {item:?} against {plain:?}"
            );
        }
    }
}

/// The groups a row expects for one component, empty when it expects none.
fn groups_of(row: &Row, component: &str) -> Vec<Group> {
    row.expected
        .iter()
        .find(|(name, _)| *name == component)
        .map(|(_, groups)| groups.clone())
        .unwrap_or_default()
}

/// The translations are a property of the AREA, not of the request's rendering: they
/// list every available language whatever `Language` the result's text is rendered
/// in, and whichever naming `AddressNamesMode` chose for the component itself.
///
/// The rows are the table's own places crossed with the renderings a request can ask
/// for: each language the catalog writes a name in, and each value of the naming
/// mode (`GeocodeAddressNamesMode`: Administrative | Matched).
#[tokio::test]
async fn the_rendering_a_request_asks_for_does_not_change_the_translations() {
    let emulator = Emulator::new();
    // Every language the seeded catalog writes a name in, plus one it writes none
    // in, and both values of the naming mode.
    let renderings: [Value; 7] = [
        json!({"Language": "en"}),
        json!({"Language": "uk"}),
        json!({"Language": "fr"}),
        json!({"Language": "ru"}),
        json!({"Language": "ja"}),
        json!({"AddressNamesMode": "Administrative"}),
        json!({"AddressNamesMode": "Matched"}),
    ];
    for row in rows() {
        let place = seeded(&row);
        let handle = served_handle(&row, &place);
        let asked = request(&row, &place, &COMPONENTS);
        let plain = served(
            row.case,
            &emulator.post_ok(row.case, GEOCODE, &asked).await,
            &handle,
        );
        for rendering in &renderings {
            let mut body = asked.clone();
            for (member, value) in rendering
                .as_object()
                .expect("case fixture: a rendering is an object")
            {
                body[member] = value.clone();
            }
            let case = format!("{}-{rendering}", row.case);
            let item = served(
                &case,
                &emulator.post_ok(&case, GEOCODE, &body).await,
                &handle,
            );
            for component in COMPONENTS {
                assert_eq!(
                    groups(&item, component),
                    groups(&plain, component),
                    "case {case}-{component}: the rendering does not change the names the \
                     catalog holds, got {:?} against {:?}",
                    groups(&item, component),
                    groups(&plain, component)
                );
            }
        }
    }
}

/// The modeled shape of the answer, over EVERY place the catalog holds: each
/// component group list is within its modeled bounds, every name is a non-empty
/// value of a modeled type under a modeled preference, no name is reported twice for
/// one language, and the name the component itself reports is among them — a
/// translation set that did not contain the component's own name would describe
/// another area.
///
/// The rows are every place in the catalog, queried by its own name, with every
/// component asked for: the rule holds for each result such a query answers with,
/// whatever its granularity, country or language.
#[tokio::test]
async fn every_reported_translation_satisfies_the_modeled_shape() {
    let emulator = Emulator::new();
    let catalog = Catalog::default();
    let mut reported = 0_usize;
    for place in &catalog.places {
        let case = format!("{}-{}", place.title, place.place_type);
        let body = emulator
            .post_ok(
                &case,
                GEOCODE,
                &json!({
                    "QueryText": place.title,
                    "MaxResults": 100,
                    "AddressTranslations": COMPONENTS,
                }),
            )
            .await;
        for item in items(&body) {
            for component in COMPONENTS {
                let groups = groups(&item, component);
                let value = component_value(&item, component);
                if groups.is_empty() {
                    assert!(
                        value.is_empty(),
                        "case {case}-{component}: a component the address names \
                         ({value:?}) is translated, got no names"
                    );
                    continue;
                }
                reported += 1;
                // `AdminNamesList` is `len 1..2`; `TranslationNameList` is `len 1..`.
                assert!(
                    (1..=2).contains(&groups.len()),
                    "case {case}-{component}: expected 1 or 2 groups, got {}",
                    groups.len()
                );
                let mut seen: Vec<(String, String)> = Vec::new();
                let mut values: BTreeSet<String> = BTreeSet::new();
                for (preference, names) in &groups {
                    assert!(
                        PREFERENCES.contains(&preference.as_str()),
                        "case {case}-{component}: expected a modeled preference, got \
                         {preference:?}"
                    );
                    assert!(
                        !names.is_empty(),
                        "case {case}-{component}: a group reports at least one name, got \
                         {groups:?}"
                    );
                    for (name, language, name_type, _) in names {
                        // `TranslationName$Value` is `len 1..200`, `Language` is
                        // `len 2..35`, and `Type` is a `TranslationNameType`.
                        assert!(
                            (1..=200).contains(&name.chars().count()),
                            "case {case}-{component}: expected a name of 1..200 \
                             characters, got {name:?}"
                        );
                        assert!(
                            language.is_empty() || (2..=35).contains(&language.chars().count()),
                            "case {case}-{component}: expected a BCP 47 tag of 2..35 \
                             characters, got {language:?}"
                        );
                        assert!(
                            NAME_TYPES.contains(&name_type.as_str()),
                            "case {case}-{component}: expected a modeled name type, got \
                             {name_type:?}"
                        );
                        let key = (name.clone(), language.clone());
                        assert!(
                            !seen.contains(&key),
                            "case {case}-{component}: one name is reported once per \
                             language, got {key:?} twice in {groups:?}"
                        );
                        seen.push(key);
                        values.insert(name.clone());
                    }
                }
                assert!(
                    values.contains(&value),
                    "case {case}-{component}: expected the component's own name \
                     {value:?} among its translations, got {values:?}"
                );
            }
        }
    }
    assert!(
        reported > 0,
        "case fixture: no result reported translations, so the table never reached the rule"
    );
}
