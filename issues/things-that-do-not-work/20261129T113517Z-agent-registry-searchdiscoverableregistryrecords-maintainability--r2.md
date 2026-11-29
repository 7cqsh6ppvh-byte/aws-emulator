Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: b085cd2373fa1af30d279937f42274107f3c8d6d

# The set of filterable record fields is spelled twice in the search handler, so the admissibility check and the value lookup can drift

_Filed: 2026-11-29T11:35:17Z_
_Operation: SearchDiscoverableRegistryRecords | Class: maintainability_

> _Note: this issue was identified against the code base at commit `b085cd2373fa1af30d279937f42274107f3c8d6d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

Which record fields a metadata filter may name is implemented twice in one file: once as the const list `FILTERABLE_RECORD_FIELDS`, which `validate_field_name` accepts from and names in its refusal, and once as the match arms of `field_value`, which reads the stored value for an accepted field and closes with an `_ => None` arm commented "Unreachable". The two copies are only informally paired: add (or rename) a field in the const without touching `field_value` and the filter is accepted but resolves to "this record carries no such field", so `$eq`/`$in` silently never hold and `$ne` silently always holds for it — a wrong result set rather than a compile error or a refusal. The same crate already shows the discipline that prevents this for the parallel descriptor-key list: `crate::state::descriptor_types` destructures the model structure exhaustively and pairs it positionally with the one key list so a drift fails to compile. Folding the two copies into one ordered table of (field name, accessor) keeps `FILTERABLE_RECORD_FIELDS`' order — and therefore every refusal sentence and every served response — exactly as it is, and removes the unreachable arm.

## Evidence

Copy 1 — services/service-com-amazonaws-agentregistry-agentregistry/src/ops/search_discoverable_registry_records.rs:439-451:
    /// The record fields a metadata filter may name: the scalar members of
    /// `RegistryRecordSummary`, the shape this operation returns.
    const FILTERABLE_RECORD_FIELDS: &[&str] = &[
        "registryArn", "recordArn", "recordId", "name", "displayName",
        "description", "recordType", "recordVersion", "status",
    ];
used at :649 — `if custom_metadata_key || FILTERABLE_RECORD_FIELDS.contains(&field) { return Ok(()); }`

Copy 2 — same file :667-679:
    let text = match field {
        "registryArn" => Some(record.registry_arn.as_str()),
        "recordArn" => Some(record.record_arn.as_str()),
        "recordId" => Some(record.record_id.as_str()),
        "name" => Some(record.name.as_str()),
        "displayName" => record.display_name.as_deref(),
        "description" => record.description.as_deref(),
        "recordType" => Some(record.record_type.as_str()),
        "recordVersion" => Some(record.record_version.as_str()),
        "status" => Some(record.status.as_str()),
        // Unreachable: the field name is validated before this is reached.
        _ => None,
    };

The crate's own single-source discipline for the parallel list, src/state.rs:72-74:
    /// `Descriptors` is destructured exhaustively and the presence flags are paired
    /// positionally with [`DESCRIPTOR_TYPE_KEYS`], so a member added to the model fails
    /// to compile here until its entry key is named in that one list.

Test coverage that must stay unchanged: tests/all/discovery_read_path.rs:1813-1821 filters each seeded record by `{ field: { "$eq": value } }` over the filterable fields, and the refusal row "filters names a field that is not filterable" at discovery_read_path.rs:1362-1366 pins the 400 whose message enumerates `FILTERABLE_RECORD_FIELDS` in its declared order.

## Steps to Reproduce

1. Read services/service-com-amazonaws-agentregistry-agentregistry/src/ops/search_discoverable_registry_records.rs:439-451 and :667-679: the same nine field names are listed twice, once as the admissibility set and once as the value lookup.
2. Add a tenth name to `FILTERABLE_RECORD_FIELDS` only (as adding a published scalar member would): the crate still compiles, `validate_field_name` accepts a filter naming it, and `field_value` falls into the `_ => None` arm commented "Unreachable".
3. POST /discoverable-records-search with filters `{ "<the new field>": { "$ne": "anything" } }`: every record matches, and with `$eq` none does — a silently wrong result set instead of a refusal.
4. Contrast with src/state.rs:69-100, where the equivalent key list is paired with an exhaustive destructuring so the same kind of drift fails to compile.
