Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 4c1e7bc2cf305f6e085e38a00e686bb7a861d42f

# Autocomplete reports Distance 0 when the search area is given as Filter.Circle

_Filed: 2026-12-02T05:38:20Z_
_Operation: Autocomplete | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `4c1e7bc2cf305f6e085e38a00e686bb7a861d42f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`AutocompleteResultItem$Distance` is modelled as the distance from the CENTER OF THE SEARCH AREA. Autocomplete's handler treats `BiasPosition`, `Filter.BoundingBox` and `Filter.Circle` as three mutually exclusive ways of naming that search area (it refuses a request that sets two of them), but it only ever measures `Distance` from `BiasPosition`. A request that names its area with `Filter.Circle` — whose `Center` member is `@required` and documented as "The center position in World Geodetic System (WGS 84) format" — therefore gets `Distance: 0` on every result item, even though the handler has just computed the distance from that very centre in order to apply the circle's radius and then throws the value away. Because the three members are mutually exclusive, a circle request can never also carry a bias, so there is no request form in which a circle-shaped search area ever produces a measured distance.

## Evidence

Smithy, `smithy_query(query="doc",shape="AutocompleteResultItem",member="Distance")`: "The distance in meters between the center of the search area and this result. Useful to evaluate how far away from the original bias position the result is."

Smithy, `FilterCircle$Center` (`smithy_query(query="shape",shape="FilterCircle")`): `"Center": {"target": "Position", "required": true, ... "doc": "<p>The center position in World Geodetic System (WGS 84) format: [longitude, latitude].</p>"}`.

The handler computes the distance from that centre and discards it — services/service-com-amazonaws-geoplaces-placesservice/src/ops/autocomplete.rs:324-327:
```
            candidates.retain(|candidate| {
                crate::state::distance_metres(center, state.places[candidate.index].position)
                    <= circle.radius
            });
```
and then sets `Distance` only from the bias — autocomplete.rs:330-337:
```
        // `Distance` is measured from the position the caller biased towards; with
        // no bias there is no reference point, so it keeps its modeled default of 0.
        if let Some(bias) = bias {
            for candidate in &mut candidates {
                candidate.distance =
                    crate::state::distance_metres(bias, state.places[candidate.index].position);
```
The reported value is that untouched field — autocomplete.rs:408: `distance: candidate.distance,`, initialised to `distance: 0` in `crate::state::...::candidates` (src/state.rs:3266).

The same handler enforces that a circle request cannot also carry a bias — autocomplete.rs:263-276 (`if present.len() > 1 { ... only_one_of_exception(&crate::state::AREA_GROUP, &present) }`), so the bias branch is unreachable for a circle request.

Test coverage: `tests/all/autocomplete_completions.rs:788 the_ways_of_saying_where_are_mutually_exclusive` and `tests/all/autocomplete_completions.rs:857 a_filter_keeps_only_the_completions_that_possess_what_it_asks_for` exercise the area members but assert nothing about `Distance`; no test in the crate pins `Distance == 0` for a `Filter.Circle` request (the only `Distance == 0` assertion is `tests/all/suggest_suggestions.rs:569-583`, for a request that names NO area at all).

## Steps to Reproduce

1. POST /v2/autocomplete with body {"QueryText": "Pike", "Filter": {"Circle": {"Center": [-122.340810, 47.608849], "Radius": 5000}}}
2. Observe that result items are correctly restricted to places within 5000 m of the centre, so the handler did compute each place's distance from that centre.
3. Observe that every returned item carries `Distance: 0` (or omits the member, reading as its modelled default of 0) instead of the distance between the circle's `Center` and the result, which `AutocompleteResultItem$Distance` documents as "the distance in meters between the center of the search area and this result".
4. Compare with POST /v2/autocomplete and {"QueryText": "Pike", "BiasPosition": [-122.340810, 47.608849]}, which returns the measured distances.
