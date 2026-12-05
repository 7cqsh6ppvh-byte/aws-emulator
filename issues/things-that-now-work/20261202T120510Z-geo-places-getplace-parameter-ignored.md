Issue-Severity: MEDIUM
Issue-Gap-Class: parameter-ignored
Issue-Commit: 1a42fc1dd22faa394d89fdf992f14bbaa72e8a2d

# GetPlace accepts AddressNamesMode and drops it: the response never changes

_Filed: 2026-12-02T12:05:10Z_
_Operation: GetPlace | Class: parameter-ignored_

> _Note: this issue was identified against the code base at commit `1a42fc1dd22faa394d89fdf992f14bbaa72e8a2d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`GetPlaceRequest$AddressNamesMode` is deserialized into the generated input struct and its enum value is validated at the boundary, and then never read by the handler: `grep` for `address_names_mode` in `src/ops/get_place.rs` matches only the generated doc header, never the `handle` body. A request that asks for `Administrative` therefore gets a byte-identical response to one that asks for nothing, although the model states the response changes with it.

This is not data the crate lacks. `AddressRecord` holds the administrative division word of the sub-region beside its bare name, and the crate already has the helper that assembles the administrative form (`sub_region_display()`), which three other paths call (component matching, label assembly, search-term indexing). The address projection `to_modeled` reports the BARE name unconditionally, with a comment that pins that choice as the model's default naming — which is exactly the choice `AddressNamesMode` exists to switch.

The crate's practice elsewhere is to STATE in the handler's own module doc which request members the catalog cannot distinguish on (Autocomplete's `PostalCodeMode`, Suggest's `TravelMode`). Nothing in this crate — no comment, no helper call, no test — says `AddressNamesMode` is deliberately inert.

## Evidence

Smithy, `GetPlaceRequest$AddressNamesMode` (`smithy_query(query="doc",shape="GetPlaceRequest",member="AddressNamesMode")`): "Specifies how address names are returned. When set to <code>Administrative</code>, the service returns the official administrative names for address components. <code>Administrative</code> currently applies only to addresses in the United States."

The member exists and is never read:
- services/service-com-amazonaws-geoplaces-placesservice/src/ops/types/get_place_types.rs:23: `    pub address_names_mode: Option<String>,`
- services/service-com-amazonaws-geoplaces-placesservice/src/service/validation.rs:65-69 registers its enum, so the crate knows the member: `"GetPlace" => &[ ("IntendedUse", "GetPlaceIntendedUse"), ("AddressNamesMode", "GetPlaceAddressNamesMode"), ... ]`
- services/service-com-amazonaws-geoplaces-placesservice/src/ops/get_place.rs:294-320 builds the whole response (`address: Some(place.address_modeled_in(view, language)),` … `..GetPlaceOutput::default()`) without consulting it; the only occurrence of `AddressNamesMode` in get_place.rs is the doc line 57.

The administrative form IS in the crate, and other paths use it:
- src/state.rs:1074-1083:
```
    /// The sub-region's NAME, bare: `Address$SubRegion$Name` is "name for the
    /// county or sub-region", so it holds what the area is CALLED and not the
    /// generic division word a display title writes beside it ...
    pub sub_region_name: String,
    /// The administrative division word the sub-region's display name carries
    /// beside its bare name ("County" for a US county), or empty where the
    /// language writes none. Never reported as a component of its own.
    pub sub_region_division: String,
```
- src/state.rs:1151-1156 `pub fn sub_region_display(&self) -> String { ... format!("{} {}", self.sub_region_name, self.sub_region_division) }`, called at src/state.rs:1250, src/state.rs:1361 and src/state.rs:2361
- but the reported component is always the bare name — src/state.rs:1175-1178:
```
        let sub_region = SubRegion {
            code: None,
            name: present(&self.sub_region_name),
        };
```

The contrast with members the crate deliberately does not distinguish on:
- src/ops/autocomplete.rs:11-14: "`PostalCodeMode` chooses how a postal code that SPANS several localities is enumerated. Every postal code this catalog holds belongs to one locality, so there is no spanned code to enumerate and all three modes report the same single entry for it."
- src/ops/suggest.rs:21-23: "`TravelMode` \"is used to improve the relevance of search results\". The catalog holds no road network ..."

Test coverage: the only test that mentions GetPlace's `AddressNamesMode` pins the ENUM refusal — tests/all/catalog_coverage_and_position_resolution.rs:1846-1847 (`field: "AddressNamesMode"`, `enumeration: "GetPlaceAddressNamesMode"`). No test asserts the response for the valid value `Administrative`, so nothing pins the member as deliberately inert.

## Steps to Reproduce

1. POST /v2/geocode {"QueryText": "Capitol Hill"} (or any US seeded record) and keep a returned `PlaceId`
2. GET /v2/place/{PlaceId}?address-names-mode=Administrative
3. GET /v2/place/{PlaceId} with no `address-names-mode`
4. Diff the two bodies: they are identical — the `Address` components (e.g. `SubRegion.Name`) are the bare names in both, although `GetPlaceRequest$AddressNamesMode` documents that `Administrative` returns "the official administrative names for address components" and the crate holds that administrative form (state.rs:1080-1083, state.rs:1151-1156)
