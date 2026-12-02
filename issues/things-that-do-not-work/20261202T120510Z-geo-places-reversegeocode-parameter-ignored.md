Issue-Severity: MEDIUM
Issue-Gap-Class: parameter-ignored
Issue-Commit: 1a42fc1dd22faa394d89fdf992f14bbaa72e8a2d

# ReverseGeocode accepts AddressNamesMode and drops it: the response never changes

_Filed: 2026-12-02T12:05:10Z_
_Operation: ReverseGeocode | Class: parameter-ignored_

> _Note: this issue was identified against the code base at commit `1a42fc1dd22faa394d89fdf992f14bbaa72e8a2d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`ReverseGeocodeRequest$AddressNamesMode` is deserialized into the generated input struct and its enum value is validated at the boundary, then silently discarded: `grep` for `address_names_mode` in `src/ops/reverse_geocode.rs` matches only the generated doc header, never the `handle` body, and the result items are closed with `..ReverseGeocodeResultItem::default()`. A request that asks for `Administrative` gets a byte-identical response to one that asks for nothing, although the model states the response changes with it.

As with GetPlace, the administrative form of at least the sub-region component IS held by the catalog (`AddressRecord::sub_region_division`) and the crate already has the helper that assembles it (`sub_region_display()`, called from three other paths); the address projection reports the bare name unconditionally. Unlike the request members this crate deliberately cannot distinguish on — which its handlers' module docs name and justify — nothing in the crate mentions `AddressNamesMode` beyond the enum table in `service/validation.rs`.

## Evidence

Smithy, `ReverseGeocodeRequest$AddressNamesMode` (`smithy_query(query="doc",shape="ReverseGeocodeRequest",member="AddressNamesMode")`): "Specifies how address names are returned. When set to <code>Administrative</code>, the service returns the official administrative names for address components. <code>Administrative</code> currently applies only to addresses in the United States."

The member exists and is never read:
- services/service-com-amazonaws-geoplaces-placesservice/src/ops/types/reverse_geocode_types.rs:27: `    pub address_names_mode: Option<String>,`
- services/service-com-amazonaws-geoplaces-placesservice/src/service/validation.rs:70-75 registers its enum: `"ReverseGeocode" => &[ ... ("AddressNamesMode", "ReverseGeocodeAddressNamesMode"), ... ]`
- services/service-com-amazonaws-geoplaces-placesservice/src/ops/reverse_geocode.rs:273-304 composes every item (`address: Some(place.address_modeled_in(view, language)),` … `..ReverseGeocodeResultItem::default()`) without consulting it; the only occurrence of `AddressNamesMode` in reverse_geocode.rs is the doc line 61.

The administrative form is in the crate and used elsewhere:
- src/state.rs:1080-1083: "The administrative division word the sub-region's display name carries beside its bare name (\"County\" for a US county) ... Never reported as a component of its own. pub sub_region_division: String,"
- src/state.rs:1151-1156 `pub fn sub_region_display(&self) -> String`, called at src/state.rs:1250, 1361 and 2361
- src/state.rs:1175-1178 reports only the bare name: `let sub_region = SubRegion { code: None, name: present(&self.sub_region_name) };`

The crate's own practice for an inert member, which this one does not follow: src/ops/suggest.rs:19-23 "Three request members this catalog cannot distinguish on: * `TravelMode` ... The catalog holds no road network ..." and src/ops/autocomplete.rs:9-14 for `PostalCodeMode`.

Test coverage: tests/all/catalog_coverage_and_position_resolution.rs:1867-1869 pins only the enum refusal (`body: Some(json!({"QueryPosition": position, "AddressNamesMode": OUTSIDE})), field: "AddressNamesMode", enumeration: "ReverseGeocodeAddressNamesMode"`). No test asserts the response for the valid value.

## Steps to Reproduce

1. POST /v2/reverse-geocode with {"QueryPosition": [-122.340810, 47.608849], "AddressNamesMode": "Administrative"}
2. POST /v2/reverse-geocode with {"QueryPosition": [-122.340810, 47.608849]}
3. Diff the two bodies: identical — each item's `Address` components (e.g. `SubRegion.Name`) carry the bare names in both cases, although the member documents that `Administrative` returns "the official administrative names for address components"
