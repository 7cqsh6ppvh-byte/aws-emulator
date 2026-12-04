Issue-Severity: MEDIUM
Issue-Gap-Class: error-response
Issue-Commit: f3d454c450565bd0b245befa8aede4e5545ba53c

# CreateWorkspaceServiceAccount mints an account on a workspace whose change is still in flight, skipping the crate's in-flight ConflictException gate

_Filed: 2026-12-04T08:30:00Z_
_Operation: CreateWorkspaceServiceAccount | Class: error-response_

> _Note: this issue was identified against the code base at commit `f3d454c450565bd0b245befa8aede4e5545ba53c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

This crate implements ONE rule for a change to a workspace that is not settled: `crate::state::workspace_in_flight` turns a workspace resting in a progressive `WorkspaceStatus` into the modelled `ConflictException`, and three handlers consult it before writing (`UpdateWorkspace`, `UpdateWorkspaceConfiguration`, `DeleteWorkspace`).

`CreateWorkspaceServiceAccount` writes to the very same workspace record (it pushes a `ServiceAccount` onto `workspace.service_accounts`) and declares `ConflictException` among its modelled errors, but never consults the gate: `grep -n "workspace_in_flight" src/ops/create_workspace_service_account.rs` matches nothing. The only `ConflictException` it ever raises is the name-clash one. So `POST /workspaces/{id}/serviceaccounts` issued while the workspace is `CREATING`, `UPDATING` or `DELETING` answers HTTP 200 and persists the account.

The worst case is a workspace whose deletion is already accepted: the create answers 200 with a service-account id, and the moment the removal the delete owes the store falls due, `release_deleted` drops the whole workspace record and the account the 200 reported with it — a client that reads it back with `ListWorkspaceServiceAccounts` is answered `ResourceNotFoundException` for the workspace. The handler reported success for a record that cannot be read back.

This crate's own service-account test suite states the rule the handler does not implement: its `await_status` helper exists precisely because "a workspace whose create is still in flight refuses a further change with `ConflictException`", so every case waits for `ACTIVE` before creating an account. A client that does not wait is answered 200 where the crate's stated rule says 409.

(Not a duplicate of the FIXED issue 20261128T022020Z-grafana-createworkspaceserviceaccount-error-response, which was about the `resourceId`/`resourceType` pair of the service-account QUOTA refusal; nothing filed covers the in-flight gate on this operation.)

## Evidence

The one gate, services/service-com-amazonaws-grafana-awsgrafanacontrolplane/src/state.rs:1300-1316:
```
/// `ConflictException` documents "A resource was in an inconsistent state during
/// an update or a deletion", which is exactly what a workspace is between the
/// `202` that started a change and the status the clock owes it
/// ([`IN_FLIGHT_WORKSPACE_STATUSES`]).
pub fn workspace_in_flight(workspace: &Workspace) -> Option<ConflictException> {
    IN_FLIGHT_WORKSPACE_STATUSES
        .contains(&workspace.status.as_str())
        .then(|| ConflictException {
            message: format!(
                "Workspace operation failed. Workspace is currently in the {} state.",
                workspace.status
            ),
```

Side 1 — the siblings that write the same record DO consult it:
- src/ops/update_workspace.rs:408 `if let Some(conflict) = crate::state::workspace_in_flight(workspace) {`
- src/ops/update_workspace_configuration.rs:228 `if let Some(conflict) = crate::state::workspace_in_flight(workspace) {`
- src/ops/delete_workspace.rs:198 `if let Some(conflict) = crate::state::workspace_in_flight(workspace) {`

Side 2 — this handler resolves the workspace and writes with no such check, src/ops/create_workspace_service_account.rs:205-239 then 266-288:
```
        // A service account hangs off a workspace, so an id naming none is a request
        // against a resource that does not exist.
        let Some(workspace) = store.settled_mut(&input.workspace_id, now) else {
```
```
        // `name` "must be unique within the workspace, ...", so a repeated name is refused
        if let Some(existing) = workspace.service_account_named(&input.name) {
            let conflict =
                crate::state::service_account_name_taken(&workspace.id, &input.name, &existing.id);
```
```
        let id = workspace.mint_service_account_id();
        ...
        workspace.service_accounts.push(account);
```
`grep -n "workspace_in_flight" src/ops/create_workspace_service_account.rs` → no match (the only call sites in the crate are the three above).

The modelled error is available to this operation — OPERATIONS.md:133:
```
- **Errors:** `AccessDeniedException (HTTP 403)`, `ConflictException (HTTP 409)`, `InternalServerException (HTTP 500)`, `ResourceNotFoundException (HTTP 404)`, `ServiceQuotaExceededException (HTTP 402)`, `ThrottlingException (HTTP 429)`, `ValidationException (HTTP 400)`
```

The record really is destroyed under the 200 — src/state.rs:1112-1122:
```
    pub fn release_deleted(&mut self, now: SystemTime) {
        let released: Vec<String> = self
            .workspaces
            .values()
            .filter(|workspace| workspace.removal_due(now))
            .map(|workspace| workspace.id.clone())
            .collect();
        for id in released {
            self.workspaces.remove(&id);
```

Test coverage — the suite for this operation states the rule the handler skips, tests/all/service_accounts.rs:143-145:
```
/// A workspace whose create is still in flight refuses a further change with
/// `ConflictException`, so a case that goes on to change one waits for the status it rests
/// in first — exactly as a client driving a change right after a create has to.
```
and every case calls `await_status(..., "ACTIVE")` before `create_account`, so no existing test sends this create at an unsettled workspace: adding the gate leaves tests/all/service_accounts.rs, tests/all/list_workspace_service_accounts.rs and tests/all/workspace_mutation_gating.rs (which drives the three 202 operations only) green.

## Steps to Reproduce

1. Start the emulator with this service mounted.
2. POST /workspaces with {"accountAccessType":"CURRENT_ACCOUNT","permissionType":"CUSTOMER_MANAGED","authenticationProviders":["AWS_SSO"]} — note the returned id; the workspace reports status CREATING for state::LIFECYCLE_TRANSITION.
3. Immediately (inside that span) POST /workspaces/{id}/serviceaccounts with {"name":"automation","grafanaRole":"ADMIN"} — observe HTTP 200 and a minted service-account id, where PUT /workspaces/{id} or PUT /workspaces/{id}/configuration sent at the same instant answer 409 ConflictException "Workspace operation failed. Workspace is currently in the CREATING state." from the shared gate.
4. Now the destructive variant: wait for ACTIVE, DELETE /workspaces/{id} (202, status DELETING), then immediately POST /workspaces/{id}/serviceaccounts with {"name":"ghost","grafanaRole":"ADMIN"} — observe HTTP 200 with an id.
5. Wait out state::LIFECYCLE_TRANSITION and GET /workspaces/{id}/serviceaccounts — observe 404 ResourceNotFoundException for the workspace: the account the 200 reported was never readable.
