Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: 38edd4e365188c5b39c7e4d72b688aa7ec95dc33

# Single-home the recommended-action selection the two recommended-action listings each write out in full

_Filed: 2026-11-30T17:17:46Z_
_Operation: ListRecommendedActionSummaries | Class: maintainability_

> _Note: this issue was identified against the code base at commit `38edd4e365188c5b39c7e4d72b688aa7ec95dc33`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

This crate states and follows a convention: when two operations report over the SAME store by the same query members, the selection and the refusal that guards it live in ONE place so the two cannot drift. It does this for the event pair (`src/state/event_selection.rs`, `EventSelection::resolve`/`events_positioned`/`page_fingerprint`) and for the preview pair (`crate::state::previewed_actions`, `preview_selection_violation`, `preview_selection_fingerprint`).

The third such pair — `ListRecommendedActions` and `ListRecommendedActionSummaries`, which select over `recommended_actions` by exactly the same three query members (`filters`, `organizationalUnitIds`, and the per-call retrieval scope) — is the one pair that has no shared home: each handler open-codes the identical empty-filter refusal, the identical `canonical_membership` reading of `organizationalUnitIds`, the identical page-fingerprint tuple, and the identical two-stage filter chain over `retrievable_actions`. Four copies of one rule in two files, which is exactly the drift the crate's own single-home convention exists to prevent (and which the crate has already had to repair once for the event pair).

Fix: move the selection and its refusal into one home in `state` (a `RecommendedActionSelection`, beside the `EventSelection` and `previewed_actions` it would mirror), and have both handlers call it. Every response and every existing test must stay byte-for-byte unchanged: the listing still pages the selection by position and the summary still aggregates the same iterator in the same order, so the aggregate row, its count and its savings are unchanged.

## Evidence

The convention, stated in this crate:

- `src/state/event_selection.rs:9-20`: "The two operations that report over the event store … select by the same four things: the retrieval scope the caller's standing gives it …, the half-open time window, the `filters` and the `organizationalUnitIds` restriction. So the selection lives here once, exactly as the preview selection both preview operations read lives in [`super::previewed_actions`], and what makes a selection refusable is judged here once as well … the two cannot drift apart over which events they report, which requests they refuse or how they word the refusal."

Copy 1 — `src/ops/list_recommended_actions.rs`:
- `:189-191` `if let Some(report) = crate::state::filters_violation(&filters) { return Err(invalid_parameter(report)); }`
- `:198-201` `let organizational_unit_ids = input.organizational_unit_ids.as_deref().map(crate::state::canonical_membership);`
- `:212-218` `let filter_fingerprint = crate::state::page_fingerprint(Self::NAME, &(crate::state::canonical_filters(&filters), organizational_unit_ids.clone()),);`
- `:277-293` `guard.retrievable_actions_positioned(&hierarchy).filter(|(_, action)| { crate::state::row_is_in_organizational_units(&hierarchy, action.account_id.as_deref(), organizational_unit_ids.as_deref(),) }).filter(|(_, action)| { crate::state::recommended_action_matches_filters(action, &filters) })`

Copy 2 — `src/ops/list_recommended_action_summaries.rs`:
- `:201-203` `if let Some(report) = crate::state::filters_violation(&filters) { return Err(invalid_parameter(report)); }`
- `:210-213` `let organizational_unit_ids = input.organizational_unit_ids.as_deref().map(crate::state::canonical_membership);`
- `:226-232` `let filter_fingerprint = crate::state::page_fingerprint(Self::NAME, &(crate::state::canonical_filters(&filters), organizational_unit_ids.clone()),);`
- `:283-297` `guard.retrievable_actions(&hierarchy).filter(|action| { crate::state::row_is_in_organizational_units(&hierarchy, action.account_id.as_deref(), organizational_unit_ids.as_deref(),) }).filter(|action| crate::state::recommended_action_matches_filters(action, &filters))`

For contrast, the pairs that DO have one home: `src/ops/list_automation_events.rs:192-198` and `src/ops/list_automation_event_summaries.rs:219-231` both call `crate::state::EventSelection::resolve(..)`; `src/ops/list_automation_rule_preview.rs:201-208` and `src/ops/list_automation_rule_preview_summaries.rs:206-213` both call `crate::state::preview_selection_violation(..)`.

Tests that pin the behaviour the refactor must not change:
- `tests/all/disassociated_member_retrieval.rs:151-203` (`assert_summaries_cover`) asserts the summary row counts and sums exactly the actions `ListRecommendedActions` reports, for every association state in the table (`:209-328`).
- `tests/all/recommended_actions.rs`, `tests/all/recommended_action_summaries.rs`, `tests/all/recommended_action_substring_filters.rs`, `tests/all/recommended_action_inventory.rs` cover the filter semantics and the aggregate row.
- `tests/all/filter_value_lists.rs` and `tests/all/filter_name_refusals.rs` cover the empty-filter refusal shared by both handlers; `tests/all/cross_operation_page_tokens.rs` covers the per-operation fingerprint.

## Steps to Reproduce

1. Read `src/state/event_selection.rs:1-28` for the crate's stated single-home rule for two operations that report over one store by the same query members.
2. Read `src/ops/list_recommended_actions.rs:189-298` and `src/ops/list_recommended_action_summaries.rs:201-298` side by side: the filter-empty refusal, the `canonical_membership` reading of `organizationalUnitIds`, the `page_fingerprint` tuple and the two-stage filter chain are written out twice.
3. Note that the event pair reaches the same four decisions through `crate::state::EventSelection` and the preview pair through `crate::state::previewed_actions`/`preview_selection_violation`/`preview_selection_fingerprint`, so only this pair keeps two copies that can drift.
4. Confirm no behaviour change is requested: `tests/all/disassociated_member_retrieval.rs:151-203` already requires the two handlers to agree on the selection, which is what the single home would make structural.
