Issue-Severity: MEDIUM
Issue-Gap-Class: validation
Issue-Commit: 4c1e7bc2cf305f6e085e38a00e686bb7a861d42f

# Filter.BoundingBox coordinates escape the WGS 84 check the crate applies to every other position member

_Filed: 2026-12-02T05:38:20Z_
_Operation: Autocomplete | Class: validation_

> _Note: this issue was identified against the code base at commit `4c1e7bc2cf305f6e085e38a00e686bb7a861d42f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`crate::state::position` is the crate's single gate for a caller-supplied coordinate pair and its doc states the rule it enforces for EVERY member a position arrives on: a pair outside the WGS 84 range, or a non-finite one, is refused rather than used. `BiasPosition`, `QueryPosition` and `Filter.Circle.Center` all go through it. `crate::state::bounding_box`, the sibling helper for the third member of the same `AREA_GROUP`, checks only that the list has four elements — and that length (`BoundingBox`, `@length 4..4`) is already enforced by the framework boundary validator this crate installs, so on the wire `bounding_box` can never fail. The result is that `Filter.BoundingBox` is held to no coordinate contract at all: `[-500.0, -500.0, 500.0, 500.0]` is accepted and silently matches the whole catalog, and `[NaN, NaN, NaN, NaN]` is accepted and silently matches nothing (in `box_contains`, `west <= east` is false for NaN, so the antimeridian branch is taken and every comparison is false). Both answer 200 for input the crate's own stated rule says is no coordinate. The same gap is present in Suggest, SearchText and SearchNearby, which call the same helper.

## Evidence

The rule the crate states for every position member — services/service-com-amazonaws-geoplaces-placesservice/src/state.rs:317-330:
```
/// Every `Position` the model carries is documented as being "in World Geodetic
/// System (WGS 84) format", so a pair outside that range — or a non-finite one — is
/// no position, whichever member it arrived on: refusing it here is what holds a
/// `QueryPosition`, a `BiasPosition` and a filter circle's centre to one contract,
/// instead of ranking places by a distance computed from a meaningless coordinate.
pub fn position(values: &[f64]) -> Option<[f64; 2]> {
    match values {
        [longitude, latitude] if is_wgs84([*longitude, *latitude]) => {
            Some([*longitude, *latitude])
        }
        _ => None,
    }
}
```
The sibling helper for the third member of the same group, with no range or finiteness test — state.rs:332-339:
```
/// A `[west, south, east, north]` box taken from a modeled `BoundingBox` list, or
/// `None` when the list is not exactly four elements (modeled `len 4..4`).
pub fn bounding_box(values: &[f64]) -> Option<[f64; 4]> {
    match values {
        [west, south, east, north] => Some([*west, *south, *east, *north]),
        _ => None,
    }
}
```
The handler's only box refusal is that (wire-unreachable) length case — src/ops/autocomplete.rs:296-308:
```
        if let Some(values) = bounding_box {
            let Some(area) = crate::state::bounding_box(values) else {
                return Err(AutocompleteErrorModeled::ValidationException(
                    crate::state::validation_exception(
                        crate::state::REASON_FIELD_VALIDATION_FAILED,
                        "Filter.BoundingBox",
                        crate::state::must_be_length("Filter.BoundingBox", values.len(), 4),
```
while the circle's centre in the SAME handler goes through `position` — autocomplete.rs:310 (`let Some(center) = crate::state::position(&circle.center) else {`).

The `@length 4..4` is already answered before the handler runs — src/service/validation.rs:185-186: `let violations = refusing_violations::<O>(protocol, req); if let Some(exception) = boundary_exception(O::NAME, &violations) {`.

The silent-empty path — state.rs:2195-2203 `box_contains`: `let within_longitude = if west <= east { ... } else { longitude >= west || longitude <= east };` (NaN takes the else branch and both comparisons are false).

The handler itself declares the three members interchangeable — autocomplete.rs:257-262: "they are alternative ways to say WHERE, so two of them cannot hold at once", and state.rs:228 `pub const AREA_GROUP: [&str; 3] = ["BiasPosition", "Filter.BoundingBox", "Filter.Circle"];`.

Test coverage: `tests/all/catalog_coverage_and_position_resolution.rs:498 a_bounding_box_keeps_the_matches_inside_it` only uses in-range boxes, and `tests/all/catalog_coverage_and_position_resolution.rs:1070 a_refusal_names_the_member_at_fault_and_the_rule_it_broke` pins no box-coordinate refusal, so nothing in the crate justifies the divergence.

## Steps to Reproduce

1. POST /v2/autocomplete with {"QueryText": "Pari", "Filter": {"BoundingBox": [-500.0, -500.0, 500.0, 500.0]}} — the request is answered 200 over the whole catalog instead of being refused the way a `BiasPosition` of [-500.0, -500.0] is.
2. POST /v2/autocomplete with {"QueryText": "Pari", "BiasPosition": [-500.0, -500.0]} — observe the ValidationException `position` produces, i.e. the contract the crate says applies "whichever member it arrived on".
3. POST /v2/autocomplete with {"QueryText": "Pari", "Filter": {"BoundingBox": ["NaN-equivalent non-finite doubles"]}} (any body whose four box doubles are non-finite) — the request is answered 200 with an empty `ResultItems` rather than refused.
4. Repeat with /v2/suggest, /v2/search-text and /v2/search-nearby, which call the same `crate::state::bounding_box` helper.
