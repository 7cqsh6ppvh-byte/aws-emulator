Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: 796dadce57132ccde825a794008b97c58e987829

# The component `type` classification rule is implemented twice (resolve_component_tree and tool_component), so the two component paths can drift

_Filed: 2026-12-02T16:27:04Z_
_Operation: ScanSbom | Class: maintainability_

> _Note: this issue was identified against the code base at commit `796dadce57132ccde825a794008b97c58e987829`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

A submitted object's `type` member is validated against the CycloneDX classification enumeration at TWO sites of this crate, each with its own hand-written match over `CYCLONEDX_COMPONENT_TYPES` and its own `invalid(SbomDefect::InvalidValue("type"))`:

1. `resolve_component_tree` for a `components[]` entry (src/ops/scan_sbom.rs:1105-1109);
2. `tool_component` for a deprecated 1.4 `metadata.tools[]` entry, which is carried over into the report's `metadata.tools.components[]` (src/ops/scan_sbom.rs:1804-1807).

The crate's own documentation says these must be ONE rule — `tool_component`'s doc states that an entry carrying a `type` "is read by the rule a `components[]` entry's `type` is read by" — yet nothing in the code makes that true: the membership test, the refusal class and the member name are each written out twice, so a change at one site (a classification added to the enumeration's handling, a different refusal clause, reading the member through a different accessor) silently leaves the other site deciding the same member differently. This is the same shape as the already-fixed duplications in this crate (`submitted_components` re-implementing `submitted_array`, `cvss_method`/`cvss_version` re-reading the notation table, `cyclonedx_severity`/`SeverityBucket::of`).

The two sites differ only in whether an ABSENT `type` is accepted (a `components[]` entry must state one; a tool entry may omit it and gets `TOOL_COMPONENT_TYPE` stamped), which one shared accessor — returning the validated `Option<&str>` and refusing a PRESENT value outside the enumeration — expresses once, with `resolve_component_tree` requiring `Some` on top. Responses and the existing tests stay byte-identical.

## Evidence

Copy 1 — the `components[]` entry, services/service-com-amazonaws-inspectorscan-inspectorscan/src/ops/scan_sbom.rs:1105-1109:
```
        match submitted_string(object, "type")? {
            Some(declared) if CYCLONEDX_COMPONENT_TYPES.contains(&declared) => {}
            // Absent, or not one of the specification's component types.
            _ => return Err(invalid(SbomDefect::InvalidValue("type"))),
        }
```

Copy 2 — the 1.4 tool entry, src/ops/scan_sbom.rs:1804-1807:
```
    let declared_type = submitted_string(object, "type")?;
    if declared_type.is_some_and(|declared| !CYCLONEDX_COMPONENT_TYPES.contains(&declared)) {
        return Err(invalid(SbomDefect::InvalidValue("type")));
    }
```

The claim the duplication is supposed to satisfy, src/ops/scan_sbom.rs:1785-1791 (`tool_component`'s own doc):
```
/// `type` is the
/// one member the scan STATES where the entry does not: the tool object
/// declares none, and the component form requires one of the specification's
/// classification enumeration, under which a tool is a
/// [`TOOL_COMPONENT_TYPE`] — and an entry that does carry one is read by the
/// rule a `components[]` entry's `type` is read by, so it is carried over and
/// one outside that enumeration is refused rather than replaced.
```

The one table both copies read, src/ops/scan_sbom.rs:196 `const CYCLONEDX_COMPONENT_TYPES: &[&str] = &[` (values at 197-208).

Test coverage that pins both copies today, so a single-rule refactor is verifiable without changing any assertion:
- tests/all/scan_sbom_tool_entry_members.rs:133-145 — the tool-entry rows `"a tool entry's type sent as a number"` and `"a tool entry's type naming no classification the specification states"`, both expecting `invalid_value("type")`;
- tests/all/scan_sbom_tool_entry_members.rs:213-258 — `one_member_mistyped_at_either_site_is_refused_with_the_same_sentence`, whose rows include `("type", json!(7))` and `("type", json!("generator"))` and which asserts the tool entry is refused with the SAME status and sentence as a `components[]` entry;
- tests/all/scan_sbom_tool_entry_members.rs:333-344 — `"an entry naming a classification of its own"` and `"an entry whose type states no value"`, pinning that a stated classification is carried over and an absent one is stamped `application`;
- tests/all/scan_sbom_enum_value_set.rs and tests/all/scan_sbom_refusals.rs cover the `components[]` side of the same member.

## Steps to Reproduce

1. Read services/service-com-amazonaws-inspectorscan-inspectorscan/src/ops/scan_sbom.rs:1105-1109 — the classification-membership test for a `components[]` entry's `type`, refusing with `SbomDefect::InvalidValue("type")`.
2. Read src/ops/scan_sbom.rs:1804-1807 — the same membership test over the same `CYCLONEDX_COMPONENT_TYPES`, with the same refusal, written again for a `metadata.tools[]` entry.
3. Read src/ops/scan_sbom.rs:1785-1791: `tool_component`'s doc asserts the tool entry's `type` "is read by the rule a `components[]` entry's `type` is read by", a claim no shared accessor backs — the rule exists twice.
4. Confirm the drift surface: editing either copy (e.g. refusing with a different clause, or accepting a new classification spelling) leaves the other site deciding the identical member by the old rule, with only tests/all/scan_sbom_tool_entry_members.rs:213-258 comparing the two sentences.
