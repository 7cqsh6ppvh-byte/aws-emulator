Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: 45443fc86238feb7c1b3a26651f5d3ea34f611b0

# The "accept a change" transition (progressive status plus the pending ACTIVE change) is written out in five handlers

_Filed: 2026-12-06T06:53:29Z_
_Operation: AssociateLicense | Class: maintainability_

> _Note: this issue was identified against the code base at commit `45443fc86238feb7c1b3a26651f5d3ea34f611b0`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

One rule — accepting an asynchronous change means storing a progressive `WorkspaceStatus` and pending the clock-owed return to `ACTIVE` one `LIFECYCLE_TRANSITION` later — is spelled out five times in this crate's handlers, and in two of them it is wrapped in the byte-identical `if !workspace.lifecycle_in_flight()` guard with near-identical comments. The copies can drift: a change to the owed status, to the span, or to the guard has to be made in five places, and the crate has already had a defect from exactly this shape (the fixed issue "A licence change overwrites an in-flight CREATING/UPDATING lifecycle" had to add the same guard to two separate handlers). `crate::state::Workspace` already owns the other half of this rule (`settle`, `lifecycle_in_flight`, `PendingTransition`, `LIFECYCLE_TRANSITION`), so one method there — e.g. `Workspace::accept_change(status, now)` returning whether it started the transition — would hold the rule once. Every response and every existing test stays exactly as it is: the statuses and the span are unchanged.

## Evidence

Copy 1 — services/service-com-amazonaws-grafana-awsgrafanacontrolplane/src/ops/associate_license.rs:265-273:
```
            if !workspace.lifecycle_in_flight() {
                workspace.status = crate::state::WORKSPACE_UPGRADING.to_string();
                workspace.pending = Some(crate::state::PendingTransition {
                    due: now + crate::state::LIFECYCLE_TRANSITION,
                    owed: crate::state::OwedChange::Status(
                        crate::state::WORKSPACE_ACTIVE.to_string(),
                    ),
                });
            }
```
Copy 2 — src/ops/disassociate_license.rs:203-211, the same branch with the other status:
```
            if !workspace.lifecycle_in_flight() {
                workspace.status = crate::state::WORKSPACE_UPDATING.to_string();
                workspace.pending = Some(crate::state::PendingTransition {
                    due: now + crate::state::LIFECYCLE_TRANSITION,
                    owed: crate::state::OwedChange::Status(
                        crate::state::WORKSPACE_ACTIVE.to_string(),
                    ),
                });
            }
```
The unguarded half of the same rule, three more times — src/ops/update_workspace.rs:460-464:
```
        workspace.status = crate::state::WORKSPACE_UPDATING.to_string();
        workspace.pending = Some(crate::state::PendingTransition {
            due: now + crate::state::LIFECYCLE_TRANSITION,
            owed: crate::state::OwedChange::Status(crate::state::WORKSPACE_ACTIVE.to_string()),
        });
```
src/ops/update_workspace_configuration.rs:251-260:
```
        workspace.status = if version_moved {
            crate::state::WORKSPACE_VERSION_UPDATING
        } else {
            crate::state::WORKSPACE_UPDATING
        }
        .to_string();
        workspace.pending = Some(crate::state::PendingTransition {
            due: now + crate::state::LIFECYCLE_TRANSITION,
            owed: crate::state::OwedChange::Status(crate::state::WORKSPACE_ACTIVE.to_string()),
        });
```
src/ops/create_workspace.rs:375-381:
```
            status: crate::state::WORKSPACE_CREATING.to_string(),
            pending: Some(crate::state::PendingTransition {
                due: now + crate::state::LIFECYCLE_TRANSITION,
                owed: crate::state::OwedChange::Status(
                    crate::state::WORKSPACE_ACTIVE.to_string(),
                ),
            }),
```
The state module already owns the settling half of the rule it would join — src/state.rs:356 (`pub const LIFECYCLE_TRANSITION: Duration = Duration::from_millis(500);`) and src/state.rs:498-513 (`Workspace::settle`).

Tests that cover the behaviour and must stay unchanged: tests/all/state_roundtrip/workspace_in_flight_status.rs (rows at :344-419 assert the status each of these five paths reports — UPDATING, VERSION_UPDATING, UPGRADING — and the version afterwards), tests/all/state_roundtrip/license_lifecycle.rs, tests/all/state_roundtrip/workspace_license.rs:992 ("The upgrade is accepted, not finished."), tests/all/workspace_lifecycle.rs and tests/all/workspace_mutation_gating.rs (the in-flight ConflictException gating that depends on these statuses).

## Steps to Reproduce

1. Read src/ops/associate_license.rs:265-273 and src/ops/disassociate_license.rs:203-211: the same guard, span and owed status, differing only in the progressive status constant.
2. Read src/ops/update_workspace.rs:460-464, src/ops/update_workspace_configuration.rs:251-260 and src/ops/create_workspace.rs:375-381: three further copies of the `PendingTransition { due: now + LIFECYCLE_TRANSITION, owed: Status(WORKSPACE_ACTIVE) }` computation.
3. Observe that src/state.rs already owns the other half of the rule (LIFECYCLE_TRANSITION at :356, Workspace::settle at :498) and that nothing in the crate holds the accept-a-change half, so a change to the owed status or the guard has to be repeated in five handlers.
4. Run the suites that pin the resulting statuses (tests/all/state_roundtrip/workspace_in_flight_status.rs, tests/all/state_roundtrip/license_lifecycle.rs, tests/all/workspace_mutation_gating.rs): they assert the statuses and the settling, so a single shared helper leaves them all passing unchanged.
