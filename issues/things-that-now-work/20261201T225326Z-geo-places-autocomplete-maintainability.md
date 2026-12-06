Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: f1afbe5f314a7ecfb93125606febea6b43a04e1d

# The BiasPosition/BoundingBox/Circle area validate-and-filter block is copied verbatim into three handlers

_Filed: 2026-12-01T22:53:26Z_
_Operation: Autocomplete | Class: maintainability_

> _Note: this issue was identified against the code base at commit `f1afbe5f314a7ecfb93125606febea6b43a04e1d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

Autocomplete, SearchText and Suggest each carry their own copy of the same area logic: validate `BiasPosition` as a WGS 84 pair or refuse, validate `Filter.BoundingBox` as four coordinates or refuse and then retain the places inside it, validate `Filter.Circle.Center` as a WGS 84 pair or refuse and then retain the places within `circle.radius`, and finally recompute `candidate.distance` from the bias. The three copies are character-for-character identical apart from the operation's error-enum name (`AutocompleteErrorModeled` / `SearchTextErrorModeled` / `SuggestErrorModeled`) and incidental line wrapping, so a fix to one of them (a field path, a reason code, the containment test used, the order the refusals are raised in) silently leaves the other two behind.

The crate already keeps every primitive this block is made of in one place — `crate::state::position`, `crate::state::bounding_box`, `crate::state::distance_metres`, `crate::state::within_bounding_box`, `crate::state::validation_exception`, `crate::state::must_be_length`, `crate::state::members_present` — so the missing piece is the one function that composes them; the pattern for it is exactly `crate::state::non_empty` and `check_max_results_up_to`, which the same three handlers already share. Extracting it (a helper returning either the validated area or the `ValidationException` to lift into the caller's own error enum) leaves every response byte and every existing test unchanged.

## Evidence

Copy 1 — services/service-com-amazonaws-geoplaces-placesservice/src/ops/autocomplete.rs:296-328:
```
        if let Some(values) = bounding_box {
            let Some(area) = crate::state::bounding_box(values) else {
                return Err(AutocompleteErrorModeled::ValidationException(
                    crate::state::validation_exception(
                        crate::state::REASON_FIELD_VALIDATION_FAILED,
                        "Filter.BoundingBox",
                        crate::state::must_be_length("Filter.BoundingBox", values.len(), 4),
                    ),
                )
                .into());
            };
            candidates.retain(|candidate| state.places[candidate.index].within_bounding_box(area));
        }
        if let Some(circle) = circle {
            let Some(center) = crate::state::position(&circle.center) else {
...
            candidates.retain(|candidate| {
                crate::state::distance_metres(center, state.places[candidate.index].position)
                    <= circle.radius
            });
        }
```
Copy 2 — services/service-com-amazonaws-geoplaces-placesservice/src/ops/search_text.rs:402-438 (same statements, `SearchTextErrorModeled`).
Copy 3 — services/service-com-amazonaws-geoplaces-placesservice/src/ops/suggest.rs:303-335 (same statements, `SuggestErrorModeled`).
The `BiasPosition` validation is likewise triplicated: autocomplete.rs:240-255, search_text.rs:378-393, suggest.rs:251-266, as is the distance recomputation (autocomplete.rs:332-337, search_text.rs:442-447, suggest.rs:339-344).

The shared-helper pattern the crate already uses for the same three handlers: services/service-com-amazonaws-geoplaces-placesservice/src/state.rs:2751-2756 `pub fn non_empty(...)` — "Shared by every operation that declares a filter." — and state.rs:2769-2776 `check_max_results_up_to`.

Tests that pin the behaviour this refactor must not change: tests/all/catalog_coverage_and_position_resolution.rs:498 `a_bounding_box_keeps_the_matches_inside_it`, tests/all/catalog_coverage_and_position_resolution.rs:1560 `an_area_refusal_names_the_group_and_only_the_members_the_request_set` (covers all three operations), tests/all/suggest_suggestions.rs:565 `suggest_answers_within_the_area_the_request_names`, tests/all/result_item_composition.rs:806 `search_text_measures_distance_from_the_bias_position`.

## Steps to Reproduce

1. Open src/ops/autocomplete.rs:296-328, src/ops/search_text.rs:402-438 and src/ops/suggest.rs:303-335 side by side; the three blocks differ only in the error-enum name.
2. Repeat for the BiasPosition validation (autocomplete.rs:240-255, search_text.rs:378-393, suggest.rs:251-266) and the bias distance loop (autocomplete.rs:332-337, search_text.rs:442-447, suggest.rs:339-344).
3. Change one copy (e.g. the `Filter.Circle.Center` field path) and observe that the other two still emit the old value, with no test or type forcing them to agree.
