Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 10aaa0ed4ac97ad7e55c2ee2e2469d2d3e840c70

# Suggest reports Distance 0 on every place suggestion when the area is Filter.Circle

_Filed: 2026-12-02T09:48:24Z_
_Operation: Suggest | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `10aaa0ed4ac97ad7e55c2ee2e2469d2d3e840c70`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`SuggestPlaceResult$Distance` is populated only when the request carries `BiasPosition`. A request that names its search area with `Filter.Circle` — which this handler accepts as one of three interchangeable ways of saying WHERE, and whose centre it already uses to compute each candidate's distance for the radius test — gets `Distance` left at the modelled default of 0 on every place suggestion, discarding the distance it just computed.

The handler's comment justifies the 0 with "with no bias there is no reference point", which is false on the circle path: `Filter.Circle.Center` is a reference point the code holds in `center`. The result is that two spellings of the same geographic intent (`BiasPosition: C` versus `Filter.Circle: {Center: C, Radius: r}`) differ in whether `Distance` is reported at all.

## Evidence

Both sides are in this one handler.
services/service-com-amazonaws-geoplaces-placesservice/src/ops/suggest.rs:331-334:
```
            candidates.retain(|candidate| {
                crate::state::distance_metres(center, state.places[candidate.index].position)
                    <= circle.radius
            });
```
services/service-com-amazonaws-geoplaces-placesservice/src/ops/suggest.rs:337-344:
```
        // `Distance` is measured from the position the caller biased towards; with
        // no bias there is no reference point, so it keeps its modeled default of 0.
        if let Some(bias) = bias {
            for candidate in &mut candidates {
                candidate.distance =
                    crate::state::distance_metres(bias, state.places[candidate.index].position);
            }
        }
```
and the reported member, services/service-com-amazonaws-geoplaces-placesservice/src/ops/suggest.rs:400: `                        distance: candidate.distance,`

The crate's own statement that the three are alternatives for the same thing, services/service-com-amazonaws-geoplaces-placesservice/src/state.rs:223-228:
```
/// The alternative ways a request says WHERE results should be: the group
/// Autocomplete, SearchText and Suggest each declare on their `BiasPosition`
/// member ...
pub const AREA_GROUP: [&str; 3] = ["BiasPosition", "Filter.BoundingBox", "Filter.Circle"];
```

Test coverage: tests/all/suggest_suggestions.rs:564 `suggest_answers_within_the_area_the_request_names` pins `Distance == 0` ONLY for the request that names no area at all ("With no reference position there is nothing to measure from", lines 569-583) and pins measured metres for `BiasPosition` (lines 588-610). The circle request at line 669 is used solely in the mutual-exclusion refusal rows, so no test justifies 0 for a circle.

## Steps to Reproduce

1. POST /v2/suggest with {"QueryText": "coffee", "Filter": {"Circle": {"Center": [-122.340810, 47.608849], "Radius": 5000}}}
2. Every `Place` suggestion reports `Distance` absent/0
3. POST /v2/suggest with {"QueryText": "coffee", "BiasPosition": [-122.340810, 47.608849]} — the same places report measured metres
4. Expected: the circle request measures from `Filter.Circle.Center`, the value suggest.rs:332 already computes
