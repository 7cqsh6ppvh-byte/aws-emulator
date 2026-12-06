Issue-Severity: MEDIUM
Issue-Gap-Class: parameter-ignored
Issue-Commit: f1afbe5f314a7ecfb93125606febea6b43a04e1d

# Geocode drops AddressTranslations (and AddressNamesMode): Translations is never reported

_Filed: 2026-12-01T22:53:26Z_
_Operation: Geocode | Class: parameter-ignored_

> _Note: this issue was identified against the code base at commit `f1afbe5f314a7ecfb93125606febea6b43a04e1d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The Geocode handler never reads `input.address_translations` nor `input.address_names_mode`. Both members are deserialized into the generated input struct and the enum values are validated at the boundary, and then silently discarded: the result item is built with `..GeocodeResultItem::default()`, so `Translations` is always absent and a request that asks for translations of District/Locality/Region/SubRegion gets a byte-identical response to one that asks for none.

This is not data the crate lacks. The catalog record already holds exactly the per-language name variants the member asks for: `AddressRecord::names_by_language` maps a BCP 47 tag to an `AddressNames` whose fields are `country_name`, `region_name`, `sub_region_name`, `locality`, `district`, `street` — covering all four values `AddressTranslationComponent` declares (District, Locality, Region, SubRegion) — and `PlaceRecord` additionally holds `alternate_names` and `titles_by_language` ("alternative names"). The output type is generated too (`GeocodeResultItem::translations: Option<TranslationDetails>`, whose members are exactly `locality`/`region`/`district`/`sub_region`, each a `Vec<AdminNames>` of `TranslationName { value, language, .. }`). So the member is dropped on the way in even though both the stored data and the response slot exist.

The same handler also drops `AddressNamesMode`, whose doc states the response changes with it. Unlike `PostalCodeMode` (whose no-op the crate justifies in a sibling handler's doc — autocomplete.rs:11-14 "Every postal code this catalog holds belongs to one locality, so there is no spanned code to enumerate and all three modes report the same single entry for it") and `TravelMode` (justified in suggest.rs:21-23 "The catalog holds no road network"), neither `AddressTranslations` nor `AddressNamesMode` is mentioned anywhere in the crate: no handler doc, no comment, no helper, no test pins them as deliberately inert.

## Evidence

Smithy, `GeocodeRequest$AddressTranslations` (smithy_query doc): "Specifies which address components to include translations for. Translations include all name variants and alternative names for the requested fields in all available languages. Valid values are District, Locality, Region, and SubRegion."

Smithy, `GeocodeResultItem$Translations`: "All name translations and alternative names for the requested address fields in all available languages."

Smithy, `GeocodeRequest$AddressNamesMode` (quoted verbatim in the handler's own header, services/service-com-amazonaws-geoplaces-placesservice/src/ops/geocode.rs:59-64): "Specifies how address names are returned. If not set, the service returns normalized (official) names by default. When set to Matched, address names in the response are based on the input query rather than official names. When set to Administrative, the service returns the official administrative names for address components."

Handler — the member exists and is never read:
- services/service-com-amazonaws-geoplaces-placesservice/src/ops/types/geocode_types.rs:28 `pub address_translations: Option<Vec<String>>,` and :29 `pub address_names_mode: Option<String>,`
- services/service-com-amazonaws-geoplaces-placesservice/src/ops/types/geocode_types.rs:81 `pub translations: Option<TranslationDetails>,`
- services/service-com-amazonaws-geoplaces-placesservice/src/ops/geocode.rs:361-390 builds the item and closes with `..GeocodeResultItem::default()`; `grep -n 'address_translations\|address_names_mode' src/ops/geocode.rs` matches only the doc header lines 59/65, never the handle body.

The data is in state:
- services/service-com-amazonaws-geoplaces-placesservice/src/state.rs:1093-1100 "This entry's name text in other languages, keyed by BCP 47 language tag ... pub names_by_language: BTreeMap<String, AddressNames>,"
- services/service-com-amazonaws-geoplaces-placesservice/src/state.rs:956-967 `pub struct AddressNames { country_name, region_name, sub_region_name, locality, district, street }`
- services/service-com-amazonaws-geoplaces-placesservice/src/state.rs:1452-1463 `pub alternate_names: Vec<String>` / `pub titles_by_language: BTreeMap<String, String>`
- seeded例: state.rs:3828-3835 `names_by_language: names_in(&[("en", AddressNames { country_name: Some("Ukraine"), sub_region_name: Some("Autonomous Republic of Crimea"), .. })])`

Test coverage: the only test that mentions these members is services/service-com-amazonaws-geoplaces-placesservice/tests/all/catalog_coverage_and_position_resolution.rs:1820-1822, which pins the enum refusal (`body: Some(json!({"QueryText": "Seattle", "AddressTranslations": [OUTSIDE]})), field: "AddressTranslations[0]"`). No test asserts the response for a VALID value, so nothing pins `Translations` as deliberately absent.

## Steps to Reproduce

1. POST /v2/geocode with body {"QueryText": "Simferopol", "AddressTranslations": ["SubRegion", "Locality"]} (a seeded record that holds an `en` variant of its locality and sub-region name).
2. Observe HTTP 200 with ResultItems, but no `Translations` member on any item — although state.rs holds `names_by_language` entries for exactly those components on that record.
3. POST the same body without `AddressTranslations` and diff the two response bodies: they are identical, so the member had no effect.
4. Same for AddressNamesMode: POST /v2/geocode {"QueryText": "Seattle", "AddressNamesMode": "Matched"} and then {"QueryText": "Seattle"} — the two response bodies are identical.
