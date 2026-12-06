Issue-Severity: MEDIUM
Issue-Gap-Class: error-response
Issue-Commit: 6047d0b77f808934fd9db832855f5dc4004fff05

# A position outside the WGS 84 range is refused with a @length rule the value does not break

_Filed: 2026-12-02T01:47:17Z_
_Operation: ReverseGeocode | Class: error-response_

> _Note: this issue was identified against the code base at commit `6047d0b77f808934fd9db832855f5dc4004fff05`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`crate::state::position` returns `None` for two different reasons — a list that is not exactly two elements, and a two-element pair outside the WGS 84 range — but every handler that calls it reports the SAME refusal, built by `must_be_length(member, values.len(), 2)`. The modelled `len 2..2` is already enforced at the boundary before the handler runs, so in practice EVERY refusal produced on this path is a WGS-84-range violation that is then stated as a length rule: a request with `QueryPosition: [500.0, 95.0]` is answered `'QueryPosition' must have a length of at most 2` for a list whose length IS 2, and the `FieldList` entry carries the same self-contradictory sentence. The actual rule the value broke is never stated.

The crate already words this exact kind of failure correctly elsewhere: `resolve_political_view` refuses a code that satisfies the modelled `@pattern` but names no country with its own sentence (`'PoliticalView' must be an ISO 3166-1 alpha-2 or alpha-3 country code.`) instead of reusing the pattern message. The position paths skip that treatment.

Same defect on the same helper in Autocomplete (`BiasPosition`), Geocode (`BiasPosition`), SearchNearby (`QueryPosition`), SearchText (`BiasPosition`, `Filter.Circle.Center`) and Suggest (`BiasPosition`).

## Evidence

The handler comment states the two-part rule, and the code under it states only one of them — services/service-com-amazonaws-geoplaces-placesservice/src/ops/reverse_geocode.rs:218-234:
```
// The modeled `len 2..2` is refused at the boundary; this keeps an
// in-process caller to the same contract instead of guessing a position.
// `position` also holds the pair to the WGS 84 range the member documents.
let Some(query_position) = crate::state::position(&input.query_position) else {
    return Err(... crate::state::must_be_length("QueryPosition", input.query_position.len(), 2) ...)
```

The helper's own doc names both reasons — services/service-com-amazonaws-geoplaces-placesservice/src/state.rs:313-316: "A `[longitude, latitude]` pair taken from a modeled `Position` list, or `None` when the list is not exactly two elements (the modeled `len 2..2` is refused at the boundary, so that part only guards an in-process caller) or the pair is not a position at all." (range test at state.rs:387-393 `is_wgs84`).

The message it produces — services/service-com-amazonaws-geoplaces-placesservice/src/state.rs:2488-2494:
```
pub fn must_be_length(member: &str, length: usize, required: usize) -> String {
    if length < required { must_be_at_least_long(member, required as i64) }
    else { must_be_at_most_long(member, required as i64) }
}
```
with `must_be_at_most_long` = `'{member}' must have a length of at most {maximum}` (state.rs:2481-2483). For a length-2 out-of-range pair this yields "must have a length of at most 2".

The sibling path that does word a semantic failure of its own — services/service-com-amazonaws-geoplaces-placesservice/src/state.rs:3031-3040: `member_rule("PoliticalView", "must be an ISO 3166-1 alpha-2 or alpha-3 country code.")`.

Nothing pins the wrong wording: tests/all/reverse_geocode_positions.rs:417-473 (`a_position_outside_the_wgs84_range_is_refused`) asserts only `status == 400` and `error_code() == "ValidationException"`, while the tests that DO pin "must have a length of at most 2" use genuinely 3-element lists (tests/all/catalog_coverage_and_position_resolution.rs:1183-1184, tests/all/validation_field_paths.rs:254-259).

## Steps to Reproduce

1. POST /v2/reverse-geocode with {"QueryPosition": [500.0, 95.0]}
2. Observe HTTP 400 ValidationException whose Message and FieldList entry read "'QueryPosition' must have a length of at most 2" — for a list of length 2
3. Repeat with POST /v2/search-text {"QueryText": "Seattle", "BiasPosition": [500.0, 95.0]} and with Filter.Circle.Center set to the same pair: the same length sentence is returned
4. Compare with GET /v2/place/{id}?political-view=ZZ, where a code that passes the pattern but names no country is refused with its own rule ("must be an ISO 3166-1 alpha-2 or alpha-3 country code.")
