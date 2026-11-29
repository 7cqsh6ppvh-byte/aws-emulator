Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: f727fea8d4966c810034e8854bb6e9d542ae786a

# The envelope layer derives a member's JSON wire name twice — once through service_common::member_by_wire_name, once hand-rolled in unset_member_refusal

_Filed: 2026-11-29T04:42:45Z_
_Operation: BatchGetMetrics | Class: maintainability_

> _Note: this issue was identified against the code base at commit `f727fea8d4966c810034e8854bb6e9d542ae786a`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`src/service/envelope.rs` needs one rule — "a member's wire name is its `@jsonName` when the model gives one, else its Smithy member name" — to pair the parsed request body's keys with the input shape's members. It implements that rule TWICE, in two adjacent functions of the same module:

* `declared_members` (used by `unreadable_top_level_member`, `unreadable_item_member` and `asks_for_more_items_than_served`) delegates the pairing to the workspace helper `service_common::json_wire_values::member_by_wire_name`, which encodes the rule once and documents it as "the same lookup the JSON codec performs";
* `unset_member_refusal` (the function that produces this service's `NoDetail` / `InvalidResource` / `UnhandledInternalFailure` refusals) re-derives the SAME rule inline from the member schema, then indexes the body map with the result.

The two copies can drift: they are already spelled differently — the shared helper falls back `json_name().map(..).or_else(|| member.member_name()).unwrap_or_default()`, the inline copy `json_name().map(..).unwrap_or(name)` after an earlier `member_name()?`. Today both answer identically for this model (no member of `BatchGetMetricsRequest` / `BatchPutMetricsRequest` carries a `@jsonName`), so routing the inline span through the same helper changes no response and no assertion; if a `@jsonName` were ever added to a member named by `unset_member_refusal_for`, only one of the two copies would follow it, and the envelope's unset-member refusals would silently stop firing while its unreadable-member refusals kept working.

This is the only remaining duplication of a RULE (not of a literal or a message) in this crate; the previously filed BatchPutMetrics maintainability issue covered duplicated handler prose, not this.

## Evidence

Copy 1 — the pairing delegated to the shared helper, `services/service-com-amazonaws-sagemakermetrics-sagemakermetricsservice/src/service/envelope.rs:520-532`:
```
/// The values of `submitted` that `shape` declares a member for, each with that member's
/// own schema, in the order the request carries them.
fn declared_members<'a>(
    shape: &'a Schema,
    submitted: &'a serde_json::Map<String, Value>,
) -> impl Iterator<Item = (&'a Schema, &'a Value)> {
    submitted.iter().filter_map(move |(key, held)| {
        Some((
            ::service_common::json_wire_values::member_by_wire_name(shape, key)?,
            held,
        ))
    })
}
```

Copy 2 — the same rule hand-rolled 12 lines below, `src/service/envelope.rs:537-550`:
```
fn unset_member_refusal(
    input: &Schema,
    members: &serde_json::Map<String, Value>,
) -> Option<Refusal> {
    input.members().iter().find_map(|member| {
        let name = member.member_name()?;
        let refusal = unset_member_refusal_for(name)?;
        let wire = member
            .json_name()
            .map(|json_name| json_name.value())
            .unwrap_or(name);
        carries_no_value(members.get(wire)).then_some(refusal)
    })
}
```

The crate API that already states the rule once — `services/common/src/json_wire_values.rs:161-173` (the same crate, the same module, already a dependency of this file):
```
/// The member of `schema` a JSON key names: its `@jsonName` when the model gives one, else
/// its Smithy member name — the same lookup the JSON codec performs.
#[must_use]
pub fn member_by_wire_name<'a>(schema: &'a Schema, key: &str) -> Option<&'a Schema> {
    schema.members().iter().copied().find(|member| {
        let wire = member
            .json_name()
            .map(|name| name.value())
            .or_else(|| member.member_name())
            .unwrap_or_default();
        wire == key
    })
}
```

That `unset_member_refusal` is reached for a BatchGetMetrics member — `src/service/envelope.rs:162-172`:
```
fn unset_member_refusal_for(member_name: &str) -> Option<Refusal> {
    match member_name {
        // The queries a get has nothing to answer without.
        "MetricQueries" => Some(Refusal::NoDetail),
        // The trial component a put associates its metrics with.
        "TrialComponentName" => Some(Refusal::InvalidResource),
        // The data points a put has nothing to ingest without.
        "MetricData" => Some(Refusal::UnhandledInternalFailure),
        _ => None,
    }
}
```
and both are consulted from the one entry point, `src/service/envelope.rs:346-366` (`refusal`), so a drift between them splits one request-reading rule in half.

Test coverage that must stay unchanged by the collapse (both copies are exercised today, and neither asserts on a wire name):
* `src/service/envelope.rs:639-660` `a_member_carries_no_value_when_it_is_absent_empty_or_blank` (the `carries_no_value` half of copy 2);
* `tests/all/envelope_and_per_item_reporting.rs:158` `a_call_that_carries_no_value_for_a_member_is_refused_at_the_envelope` (copy 2 end-to-end, all three refusals);
* `tests/all/envelope_and_per_item_reporting.rs:303` `a_member_of_the_wrong_json_type_is_refused_as_a_deserialization_failure` and `:1114` `the_item_bound_is_decided_before_any_item_of_the_batch_is_read` (copy 1 end-to-end).

## Steps to Reproduce

1. Open services/service-com-amazonaws-sagemakermetrics-sagemakermetricsservice/src/service/envelope.rs and read declared_members at :520-532 — the member/wire-name pairing is delegated to service_common::json_wire_values::member_by_wire_name.
2. Read unset_member_refusal at :537-550, twelve lines below — the same rule ('@jsonName when the model gives one, else the Smithy member name') is re-derived inline at :544-547 and used to index the same serde_json::Map.
3. Compare both with services/common/src/json_wire_values.rs:161-173, whose doc states the rule once; note the two spellings of the fallback differ (.or_else(member_name).unwrap_or_default() vs .unwrap_or(name)).
4. Confirm the copies are observationally equal for this model: smithy_query(query='shape', shape='BatchGetMetricsRequest,BatchPutMetricsRequest') reports no @jsonName on any member, so routing :544-547 through the shared helper changes no status, no error code, no body member and no sentence.
5. Confirm the drift risk: give one member named by unset_member_refusal_for (MetricQueries, TrialComponentName, MetricData) a @jsonName in the model — copy 1 follows it and keeps refusing unreadable values, copy 2 does not and stops refusing an unset member, so one request-reading rule answers two ways.
6. Run the named tests (src/service/envelope.rs:639, tests/all/envelope_and_per_item_reporting.rs:158, :303, :1114) before and after collapsing the two copies: every assertion must be unchanged.
