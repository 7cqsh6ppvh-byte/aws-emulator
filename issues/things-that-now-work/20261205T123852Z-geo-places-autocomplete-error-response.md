Issue-Severity: MEDIUM
Issue-Gap-Class: error-response
Issue-Commit: c348ec982aa9fdc236afd84ecf7b96924d74ecbd

# A position outside the WGS 84 range is refused with a length rule it did not break

_Filed: 2026-12-05T12:38:52Z_
_Operation: Autocomplete | Class: error-response_

> _Note: this issue was identified against the code base at commit `c348ec982aa9fdc236afd84ecf7b96924d74ecbd`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

Every handler that reads a coordinate pair validates it through `crate::state::position`, which returns `None` for TWO different failures: a list that is not exactly two elements, and a two-element pair that is outside the WGS 84 range. Each handler words the single refusal it has for both as a LENGTH violation via `crate::state::must_be_length(member, values.len(), 2)`.

Because the modeled `@length 2..2` on `Position` is enforced at the boundary before the handler runs (proved by the pinned test for the 3-element case), the handler branch is reachable on the wire ONLY for the WGS 84 failure — so the only message a client can ever receive from it names a rule the request did not break: a 2-element `BiasPosition` of `[1.0e9, 10.0]` is refused with "'BiasPosition' must have a length of at most 2", which is byte-for-byte the message a genuinely 3-element list gets. The two failures are indistinguishable, and the stated wording rule of the crate ('naming the member at fault and the rule it broke') is broken.

For `Filter.Circle.Center` it is worse: `FilterCircle$Center` is modeled `@length 2..2` and `@required`, so the length can never be wrong by the time the handler runs, making the length sentence unconditionally false there.

The crate already has the mechanism for a non-constraint rule — `member_rule` — and uses it for exactly this kind of failure in `resolve_political_view` ("must be an ISO 3166-1 alpha-2 or alpha-3 country code."). The position path does not.

Same defect, same shared helper, at every call site (fix them together):
- `src/ops/autocomplete.rs:240-255` (`BiasPosition`), `:309-323` (`Filter.Circle.Center`)
- `src/ops/suggest.rs:251-266`, `:316-330`
- `src/ops/search_text.rs:378-393`, `:419-433`
- `src/ops/geocode.rs:299-314`
- `src/ops/reverse_geocode.rs:221-234` (`QueryPosition`)
- `src/ops/search_nearby.rs:209-222` (`QueryPosition`)

## Evidence

The helper admits it folds two different failures into one return value — `src/state.rs:313-316`:
```
/// A `[longitude, latitude]` pair taken from a modeled `Position` list, or `None`
/// when the list is not exactly two elements (the modeled `len 2..2` is refused at
/// the boundary, so that part only guards an in-process caller) or the pair is not
/// a position at all.
```
The wording helper documents the contract the call sites break — `src/state.rs:2513-2515`:
```
/// A value whose `@length` pins one exact size (`Position` is `len 2..2`), worded
/// by the bound it actually broke — the same wording the boundary validator gives
/// that member, so one rule reads alike wherever it is caught.
```
and the module's stated rule — `src/state.rs:2474-2476`:
```
// geo-places states an input-validation failure as a short sentence naming the
// member at fault and the rule it broke, derived from the request and the
// member's modeled constraint — never as prose written at the call site.
```
The call site, `src/ops/autocomplete.rs:239-253`:
```
// A bias that is not a WGS 84 two-element position is refused, not ignored.
let bias = match input.bias_position.as_deref() {
    None => None,
    Some(values) => match crate::state::position(values) {
        Some(bias) => Some(bias),
        None => {
            return Err(AutocompleteErrorModeled::ValidationException(
                crate::state::validation_exception(
                    crate::state::REASON_FIELD_VALIDATION_FAILED,
                    "BiasPosition",
                    crate::state::must_be_length("BiasPosition", values.len(), 2),
```
`must_be_length` with `length == required` yields the at-most sentence — `src/state.rs:2516-2522`:
```
pub fn must_be_length(member: &str, length: usize, required: usize) -> String {
    if length < required { must_be_at_least_long(member, required as i64) }
    else { must_be_at_most_long(member, required as i64) }
```
The crate's own precedent for a rule that is not a modeled bound — `src/state.rs:3059-3067`:
```
            validation_exception(
                REASON_FIELD_VALIDATION_FAILED,
                "PoliticalView",
                member_rule(
                    "PoliticalView",
                    "must be an ISO 3166-1 alpha-2 or alpha-3 country code.",
```
Test coverage: `tests/all/validation_field_paths.rs:253-259` pins the length sentence for the GENUINE wrong-length case ("`Position` is `@length 2..2`: the list is the wrong SIZE" -> `clause("QueryPosition", "must have a length of at most 2")`), while `tests/all/reverse_geocode_positions.rs:417-473` (`a_position_outside_the_wgs84_range_is_refused`) asserts only `status == 400` and `error_code() == "ValidationException"` for the out-of-range case — no test pins the misleading message, so correcting it breaks nothing.

## Steps to Reproduce

1. POST /v2/autocomplete with body {"QueryText": "Space", "BiasPosition": [1.0e9, 10.0]} — a two-element list, so the modeled @length 2..2 holds.
2. Observe HTTP 400 ValidationException whose Message and FieldList entry read "'BiasPosition' must have a length of at most 2" — a length rule the request satisfied; the rule actually broken is the documented WGS 84 range.
3. POST /v2/autocomplete with {"QueryText": "Space", "BiasPosition": [-122.3493, 47.6205, 10.0]} and observe the identical message, so a client cannot tell the two failures apart.
4. POST /v2/search-text with {"QueryText": "Seattle", "Filter": {"Circle": {"Center": [1.0e9, 10.0], "Radius": 1000}}} — the message claims 'Filter.Circle.Center' must have a length of at most 2, a bound the boundary validator already guarantees.
