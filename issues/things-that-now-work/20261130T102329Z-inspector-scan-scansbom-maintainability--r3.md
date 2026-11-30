Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: c5ef5a7fea737cc6aa8c5b46911bbd47cdf3391b

# The audit record reads the submitted `serialNumber` inline instead of through the crate's `submitted_serial_number` accessor, so the member has two readings

_Filed: 2026-11-30T10:23:29Z_
_Operation: ScanSbom | Class: maintainability_

> _Note: this issue was identified against the code base at commit `c5ef5a7fea737cc6aa8c5b46911bbd47cdf3391b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The crate states a single rule for reading a submitted document member: every member is read through the `submitted_*` accessor that states the JSON type CycloneDX allows there, "so ONE rule decides both what is refused and what a report carries". `serialNumber` has such an accessor (`submitted_serial_number`), and both the validation pass and the CycloneDX report builder go through it.

The handler's audit-record path does not: it reads the same member inline with `submitted.get("serialNumber").and_then(Value::as_str)`, a second reading of the same member with its own (silently lenient) treatment of a value of the wrong type. The two copies can drift — the report already reads an empty serial as "names none" while this copy stores `Some("")` — and a future change to how the member is read has to be made twice.

No behaviour changes if the inline read is replaced by the accessor: a `serialNumber` of any non-string type is already refused by `validate_report_members` before this line runs, and a `null` is read as absent by both copies. No response member and no existing test reads `ScanRecord.sbom_serial_number`.

## Evidence

The rule — services/service-com-amazonaws-inspectorscan-inspectorscan/src/ops/scan_sbom.rs:980-988:
```
/// Refuse a submitted document that carries one of the members the report is
/// built from with a JSON type CycloneDX does not allow there.
///
/// Every member is read through the accessor [`cyclonedx_report`] reads it
/// with, so ONE rule decides both what is refused and what a report carries,
```
The accessor that exists for this member — src/ops/scan_sbom.rs:941-949:
```
/// The submitted `serialNumber`, `None` when the document carries none, or a
/// refusal when the member is present and is not a string.
///
/// CycloneDX declares `serialNumber` a string identifying the BOM instance, and
/// the report stamps its own only on a document that names none, so a value of
/// another type left to fall through would be replaced by the scan's URN.
fn submitted_serial_number(document: &Map<String, Value>) -> Result<Option<&str>, ScanSbomError> {
    submitted_string(document, "serialNumber")
}
```
The path that uses it — src/ops/scan_sbom.rs:1830-1831:
```
    let submitted_serial =
        submitted_serial_number(&report)?.is_some_and(|serial| !serial.is_empty());
```
The second, inline reading of the same member, four lines after `parse_sbom` has already validated it — src/ops/scan_sbom.rs:2228-2231:
```
        let serial_number = submitted
            .get("serialNumber")
            .and_then(Value::as_str)
            .map(str::to_string);
```
Tests that keep the accessor's reading pinned and would be unaffected by collapsing the two copies: tests/all/scan_sbom_refusals.rs:622-636 (`serialNumber` sent as a number/object/array -> HTTP 400 `Invalid value for "serialNumber"`), tests/all/scan_sbom.rs:563-591 (a submitted serial preserved, an empty one replaced by the stamped `urn:uuid:`) and tests/all/scan_sbom_document_version.rs:183-202 (a `null` serial read as absent). No test in tests/all/ reads `sbom_serial_number` off the recorded scan (grep for `sbom_serial_number` in tests/ returns nothing).

## Steps to Reproduce

1. Open services/service-com-amazonaws-inspectorscan-inspectorscan/src/ops/scan_sbom.rs and read the accessor rule at lines 980-988 and the accessor at 941-949
2. Compare the report path at line 1830 (`submitted_serial_number(&report)?`) with the audit path at lines 2228-2231 (`submitted.get("serialNumber").and_then(Value::as_str)`) — the same member, read two ways
3. POST /scan/sbom with a document whose `serialNumber` is "" (empty string): the report stamps the derived `urn:uuid:` serial (tests/all/scan_sbom.rs:579-591) while the recorded `ScanRecord.sbom_serial_number` keeps `Some("")` — the two readings of one member already disagree
4. Replace the inline read with `submitted_serial_number(...)` and run the suite: every response and every test is unchanged, since a non-string `serialNumber` is refused by `validate_report_members` (src/ops/scan_sbom.rs:992) before the audit path runs
