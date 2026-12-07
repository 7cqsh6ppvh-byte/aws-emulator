Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: d4448f13c7c648e4f45018a1ab07bf74288a9ed8

# Filter-name admissibility is spelled twice in the list handler, and the first copy is dead code

_Filed: 2026-12-07T11:09:46Z_
_Operation: ListDiscoverableRegistryRecords | Class: maintainability_

> _Note: this issue was identified against the code base at commit `d4448f13c7c648e4f45018a1ab07bf74288a9ed8`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The list read decides "which names a `filters` entry may carry" in TWO places in its own handler, from two different sources.

Copy 1 (lines 158-169) walks the filters and refuses a name absent from the generated model catalogue `REGISTRY_RECORD_FILTER_NAME_VALUES`, with its own sentence naming the member `filters`.

Copy 2 (lines 193-200) resolves each filter through `filter_dimension`, the lookup into the hand-written `RECORD_FILTER_DIMENSIONS` table, and refuses with a sentence that blames the VALUE ("Invalid value for filter {name}: {value}") when the lookup returns `None` — which happens both for a value the dimension does not have AND for a NAME the table has no entry for.

Copy 1 is unreachable: `RegistryRecordFilter$name` targets the enum `RegistryRecordFilterName`, so the framework's constraint validator refuses a non-member name before `handle` runs, and the crate's own test suite pins that framework clause (`filters.{n}.member.name`) rather than the handler's sentence. So the handler's "is not a supported filter name" sentence can never reach a caller.

The two copies can drift: if `RegistryRecordFilterName` gains a member and no entry is added to `RECORD_FILTER_DIMENSIONS`, copy 1 admits the name (it is in the model catalogue) and copy 2 then refuses the request with a sentence about the value the caller sent rather than about the dimension the service does not read — even though the table's own doc claims to be the single place the dimension set lives. The sibling handler in this same crate makes the opposite choice: its enum re-check resolves through the SAME table it later ranks by (`SearchMode::named`) and its comment states outright that the check is unreachable, so there is no second source there.

Fix: let the one dimension table be the single source for the admissible-name set (drop the dead loop, or derive the name check from `RECORD_FILTER_DIMENSIONS`). Every response and every existing test stays unchanged, because the framework already answers for a name the enum does not declare.

## Evidence

Copy 1 — services/service-com-amazonaws-agentregistry-agentregistry/src/ops/list_discoverable_registry_records.rs:158-169:
```
        for filter in &filters {
            if !REGISTRY_RECORD_FILTER_NAME_VALUES.contains(&filter.name.as_str()) {
                return Err(field_validation(
                    "filters",
                    &format!(
                        "'{}' is not a supported filter name; supported names are {}.",
                        filter.name,
                        REGISTRY_RECORD_FILTER_NAME_VALUES.join(", ")
```

Copy 2 — same file, lines 193-200:
```
                let Some(dimension) = filter_dimension(&filter.name)
                    .filter(|dimension| dimension.admissible_values.contains(&value.as_str()))
                else {
                    return Err(validation(&format!(
                        "Invalid value for filter {}: {value}",
                        filter.name
                    )));
                };
```
with `filter_dimension` (same file, lines 420-424) being "the one lookup into [`RECORD_FILTER_DIMENSIONS`] that both the admissibility check and the record read go through".

The table claims to be the single source — same file, lines 388-398:
```
/// The dimensions a registry-record filter may narrow — the members of
/// `RegistryRecordFilterName` — each paired with the values that dimension admits and how
/// a record is read in it.
...
/// here, the way the parallel filterable-field set of the search read is one table
```
and "A member added to `RegistryRecordFilterName` is one entry here".

Copy 1 is dead — services/service-com-amazonaws-agentregistry-agentregistry/tests/all/enum_value_set_order.rs:295-320 (`the_set_reads_alike_at_every_position_the_filter_list_admits`) sends `filter("no-such-filter-name")` and asserts the FRAMEWORK clause, built at line 271 as:
```
            format!("Value at 'filters.{position}.member.name' failed to satisfy constraint: {set}")
```
so the handler's own "is not a supported filter name" sentence is never observed. `smithy_query(query="shape", shape="RegistryRecordFilterName")` confirms the member is an enum: `"type": "enum", "values": ["recordType", "descriptorType"]`.

The sibling that keeps ONE source — services/service-com-amazonaws-agentregistry-agentregistry/src/ops/search_discoverable_registry_records.rs:186-189:
```
            // Unreachable for a value outside the enum: the boundary validator refuses
            // one before `handle` runs. Stated anyway, so the set this handler ranks by
            // is the set the model declares and nothing silently falls back.
```

Tests covering the behaviour that must stay unchanged: tests/all/enum_value_set_order.rs (`an_enum_violation_lists_the_admissible_set_in_lexicographic_order`, `the_set_reads_alike_at_every_position_the_filter_list_admits`, `every_clause_lists_the_same_set_however_many_elements_offend`) and tests/all/registry_read_refusals.rs (`a_filter_carrying_any_number_of_values_but_one_is_refused` line 732, `a_filter_value_the_named_dimension_does_not_have_is_refused` line 781, `every_value_a_filter_dimension_admits_is_also_read_off_a_record` line 1562).

## Steps to Reproduce

1. Read services/service-com-amazonaws-agentregistry-agentregistry/src/ops/list_discoverable_registry_records.rs lines 152-203: the admissible filter-NAME set is consulted twice, first through `REGISTRY_RECORD_FILTER_NAME_VALUES` (line 159) and then through `filter_dimension` / `RECORD_FILTER_DIMENSIONS` (line 193).
2. POST /registries/abc123def456/discoverable-records-list with `{"filters":[{"name":"no-such-filter-name","values":["MCP"]}]}` — the answer is the framework's enum clause `Value at 'filters.1.member.name' failed to satisfy constraint: ...` (pinned by tests/all/enum_value_set_order.rs:295), never the handler's "'no-such-filter-name' is not a supported filter name" sentence, so the first loop is unreachable.
3. Observe the drift the two copies allow: a new member of `RegistryRecordFilterName` with no `RECORD_FILTER_DIMENSIONS` entry passes the line-159 check and is then refused at line 196 with `Invalid value for filter <name>: <value>` — a sentence about the value for a request whose NAME is the unsupported part — while the table's doc at lines 388-398 states it is the one place a dimension is declared.
