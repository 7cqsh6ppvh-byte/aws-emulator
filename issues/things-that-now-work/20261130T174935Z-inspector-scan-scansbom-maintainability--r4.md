Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: 54b3a92cd774a49fbfbeafd8ca2d8d6b1e34e9f7

# The `components` member's type rule is implemented twice — `nested_components` and an inline match in `parse_sbom` — so the top level and an assembly level can drift

_Filed: 2026-11-30T17:49:35Z_
_Operation: ScanSbom | Class: maintainability_

> _Note: this issue was identified against the code base at commit `54b3a92cd774a49fbfbeafd8ca2d8d6b1e34e9f7`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The crate states ONE rule for what the CycloneDX `components` member may hold: absent or `null` means "no component list", an array is the list, and any other JSON type is refused with `Invalid value for "components"`. That rule lives in the accessor `nested_components`, whose own doc comment says it is literally "The same rule the top level applies".

The top level nevertheless carries its own copy: `parse_sbom` re-implements the same three-arm match on `object.get("components")` inline instead of calling the accessor that already states it. The two copies are behaviourally identical today, which is exactly why they can drift: a change to what the member may hold, or to the member name the refusal states, has to be made twice, and if only one copy is changed the document level and an assembly level stop agreeing about what `components` is — the disagreement `nested_components`' doc comment claims cannot exist.

Collapsing the inline match onto the accessor (`let Some(components) = nested_components(object)? else { return Ok(ParsedSbom::default()) };`) changes no response and no test: the accessor's `None` arm covers exactly the absent/`null` case `parse_sbom` answers with `ParsedSbom::default()`, its `Some(Value::Array(..))` arm yields the same slice, and its error arm constructs the identical `invalid(SbomDefect::InvalidValue("components"))`.

## Evidence

The accessor that states the rule, and its claim that the top level applies the same one — services/service-com-amazonaws-inspectorscan-inspectorscan/src/ops/scan_sbom.rs:815-830:
```
/// The nested `components` array of an assembly entry, `None` when it carries
/// none, or a refusal when the member is present and is not an array.
///
/// The same rule the top level applies: a `components` member that is not an
/// array is not a CycloneDX component list, and left to fall through it would
/// drop the whole subtree silently — neither counted against the documented
/// limit, nor matched, nor reported.
fn nested_components(
    object: &Map<String, Value>,
) -> Result<Option<&Vec<Value>>, ScanSbomError> {
    match object.get("components") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(children)) => Ok(Some(children)),
        Some(_) => Err(invalid(SbomDefect::InvalidValue("components"))),
    }
}
```
The second copy of the same rule, in the same file — src/ops/scan_sbom.rs:1189-1193:
```
    let components = match object.get("components") {
        None | Some(Value::Null) => return Ok(ParsedSbom::default()),
        Some(Value::Array(items)) => items,
        Some(_) => return Err(invalid(SbomDefect::InvalidValue("components"))),
    };
```
The crate already routes the other sites of this walk through the accessor rather than re-matching — src/ops/scan_sbom.rs:808-809 (`if let Some(children) = nested_components(object)? {`) and src/ops/scan_sbom.rs:1140-1142 (`if let Some(children) = nested_components(object)? {`).

Tests that pin BOTH copies and would be unaffected by collapsing them onto one: tests/all/scan_sbom_refusals.rs:190-215 — top level: `what: "components that are not an array"` / `"components": {}` -> `invalid_value("components")` and `"components": "none"` -> `invalid_value("components")`; nested: `what: "a nested components member that is not an array"` / `"components": { "name": "lodash" }` -> `invalid_value("components")`. Also tests/all/scan_sbom.rs:1051-1052 (top level) and tests/all/scan_sbom.rs:1099-1105 (nested), tests/all/scan_sbom_refusal_body.rs:71-77 (the whole 400 body for a mistyped top-level `components`), and tests/all/scan_sbom.rs:711-713 ("an empty components array" / "no components member at all" are both scanned, the `ParsedSbom::default()` arm).

## Steps to Reproduce

1. Open services/service-com-amazonaws-inspectorscan-inspectorscan/src/ops/scan_sbom.rs and read `nested_components` at lines 815-830, whose doc states "The same rule the top level applies"
2. Read `parse_sbom` at lines 1189-1193: the same three-arm match on `object.get("components")`, with the same `invalid(SbomDefect::InvalidValue("components"))` refusal, written out a second time instead of calling the accessor
3. Compare with lines 808-809 and 1140-1142, where every other site of the same walk reaches the rule through `nested_components(object)?`
4. Edit either copy alone (for example change the refused member name, or accept another JSON type) and observe that the document level and an assembly level then disagree about what `components` may hold, while no test or comment records the divergence
5. Replace the inline match with `let Some(components) = nested_components(object)? else { return Ok(ParsedSbom::default()) };` and run `tests/all/` — the refusal bodies pinned at tests/all/scan_sbom_refusals.rs:190-215 and tests/all/scan_sbom_refusal_body.rs:71-77 and the scanned-document cases at tests/all/scan_sbom.rs:711-713 are unchanged
