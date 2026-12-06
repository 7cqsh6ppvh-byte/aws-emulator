Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: 78d4d2749fb914d46a17082990a087c599026579

# DeleteRecord hand-rolls the "value outside the modelled enum" lookup for DeletionMode, though crate::state::undeclared_value names DeletionMode as one of the members it is the guard for

_Filed: 2026-12-06T09:07:20Z_
_Operation: DeleteRecord | Class: maintainability_

> _Note: this issue was identified against the code base at commit `78d4d2749fb914d46a17082990a087c599026579`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`crate::state::undeclared_value` is this crate's single statement of "find the first value an enum-typed wire member carries that the model's value list does not declare", and its own doc enumerates the three members it exists for, DeletionMode included. Two of the three are read through it or through a wrapper beside it (`undeclared_target_store` over `undeclared_value`, `expiration_time_enabled`); the DeletionMode guard is instead written out inline in the DeleteRecord handler, so the crate now states the same lookup-and-refusal shape in two places and the handler copy can drift from the helper the doc says covers it (the sibling drift for TargetStores in this very handler was already filed and fixed).

The fix is to state the DeletionMode guard once beside the other two in `crate::state` (over `undeclared_value`) and call it from DeleteRecord. The refusal text and the status are unchanged, so every response and every existing test stays as it is.

## Evidence

The helper that names DeletionMode as one of its members — services/.../src/state.rs:899-910:
```
/// The first value of an enum-typed member the model's value list does not declare.
///
/// The wire members of this service that carry an enum (`TargetStores`,
/// `DeletionMode`, `ExpirationTimeResponse`) arrive as plain strings, and a value
/// outside the enum changes what the operation would do — so it is refused with the
/// modelled `ValidationError` rather than read as "not the value I compare against".
pub fn undeclared_value<'a>(values: &'a [String], declared: &[&str]) -> Option<&'a str> {
    values
        .iter()
        .map(String::as_str)
        .find(|value| !declared.contains(value))
}
```
and the same rule written out again in the handler — services/.../src/ops/delete_record.rs:224-231:
```
        if let Some(mode) = input.deletion_mode.as_deref() {
            if !DELETION_MODE_VALUES.contains(&mode) {
                return Err(validation(format!(
                    "DeletionMode: '{mode}' is not a DeletionMode; expected one of {}",
                    DELETION_MODE_VALUES.join(", ")
                )));
            }
        }
```
while the handler's own comment two lines above says both of its enum guards are the crate's shared ones — services/.../src/ops/delete_record.rs:217-220:
```
        // these are the handler's own guards, against the model's own value lists. The
        // `TargetStores` one is the crate's single statement of that rule
        // ([`crate::state::undeclared_target_store`]), which every write of this data
        // plane guards itself with, so no two of them word the refusal differently.
```
The two sibling guards that ARE stated once: services/.../src/state.rs:921-927 (`undeclared_target_store`, built on `undeclared_value`) and services/.../src/state.rs:1018-1030 (`expiration_time_enabled`).

Tests that pin the behaviour this must not change: tests/all/online_store_record_lifecycle.rs:1596-1617 sends `&DeletionMode=Hard` and asserts only status 400 plus a client refusal code ("case \"DeleteRecord DeletionMode typo\""), so a move of the guard leaves it green.

## Steps to Reproduce

1. Read services/service-com-amazonaws-sagemakerfeaturestoreruntime-amazonsagemakerfeaturestoreruntime/src/state.rs:899-910 — `undeclared_value`'s doc lists `TargetStores`, `DeletionMode` and `ExpirationTimeResponse` as the enum-typed wire members of this service it is the guard for.
2. Grep the crate for `undeclared_value` — only `undeclared_target_store` (state.rs:921) calls it; nothing reads `DeletionMode` through it.
3. Read services/.../src/ops/delete_record.rs:224-231 — the DeletionMode check and its "'<value>' is not a <Enum>; expected one of <list>" message are written out inline in the handler instead.
4. Note that the same handler's TargetStores guard was already consolidated into `crate::state::undeclared_target_store` (see the comment at delete_record.rs:217-220), leaving DeletionMode as the one copy still outside the crate's single statement.
