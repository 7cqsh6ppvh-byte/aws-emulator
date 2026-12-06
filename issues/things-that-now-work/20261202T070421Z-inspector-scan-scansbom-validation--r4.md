Issue-Severity: MEDIUM
Issue-Gap-Class: validation
Issue-Commit: 576b7533b0d18a75f0743451295611907703a047

# A 1.4-style `metadata.tools[]` entry with no `name` is carried into the report as a CycloneDX component the crate itself says must have one, while the identical omission on a `components[]` entry is refused

_Filed: 2026-12-02T07:04:21Z_
_Operation: ScanSbom | Class: validation_

> _Note: this issue was identified against the code base at commit `576b7533b0d18a75f0743451295611907703a047`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The crate states, in its own words, that CycloneDX 1.5 makes BOTH `type` and `name` required on a component, and `resolve_component_tree` enforces exactly that for every `components[]` entry: an entry whose `type` is absent (or outside the classification enumeration) and an entry whose `name` is absent or empty are both refused with `ValidationException` (`Invalid value for "type"` / `Invalid value for "name"`).

`tool_component` builds a CycloneDX COMPONENT too — the deprecated 1.4 `metadata.tools[]` array is carried over into the 1.5 `metadata.tools.components[]` of the report — and its own doc says so explicitly, naming `resolve_component_tree` as the rule it follows and stating that `type` is stamped because "the component form requires one of the specification's classification enumeration". So it honours the component form's requirement for `type` (stamping `application` where the entry states none, line 1822-1824) but NOT the requirement for `name`: it only type-checks `name` (string-or-null) and copies members verbatim. An entry such as `{"vendor": "Example", "version": "2.1.0"}` therefore produces, in a 200 response whose `specVersion` the same handler re-stamps to `1.5`, a `metadata.tools.components[0]` of `{"publisher": "Example", "version": "2.1.0", "type": "application"}` — a component object with no `name` at all.

One path of this handler thus refuses a nameless component while the path 700 lines later writes one into the report, and the check runs for every `outputFormat` (`validate_report_members` is called from `parse_sbom` before anything is rendered), so the asymmetry is a property of the document reading, not of the chosen form. This is the same escape the already-fixed tool-entry TYPE gap had, at the member's REQUIREDNESS rather than its JSON type.

## Evidence

Side 1 — the rule the crate states and enforces for a component, services/service-com-amazonaws-inspectorscan-inspectorscan/src/ops/scan_sbom.rs:1099-1112:
```
        // CycloneDX 1.5 makes `type` and `name` REQUIRED on a component, and
        // constrains `type` to its `classification` enumeration, so a document
        // carrying neither is not a CycloneDX 1.5 BOM and is refused here rather
        // than scanned. `version` is NOT required (it stopped being so after
        // 1.3), so an entry without one is resolved and simply matches no
        // advisory — see below.
        match submitted_string(object, "type")? {
            Some(declared) if CYCLONEDX_COMPONENT_TYPES.contains(&declared) => {}
            // Absent, or not one of the specification's component types.
            _ => return Err(invalid(SbomDefect::InvalidValue("type"))),
        }
        if name.is_empty() {
            return Err(invalid(SbomDefect::InvalidValue("name")));
        }
```

Side 2 — the path that builds a component without applying that rule, src/ops/scan_sbom.rs:1772-1791 (its own doc, naming the sibling rule) …
```
/// The entry's own members are read through the same accessors every other
/// member of the report is ([`submitted_string`], [`submitted_array`]): what
/// this builds is a COMPONENT of a report the response presents as a CycloneDX
/// 1.5 BOM, so a member of a type the specification does not allow cannot be
/// copied into it — the identically named `name` and `version` of a
/// `components[]` entry are refused by that same rule
/// ([`resolve_component_tree`]), and a report carrying them here would state
/// the caller sent a tool component no consumer of that document can read.
...
/// `type` is the
/// one member the scan STATES where the entry does not: the tool object
/// declares none, and the component form requires one of the specification's
/// classification enumeration, under which a tool is a
/// [`TOOL_COMPONENT_TYPE`]
```
… and the code, src/ops/scan_sbom.rs:1792-1824 — `name` is only TYPE-checked, never required, while `type` is stamped when absent:
```
fn tool_component(entry: &Value) -> Result<Value, ScanSbomError> {
    let object = entry
        .as_object()
        .ok_or_else(|| invalid(SbomDefect::InvalidValue("tools")))?;
    // Each accessor is called for its type check; the values themselves are
    // carried over below.
    for member in TOOL_STRING_MEMBERS {
        let _string = submitted_string(object, member)?;
    }
...
    if declared_type.is_none() {
        component.insert("type".to_string(), json!(TOOL_COMPONENT_TYPE));
    }
```
(`TOOL_STRING_MEMBERS` is `&["vendor", "name", "version", "publisher"]`, src/ops/scan_sbom.rs:1748, and `submitted_string` returns `Ok(None)` for an absent or null member, src/ops/scan_sbom.rs:957-958.)

Where the result lands in the answered report, src/ops/scan_sbom.rs:1973-1986:
```
        SubmittedTools::Entries(entries) => {
            let mut object = Map::new();
            object.insert(
                "components".to_string(),
                Value::Array(
                    entries
                        .iter()
                        .map(tool_component)
                        .collect::<Result<Vec<Value>, ScanSbomError>>()?,
                ),
            );
```
and the response re-stamps the document as CycloneDX 1.5 beside it, src/ops/scan_sbom.rs:1918-1921:
```
    report.insert(
        "specVersion".to_string(),
        Value::String(CYCLONEDX_SPEC_VERSION.to_string()),
    );
```

Test coverage: tests/all/scan_sbom_tool_entry_members.rs pins the tool entry's member TYPES (`mistyped_cases`, lines 56-166) and the carry-over (`carried_over_cases`, lines 269-361), but EVERY accepted row carries a `name` (e.g. line 273 `json!({ "vendor": "Example", "name": "legacy-generator" })`, line 326 `json!({ "name": "legacy-generator", "version": Value::Null })`) — a nameless entry is in no row, so nothing pins today's behaviour. The sibling rule is pinned at tests/all/scan_sbom_refusals.rs for a `components[]` entry's absent/empty `name`.

## Steps to Reproduce

1. POST /scan/sbom with {"outputFormat":"CYCLONE_DX_1_5","sbom":{"bomFormat":"CycloneDX","specVersion":"1.5","version":1,"metadata":{"tools":[{"vendor":"Example","version":"2.1.0"}]},"components":[{"type":"library","name":"left-pad","version":"1.0.0","purl":"pkg:npm/left-pad@1.0.0"}]}}
2. Observe HTTP 200 and read `sbom.metadata.tools.components[0]`: `{"publisher":"Example","version":"2.1.0","type":"application"}` — a component object with no `name`, inside a document the same response stamps `"specVersion":"1.5"` on (src/ops/scan_sbom.rs:1918-1921)
3. Send the same document but omit the `name` of the `components[]` entry instead (`{"type":"library","version":"1.0.0","purl":"pkg:npm/left-pad@1.0.0"}`): HTTP 400 `Input SBOM failed validation: Invalid value for "name"` (src/ops/scan_sbom.rs:1110-1112) — the identical omission of the identical member is refused on one component path and accepted on the other
4. Repeat step 1 with "outputFormat":"INSPECTOR" and with no `outputFormat`: still HTTP 200, so the member escapes `validate_report_members` (src/ops/scan_sbom.rs:1030-1034) in every form, contrary to its stated scope
