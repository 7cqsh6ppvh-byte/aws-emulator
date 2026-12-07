Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: 48f6274aa380f2313834b19e8bdfd7655e5f66c4

# The filter-dimension table is spelled twice in the list handler, so the value set and the record lookup can drift

_Filed: 2026-12-05T03:12:18Z_
_Operation: ListDiscoverableRegistryRecords | Class: maintainability_

> _Note: this issue was identified against the code base at commit `48f6274aa380f2313834b19e8bdfd7655e5f66c4`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`ListDiscoverableRegistryRecords` decides two things about each `RegistryRecordFilterName` dimension: which values that dimension admits (used to refuse a filter value), and how that dimension is read off a stored record (used to apply the filter). The handler implements both as SEPARATE `match` statements on `filter.name`, each with its own "Unreachable" fallback arm, so the set of filter dimensions is enumerated twice in this one file. A dimension added to (or renamed in) `RegistryRecordFilterName` compiles after only one of the two arms is edited: adding the name to `admissible_values` alone makes the filter validate and then silently match nothing (the `_ => false` arm in `matches_filters`), and adding it to `matches_filters` alone makes every value of it refused (the `_ => &[]` arm in `admissible_values`). The same crate already fixed exactly this shape of duplication for the search read's filterable fields, where the admissibility check and the value lookup were collapsed into ONE table whose doc states the rule — `FILTERABLE_RECORD_FIELDS`, with `record_field_value` as "the one lookup into [`FILTERABLE_RECORD_FIELDS`] that both the admissibility check and the value lookup go through". The list read's two dimensions are not held that way. One table pairing each filter name with its admissible value set and its record reader removes the drift; every refusal sentence, every served page and every existing test stay byte-for-byte the same.

## Evidence

Copy 1 — which values a dimension admits, services/service-com-amazonaws-agentregistry-agentregistry/src/ops/list_discoverable_registry_records.rs:368-375:
```
fn admissible_values(filter_name: &str) -> &'static [&'static str] {
    match filter_name {
        FILTER_RECORD_TYPE => RECORD_TYPE_VALUES,
        FILTER_DESCRIPTOR_TYPE => &crate::state::DESCRIPTOR_TYPE_KEYS,
        // Unreachable: an unsupported filter name is refused above.
        _ => &[],
    }
}
```

Copy 2 — how the same dimension is read off a record, src/ops/list_discoverable_registry_records.rs:387-395:
```
        match filter.name.as_str() {
            FILTER_RECORD_TYPE => value == &record.record_type,
            FILTER_DESCRIPTOR_TYPE => record
                .descriptor_types()
                .iter()
                .any(|present| present == value),
            // Unreachable: an unsupported filter name is refused above.
            _ => false,
        }
```
(the two names both arms dispatch on are the same two constants, src/ops/list_discoverable_registry_records.rs:322 `const FILTER_RECORD_TYPE: &str = "recordType";` and :325 `const FILTER_DESCRIPTOR_TYPE: &str = "descriptorType";`)

The sibling read in THIS crate already holds the identical rule once — src/ops/search_discoverable_registry_records.rs:537-543:
```
/// Which fields a filter may name and what each of them resolves to are ONE table: a field
/// is filterable exactly because this table says how to read it, so a field admitted with
/// no value to read ... is not expressible.
```
src/ops/search_discoverable_registry_records.rs:544-556 holds the `(name, accessor)` pairs, and :558-566 `fn record_field_value(...)` is documented as "the one lookup into [`FILTERABLE_RECORD_FIELDS`] that both the admissibility check and the value lookup go through" — the shape the list read's two matches are missing.

That the dispatch is a table rather than two rules is visible even in this crate's tests, which hold it as one function: tests/all/registry_read_refusals.rs:636-642 `fn dimension_values(filter_name: &str) -> Vec<&'static str> { match filter_name { "recordType" => RECORD_TYPE_VALUES.to_vec(), "descriptorType" => DESCRIPTOR_TYPE_KEYS.to_vec(), ...`.

Test coverage that must stay unchanged by the collapse: tests/all/registry_read_refusals.rs:720 `a_filter_carrying_any_number_of_values_but_one_is_refused`, :769 `a_filter_value_the_named_dimension_does_not_have_is_refused`, :926 `every_value_the_filtered_dimension_has_is_served_and_narrows_the_page`, tests/all/discovery_read_path.rs:715 `list_applies_filters_conjunctively`, and tests/all/enum_value_set_order.rs:295 `the_set_reads_alike_at_every_position_the_filter_list_admits`.

## Steps to Reproduce

1. Read services/service-com-amazonaws-agentregistry-agentregistry/src/ops/list_discoverable_registry_records.rs:368-375 (`admissible_values`) and :381-397 (`matches_filters`): both dispatch on the same two `RegistryRecordFilterName` constants, in two independent `match` statements with independent fallback arms.
2. Compare with src/ops/search_discoverable_registry_records.rs:544-566, where the same two concerns (which names a filter may carry, and how each resolves against a record) are ONE table reached through one lookup.
3. Simulate the drift: add a third value to `RegistryRecordFilterName` and name it only in `admissible_values`. The crate compiles, the filter is accepted, and `matches_filters` falls into `_ => false`, so every record is filtered out — a 200 with an empty page instead of a refusal or a match.
4. Collapse the two matches into one `(name, admissible values, record reader)` table and re-run `cargo test -p service-com-amazonaws-agentregistry-agentregistry`: the filter refusal and filter application tests named in the evidence must pass unchanged.
