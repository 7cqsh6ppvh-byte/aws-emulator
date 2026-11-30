Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: 1c72814831f44db89d7179343f869a19df68fe6f

# The automation-event selection (retrieval scope, window, filters, OU restriction) and its two-clause refusal are written out twice, once per event listing, against the crate's own single-home convention for a selection two operations share

_Filed: 2026-11-29T05:27:30Z_
_Operation: ListAutomationEvents | Class: maintainability_

> _Note: this issue was identified against the code base at commit `1c72814831f44db89d7179343f869a19df68fe6f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`ListAutomationEvents` and `ListAutomationEventSummaries` report over one and the same set of automation events — the summary's own comment says so ("the same selection `ListAutomationEvents` reports"). That shared selection is nevertheless open-coded TWICE: each handler independently (a) refuses a value-less filter and an empty/inverted time range in the same order with the same message, (b) canonicalises `organizationalUnitIds` into the same membership set, (c) builds the same four-part page fingerprint tuple, (d) derives `window_start` through `effective_window_start`, (e) calls `guard.events.settle_due(now)`, and (f) applies the identical three-clause predicate `within_window(..) && event_matches_filters(..) && row_is_in_organizational_units(..)` over `guard.retrievable_events(&hierarchy)`.

The crate states the opposite convention for the OTHER pair of operations that share a selection. `crate::state::previewed_actions` single-homes the preview selection read by both preview operations, and `crate::state::preview_selection_violation` single-homes the refusal that guards it, each with a doc explaining why: so the two "cannot drift apart over which requests they refuse or how they word the refusal". The event pair gets no such home, so the two copies can drift — a clause added, reordered or reworded in one handler silently stops applying in the other, which is exactly the class of defect the crate has already had fixed between its two tag-write paths (`20261029T122156Z-compute-optimizer-automation-tagresource-error-response`) and between its two rule-write paths (`20261116T071441Z-compute-optimizer-automation-updateautomationrule-error-response`).

The fix is to move the shared refusal and the shared selection predicate into `src/state.rs` beside `retrievable_events` (as `previewed_actions`/`preview_selection_violation` already are) and have both handlers call them. No response body and no existing test changes: the two copies are byte-for-byte the same rules today, so single-homing them is observable only as the absence of the second copy.

## Evidence

The crate's own convention, stated twice in `state.rs` for the OTHER pair of operations that share a selection —
services/service-com-amazonaws-computeoptimizerautomation-computeoptimizerautomationservice/src/state.rs:1733
```
/// A preview request names its selection the same way whichever preview
/// operation reads it — `ListAutomationRulePreview` reports the selected actions
/// one by one and `ListAutomationRulePreviewSummaries` aggregates the very same
/// set — so the selection lives here once.
```
services/.../src/state.rs:1773
```
/// The selection a preview request names is read by both preview operations
/// ([`previewed_actions`]), so what makes a selection refusable is judged here
/// once as well: a request one preview operation cannot evaluate is one the
/// other cannot evaluate either, and the two cannot drift apart over which
/// requests they refuse or how they word the refusal.
```
(the helpers themselves: `pub fn previewed_actions` at src/state.rs:1745, `pub fn preview_selection_violation` at src/state.rs:1788)

The event pair asserts the same shared-selection property but has no shared home —
services/.../src/ops/list_automation_event_summaries.rs:333
```
        // The matching events, grouped by `eventStatus`: out of the events this
        // caller may RETRIEVE — its own account's, and each currently reachable
        // member account's, judged per call
        // (`crate::state::…::retrievable_events`), the same selection
        // `ListAutomationEvents` reports.
```

Copy 1 — the refusal, services/.../src/ops/list_automation_events.rs:182
```
        if let Some(report) = crate::state::filters_violation(&filters) {
            return Err(invalid_parameter(report));
        }
```
services/.../src/ops/list_automation_events.rs:191
```
        if !crate::state::time_range_is_valid(input.start_time_inclusive, input.end_time_exclusive)
        {
            return Err(invalid_parameter(
                crate::state::INVALID_TIME_RANGE_MESSAGE.to_string(),
            ));
        }
```
Copy 2 — the same two clauses in the same order, services/.../src/ops/list_automation_event_summaries.rs:206
```
        if let Some(report) = crate::state::filters_violation(&filters) {
            return Err(invalid_parameter(report));
        }
```
services/.../src/ops/list_automation_event_summaries.rs:243
```
        if !crate::state::time_range_is_valid(start_date, end_date) {
            return Err(invalid_parameter(
                crate::state::INVALID_TIME_RANGE_MESSAGE.to_string(),
            ));
        }
```

Copy 1 — the selection predicate, services/.../src/ops/list_automation_events.rs:286
```
        let served: Option<(Vec<AutomationEvent>, Option<String>)> = crate::state::resume_page(
            guard
                .retrievable_events(&hierarchy)
                .filter(|event| {
                    crate::state::within_window(
                        event.created_timestamp,
                        Some(window_start),
                        input.end_time_exclusive,
                    )
                })
                .filter(|event| crate::state::event_matches_filters(event, &filters))
                .filter(|event| {
                    crate::state::row_is_in_organizational_units(
                        &hierarchy,
                        Some(event.account_id.as_str()),
                        organizational_unit_ids.as_deref(),
                    )
                })
```
Copy 2 — the identical three clauses, services/.../src/ops/list_automation_event_summaries.rs:341
```
        let grouped = crate::state::group_events_by_event_status(
            guard
                .retrievable_events(&hierarchy)
                .filter(|event| {
                    crate::state::within_window(
                        event.created_timestamp,
                        Some(window_start),
                        end_date,
                    )
                })
                .filter(|event| crate::state::event_matches_filters(event, &filters))
                .filter(|event| {
                    crate::state::row_is_in_organizational_units(
                        &hierarchy,
                        Some(event.account_id.as_str()),
                        organizational_unit_ids.as_deref(),
                    )
                }),
        );
```

The surrounding duplicated derivations, line for line:
- OU canonicalisation: list_automation_events.rs:203-206 vs list_automation_event_summaries.rs:254-257
- four-part page fingerprint tuple: list_automation_events.rs:217-225 vs list_automation_event_summaries.rs:269-277
- `effective_window_start`: list_automation_events.rs:263-264 vs list_automation_event_summaries.rs:318
- `guard.events.settle_due(now)`: list_automation_events.rs:275 vs list_automation_event_summaries.rs:331

Test coverage that pins the shared behaviour (so a single-homed version must keep passing unchanged):
- tests/all/automation_events.rs and tests/all/automation_event_summaries.rs (per-listing selection and projection)
- tests/all/disassociated_member_event_selection.rs:9 — "It holds for every operation that SELECTS over the event store, so the table below takes each row through both of them: `ListAutomationEvents` and `ListAutomationEventSummaries`"
- tests/all/event_window_floor.rs (the retrieval-window floor both handlers derive)
- tests/all/filter_value_lists.rs (the value-less-filter refusal both handlers raise)
- tests/all/store_lock_clock_reads.rs:368 — `every_event_reader_reports_the_status_the_store_holds_when_it_looks`, which drives both listings through the same contention

## Steps to Reproduce

1. Open services/service-com-amazonaws-computeoptimizerautomation-computeoptimizerautomationservice/src/ops/list_automation_events.rs and read lines 182-196 (the two-clause refusal) and 286-312 (the three-clause selection over `retrievable_events`).
2. Open services/service-com-amazonaws-computeoptimizerautomation-computeoptimizerautomationservice/src/ops/list_automation_event_summaries.rs and read lines 206-247 and 341-363: the same refusal in the same order and the same three-clause selection, written out a second time.
3. Open services/service-com-amazonaws-computeoptimizerautomation-computeoptimizerautomationservice/src/state.rs:1733-1745 and 1773-1788: `previewed_actions` and `preview_selection_violation` are the crate's single home for exactly this — the selection and the refusal shared by its OTHER pair of operations (`ListAutomationRulePreview` / `ListAutomationRulePreviewSummaries`) — with a doc saying the two must not be able to drift apart.
4. Confirm the drift risk is live: change one clause in one of the two event handlers (for example drop the `row_is_in_organizational_units` filter) and observe that the sibling listing still applies it, so the two listings no longer report over the same set of events while `list_automation_event_summaries.rs:333-340` still claims they do.
5. Fold the refusal and the selection predicate into `src/state.rs` beside `retrievable_events`, call them from both handlers, and re-run `tests/all/automation_events.rs`, `automation_event_summaries.rs`, `disassociated_member_event_selection.rs`, `event_window_floor.rs`, `filter_value_lists.rs` and `store_lock_clock_reads.rs`: every response and every assertion must be unchanged.
