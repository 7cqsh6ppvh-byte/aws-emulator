Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: ccba1ec69d94394226c49cab71af5abd1595cabf

# `submitted_components` re-implements `submitted_array`, so the crate holds the array-member type rule twice

_Filed: 2026-12-02T04:53:04Z_
_Operation: ScanSbom | Class: maintainability_

> _Note: this issue was identified against the code base at commit `ccba1ec69d94394226c49cab71af5abd1595cabf`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The crate states ONE rule for a submitted member CycloneDX types as an array: absent or `null` reads as no value, an array is the value, anything else is refused `Invalid value for "<member>"`. That rule lives in `submitted_array`, and `submitted_properties` and `submitted_services` are thin wrappers over it. `submitted_components` — the accessor the document level and every assembly level of the walk read `components` through — spells the identical four-arm match out again instead of calling `submitted_array(object, "components")`.

The two copies are behaviourally identical today, which is exactly why they can drift: a change to the one array rule (made in `submitted_array`, where the crate says the rule lives) would reach `properties`, `services`, `hashes` and `externalReferences` and silently miss `components`, the member whose subtree decides what is counted against the component limit, matched and reported. The crate has already paid for this once: the fixed issue `20261130T174935Z-inspector-scan-scansbom-maintainability--r4` was "The `components` member's type rule is implemented twice", and `submitted_components` is what that fix introduced — it just was not routed through the generic accessor that already existed beside it.

The fix is to delegate; every response and every existing test stays byte-identical because the match arms are the same.

## Evidence

The generic rule — services/service-com-amazonaws-inspectorscan-inspectorscan/src/ops/scan_sbom.rs:866-875:
```
fn submitted_array<'o>(
    object: &'o Map<String, Value>,
    member: &'static str,
) -> Result<Option<&'o Vec<Value>>, ScanSbomError> {
    match object.get(member) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(values)) => Ok(Some(values)),
        Some(_) => Err(invalid(SbomDefect::InvalidValue(member))),
    }
}
```

The second copy of the same rule — src/ops/scan_sbom.rs:827-835:
```
fn submitted_components(
    object: &Map<String, Value>,
) -> Result<Option<&Vec<Value>>, ScanSbomError> {
    match object.get("components") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(children)) => Ok(Some(children)),
        Some(_) => Err(invalid(SbomDefect::InvalidValue("components"))),
    }
}
```

The siblings that DO delegate, showing the intended shape — src/ops/scan_sbom.rs:848-852 and src/ops/scan_sbom.rs:931-933:
```
fn submitted_properties(
    object: &Map<String, Value>,
) -> Result<Option<&Vec<Value>>, ScanSbomError> {
    submitted_array(object, "properties")
}
...
fn submitted_services(tools: &Map<String, Value>) -> Result<Option<&Vec<Value>>, ScanSbomError> {
    submitted_array(tools, "services")
}
```

The `submitted_components` doc claims the rule is "stated here alone" while `submitted_array` states it for every other array member — src/ops/scan_sbom.rs:819-826:
```
/// ONE rule for every level of the walk, stated here alone: a `components`
/// member that is not an array is not a CycloneDX component list, and left to
/// fall through it would drop the whole subtree silently — neither counted
/// against the documented limit, nor matched, nor reported.
```

Test coverage that must stay unchanged: tests/all/scan_sbom_components_member.rs ("ONE rule for the CycloneDX `components` member, asserted at BOTH levels of a submitted document" — every value class at the document level and at an assembly level), tests/all/scan_sbom_refusals.rs:56 (`specVersion`, `components`, `type`, `name`, `purl`, `bom-ref`) and tests/all/scan_sbom_refusal_reason.rs.

## Steps to Reproduce

1. Open services/service-com-amazonaws-inspectorscan-inspectorscan/src/ops/scan_sbom.rs:827-835 and src/ops/scan_sbom.rs:866-875 and compare the two matches: same four arms, same error member, one parameterised and one hard-coded to "components"
2. Note src/ops/scan_sbom.rs:848-852 and :931-933: the other two array members of the submitted document are read by calling `submitted_array`, so `components` is the only one with its own copy
3. Change the array rule in `submitted_array` only (e.g. make a present-but-empty array read as `None`) and run `cargo test -p service-com-amazonaws-inspectorscan-inspectorscan`: `properties`/`services`/`hashes`/`externalReferences` follow the change while `components` keeps the old behaviour, which is the drift the duplicate allows
4. Replace the body of `submitted_components` with `submitted_array(object, "components")` and re-run the suite: tests/all/scan_sbom_components_member.rs and the refusal suites pass unchanged, proving the copies are redundant
