Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 3efe1137a7d8aebd355ef6dadecd8ad703c9da68

# A licence change overwrites an in-flight CREATING/UPDATING lifecycle, though its own comment says it "does not take its place in the lifecycle"

_Filed: 2026-12-01T23:41:56Z_
_Operation: DisassociateLicense | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `3efe1137a7d8aebd355ef6dadecd8ad703c9da68`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

Both licence handlers end by writing a new workspace status and a new clock-owed transition, guarded by ONE lifecycle test: `!workspace.deletion_in_flight()`. The comment above that guard states the principle in general terms — the call "takes the workspace's licence, not its place in the lifecycle" (`AssociateLicense` words it "puts a licence on the workspace, it does not take its place in the lifecycle") — but `deletion_in_flight()` is true only for a pending REMOVAL (state.rs:560-564). Every other in-flight lifecycle the crate recognises is written straight over.

So a workspace whose CREATE is still in flight (status CREATING, `pending` = Status(ACTIVE) due at the create instant + `LIFECYCLE_TRANSITION`) is, on a licence call, rewritten to `UPDATING` (disassociate) or `UPGRADING` (associate) with a brand-new `pending` due at THIS call's instant + `LIFECYCLE_TRANSITION`. Two consequences, both observable:

1. The workspace reports a status it was never in: a poller watching the create sees `CREATING` and then `UPGRADING`/`UPDATING` without the workspace ever having reached `ACTIVE`; the data plane then answers 503 "workspace ... is UPGRADING" for a workspace that has not finished being created (service/workspace_api.rs:325-333).
2. The transition the create registered is DISCARDED — the instant the clock already owed that workspace its `ACTIVE` is replaced, so `ACTIVE` is deferred to `LIFECYCLE_TRANSITION` after the licence call instead of after the create.

The crate holds a reading of the FULL in-flight set (`IN_FLIGHT_WORKSPACE_STATUSES`, state.rs:170-176, covering CREATING / DELETING / UPDATING / UPGRADING / VERSION_UPDATING) and its two other 202 writers refuse to write over ANY of them (update_workspace.rs:387-396, update_workspace_configuration.rs:220-228). The licence handlers consult only the DELETING part of that set, so the protection the handler comment claims for "the lifecycle" exists for exactly one of its five statuses.

Note: this is NOT about answering 409 — neither licence operation declares `ConflictException` — it is about the licence write replacing a status and a clock-owed transition that belong to another accepted call. `AssociateLicense` carries the identical code (associate_license.rs:256-268) and is described here rather than filed separately.

## Evidence

Side 1 — the rule the handler states, and the guard that implements it for the deletion lifecycle ONLY. services/service-com-amazonaws-grafana-awsgrafanacontrolplane/src/ops/disassociate_license.rs:189-209:
```
        if workspace.remove_license(&input.license_type) {
            workspace.modified = now;
            // Removing a licence is ACCEPTED, not finished — the model answers 202 for it
            ...
            // A workspace whose DELETION is already in flight keeps the status and the
            // removal that deletion owes it: this call takes the workspace's licence, not
            // its place in the lifecycle.
            if !workspace.deletion_in_flight() {
                workspace.status = crate::state::WORKSPACE_UPDATING.to_string();
                workspace.pending = Some(crate::state::PendingTransition {
                    due: now + crate::state::LIFECYCLE_TRANSITION,
                    owed: crate::state::OwedChange::Status(
                        crate::state::WORKSPACE_ACTIVE.to_string(),
                    ),
                });
            }
        }
```
the sibling licence handler is identical — src/ops/associate_license.rs:256-268:
```
            // A workspace whose DELETION is already in flight keeps the status and the
            // removal that deletion owes it: this call puts a licence on the workspace, it
            // does not take its place in the lifecycle.
            if !workspace.deletion_in_flight() {
                workspace.status = crate::state::WORKSPACE_UPGRADING.to_string();
                workspace.pending = Some(crate::state::PendingTransition {
                    due: now + crate::state::LIFECYCLE_TRANSITION,
```

Side 2 — the guard covers a pending REMOVAL alone. src/state.rs:552-564:
```
    /// Whether this workspace's deletion has already been accepted and the
    /// removal the clock owes it has not fallen due yet — the span the workspace
    /// reports `DELETING` for.
    ...
    pub fn deletion_in_flight(&self) -> bool {
        self.pending
            .as_ref()
            .is_some_and(|pending| pending.owed == OwedChange::Removal)
    }
```
while the crate's own reading of what "in flight" means is wider — src/state.rs:161-176:
```
/// The `WorkspaceStatus` values naming work on a workspace that is still IN
/// FLIGHT: the statuses a `202 Accepted` leaves the workspace in, each of which
/// the clock owes a further change out of.
...
pub const IN_FLIGHT_WORKSPACE_STATUSES: &[&str] = &[
    WORKSPACE_CREATING,
    WORKSPACE_DELETING,
    WORKSPACE_UPDATING,
    WORKSPACE_UPGRADING,
    "VERSION_UPDATING",
];
```

Side 3 — the crate's other 202 writers never write over an in-flight workspace. src/ops/update_workspace.rs:387-396:
```
        // A change to a workspace whose previous accepted change is still in flight
        // is refused rather than written on top of it: the workspace is in an
        // inconsistent state until the clock settles it, which is the state
        // `ConflictException` is modelled for. ...
        if let Some(conflict) = crate::state::workspace_in_flight(workspace) {
            return Err(UpdateWorkspaceErrorModeled::ConflictException(conflict).into());
        }
```
(same at src/ops/update_workspace_configuration.rs:226-228).

What the create registers and this call discards — src/ops/create_workspace.rs:350-356:
```
            status: crate::state::WORKSPACE_CREATING.to_string(),
            pending: Some(crate::state::PendingTransition {
                due: now + crate::state::LIFECYCLE_TRANSITION,
                owed: crate::state::OwedChange::Status(
                    crate::state::WORKSPACE_ACTIVE.to_string(),
                ),
            }),
```

Test coverage: only the DELETING lifecycle is pinned — tests/all/state_roundtrip/workspace_license.rs:531-534:
```
/// THE RULE where the removal meets a lifecycle already in flight: taking the licence off a
/// workspace whose deletion has been accepted removes the licence and leaves the deletion
/// exactly where it was — the workspace keeps reporting `DELETING` and is still removed
/// when the clock makes that removal due.
```
Every other licence case starts from a settled workspace (`active_workspace`, workspace_license.rs:183-211, which waits for `ACTIVE` before the case runs), so no test exercises a licence call against a CREATING or UPDATING workspace and nothing pins the current overwrite. tests/all/workspace_mutation_gating.rs:212-224 (`fn mutations()`) drives `UpdateWorkspace` and `UpdateWorkspaceConfiguration` only.

## Steps to Reproduce

1. Start the emulator with this service mounted.
2. POST /workspaces with {"accountAccessType":"CURRENT_ACCOUNT","permissionType":"CUSTOMER_MANAGED","authenticationProviders":["AWS_SSO"]} — observe 202 with workspace.status == "CREATING" (the clock owes ACTIVE at create+state::LIFECYCLE_TRANSITION); note the id.
3. Immediately, INSIDE that span, DELETE /workspaces/{id}/licenses/ENTERPRISE (or POST /workspaces/{id}/licenses/ENTERPRISE_FREE_TRIAL for the associate side) — observe 202 and the answered workspace reporting status "UPDATING" ("UPGRADING" for the associate side) for a workspace whose create has not finished.
4. GET /workspaces/{id} still inside the window — observe the same non-CREATING status: the workspace reports a status it was never in, and the CREATING→ACTIVE transition the create registered has been replaced by one due LIFECYCLE_TRANSITION after the licence call, so ACTIVE arrives later than the create's own owed instant.
5. Contrast, in the same window: PUT /workspaces/{id} with {"workspaceDescription":"x"} — observe 409 ConflictException "Workspace operation failed. Workspace is currently in the CREATING state." from crate::state::workspace_in_flight, i.e. the crate's other 202 writer refuses to write over exactly this state.
6. Repeat step 3 against a workspace left UPDATING by an accepted PUT /workspaces/{id} — observe the licence call likewise replaces that update's status and its owed transition.
7. Observe the deletion lifecycle IS protected (disassociate_license.rs:201 / associate_license.rs:260 `if !workspace.deletion_in_flight()`), so the handler already distinguishes lifecycles — only the deletion one.
