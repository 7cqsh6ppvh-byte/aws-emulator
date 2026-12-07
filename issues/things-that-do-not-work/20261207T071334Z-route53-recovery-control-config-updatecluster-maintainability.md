Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: e56a1a699b4ce562f7a6524b7be9669669f7b12d

# The NetworkType enum re-check and its refusal sentence are written out twice, in CreateCluster and UpdateCluster

_Filed: 2026-12-07T07:13:34Z_
_Operation: UpdateCluster | Class: maintainability_

> _Note: this issue was identified against the code base at commit `e56a1a699b4ce562f7a6524b7be9669669f7b12d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`CreateCluster` and `UpdateCluster` each contain their own copy of the same rule: test the incoming `NetworkType` against `NETWORK_TYPE_VALUES` and, on a miss, build the same `ValidationException` sentence (`"NetworkType must be one of {joined}, got \"{value}\""`). The two copies can drift — the set, the join separator, the quoting and the wording are all restated independently — while every other shared refusal of this crate is worded once in `crate::state` (`not_found_message`, `malformed_arn_message`, `already_exists_message`, `cannot_delete_message`, …).

Nothing about the responses needs to change: the branch is not reachable from the wire, because the front door's body-schema validator refuses an out-of-set `NetworkType` with `BadRequestException` (400) before the handler runs, which is what the existing enum suite pins. Folding the two copies into one helper beside the other shared sentences leaves every response and every existing test unchanged.

## Evidence

Copy one — `src/ops/create_cluster.rs:196-204`:
```
        if !NETWORK_TYPE_VALUES.contains(&network_type.as_str()) {
            return Err(CreateClusterErrorModeled::ValidationException(ValidationException {
                message: format!(
                    "NetworkType must be one of {}, got \"{network_type}\"",
                    NETWORK_TYPE_VALUES.join(", ")
                ),
            })
            .into());
        }
```
Copy two — `src/ops/update_cluster.rs:192-201`:
```
        if !NETWORK_TYPE_VALUES.contains(&input.network_type.as_str()) {
            return Err(UpdateClusterErrorModeled::ValidationException(ValidationException {
                message: format!(
                    "NetworkType must be one of {}, got \"{}\"",
                    NETWORK_TYPE_VALUES.join(", "),
                    input.network_type
                ),
            })
            .into());
        }
```
(`grep NETWORK_TYPE_VALUES src` finds exactly these two call sites plus the definition at `src/ops/types/shared_types.rs:749`.)

The existing tests that must stay green, and that show the sentence itself is never on the wire — `tests/all/body_enum_refusals.rs:6-10`:
```
//! The rule under test: such a value never reaches the operation — the request-body
//! validator in front of this service refuses it with `BadRequestException` (400), whose
//! message lists, in brackets, the clause that validator states for the enumerated class
```
with rows for `NetworkType` on `POST /cluster` at `tests/all/body_enum_refusals.rs:99-120`, and `tests/all/update_cluster.rs` covering the `PUT /cluster` path. `grep "NetworkType must be one of"` over the whole crate matches only the two handler lines above — no test asserts it.

## Steps to Reproduce

1. `grep -n NETWORK_TYPE_VALUES services/service-com-amazonaws-route53recoverycontrolconfig-route53recoverycontrolconfig/src` -> two handler call sites implementing the same check and sentence.
2. Read `src/ops/create_cluster.rs:196-204` and `src/ops/update_cluster.rs:192-201` side by side: identical rule, independently restated message.
3. `grep -rn "NetworkType must be one of" services/service-com-amazonaws-route53recoverycontrolconfig-route53recoverycontrolconfig/tests` -> no matches, so neither copy's wording is pinned by a test.
4. Run `cargo test -p service-com-amazonaws-route53recoverycontrolconfig-route53recoverycontrolconfig` before and after collapsing both into one helper in `crate::state`: `body_enum_refusals`, `update_cluster` and the rest stay green.
