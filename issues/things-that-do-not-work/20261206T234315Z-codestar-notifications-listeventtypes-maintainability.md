Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: dd8490a1e5b8b8f54f8b0eacce2cd5d31df5a2e5

# The OR-within-a-name / AND-across-names filter match is written out once per listing handler, though the crate states that rule lives in crate::state

_Filed: 2026-12-06T23:43:15Z_
_Operation: ListEventTypes | Class: maintainability_

> _Note: this issue was identified against the code base at commit `dd8490a1e5b8b8f54f8b0eacce2cd5d31df5a2e5`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

This crate deliberately centralises every rule the three paginated listings share: `crate::state::grouped_filters` collapses `Filters` (and applies the entry bound and the filter-name check), and `crate::state::take_page` slices the page and mints the token — the latter after an earlier maintainability issue (`20261125T164247Z-codestar-notifications-listnotificationrules-maintainability.md`, fixed) removed three verbatim copies of the page computation.

The *other* half of the filter rule — the fold that actually implements "the values given for one name are ORed, the names are ANDed" (`grouped.iter().all(|(name, values)| values.iter().any(..))`) — is still written out three times, once per listing handler, each copy differing only in the per-item predicate it calls (`entry_satisfies` / `rule_satisfies` / `target_satisfies`). The handlers' own comments claim this rule lives in `crate::state`, so the three copies can drift from each other (e.g. one copy becoming `any`/`any` or `all`/`all`) while the comment keeps asserting a single shared rule.

Fix shape: have `crate::state` expose the match over the collapsed filter list (taking the per-item predicate as a closure), as it already exposes the grouping and the page slice; the three handlers keep their own `*_satisfies` tables. No response changes, no test changes.

## Evidence

The rule the crate says is shared, in the state module:

- `src/state.rs:1028-1031`: "Collapse a listing's `Filters` into one entry per filter NAME, holding the values given for it: a name's values are ORed and the names are ANDed, as `Filters` documents, **so a later match is one pass over the collapsed list** rather than a re-scan of the request per item per name."
- `src/state.rs:988-989` (the precedent for centralising a listing computation): "ONE computation for every paginated operation, whatever each one pages over."
- `src/ops/list_notification_rules.rs:140-144`: "Check and collapse the request's filters ONCE ... the bound on how many a request may carry, the filter names this operation's own enum lists, and **the OR-within-a-name / AND-across-names grouping** (`Filters`' own documentation) **are the same for every listing this service serves, so they live in `crate::state`**." (the same sentence appears verbatim at `src/ops/list_targets.rs:142-146` and `src/ops/list_event_types.rs:163-166`).

The three copies of the fold that rule describes:

- `src/ops/list_event_types.rs:191-197`:
```rust
            .filter(|(_, entry)| {
                grouped.iter().all(|(name, values)| {
                    values
                        .iter()
                        .any(|value| entry_satisfies(entry, name, value))
                })
            })
```
- `src/ops/list_notification_rules.rs:182-188`:
```rust
            .filter(|rule| {
                grouped.iter().all(|(name, values)| {
                    values
                        .iter()
                        .any(|value| rule_satisfies(rule, name, value))
                })
            })
```
- `src/ops/list_targets.rs:182-188`:
```rust
            .filter(|target| {
                grouped.iter().all(|(name, values)| {
                    values
                        .iter()
                        .any(|value| target_satisfies(target, name, value))
                })
            })
```

Existing tests that pin the behaviour the three copies must keep identical (so the fix must leave them passing unchanged):
- `tests/all/list_event_types.rs:120` `filters_select_from_the_catalog_oring_one_name_and_anding_across_names`
- `tests/all/list_targets.rs:238` `filters_or_within_a_name_and_and_across_names`
- `tests/all/notification_rule_lifecycle.rs:1676` `filters_or_within_a_name_and_and_across_names`
- `tests/all/rule_id_identity.rs:602,635` (the OR within one name, over `ListNotificationRules`)

## Steps to Reproduce

1. Read `src/state.rs:1028-1057`: `grouped_filters` is the shared half of the filter rule, documented as existing "so a later match is one pass over the collapsed list", and `take_page` (`src/state.rs:980-998`) is the shared page computation.
2. Read `src/ops/list_event_types.rs:191-197`, `src/ops/list_notification_rules.rs:182-188` and `src/ops/list_targets.rs:182-188`: the `all(..)`/`any(..)` fold that implements OR-within-a-name and AND-across-names is spelled out three times, differing only in the `*_satisfies` predicate.
3. Compare with the handler comments at `src/ops/list_notification_rules.rs:140-144` (repeated in the two sibling handlers), which assert that the OR/AND rule "live[s] in `crate::state`" — half of it does not.
4. Note the fixed precedent `20261125T164247Z-codestar-notifications-listnotificationrules-maintainability.md`, which removed the same kind of three-way copy for the page/next-token computation.
