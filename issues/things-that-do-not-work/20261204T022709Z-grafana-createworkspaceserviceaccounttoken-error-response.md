Issue-Severity: MEDIUM
Issue-Gap-Class: error-response
Issue-Commit: 5c85a5d0d5addca26527ae2059e171ed4d5e17c0

# CreateWorkspaceServiceAccountToken mints a token on a workspace whose deletion is already accepted, skipping the crate's in-flight ConflictException gate

_Filed: 2026-12-04T02:27:09Z_
_Operation: CreateWorkspaceServiceAccountToken | Class: error-response_

> _Note: this issue was identified against the code base at commit `5c85a5d0d5addca26527ae2059e171ed4d5e17c0`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

This handler resolves the workspace with `settled_mut`, checks the Grafana-version floor, the account's existence and the per-account token quota, and then writes a token record — but it never consults `crate::state::workspace_in_flight`, the helper this crate uses to refuse a change to a workspace whose previous accepted change has not settled. `ConflictException` is one of this operation's own modelled errors, and the handler never constructs it.

The consequence is a hollow 200. `DeleteWorkspace` answers 202 and leaves the workspace in `DELETING` with the clock owing the store its removal; until that removal falls due, `CreateWorkspaceServiceAccountToken` on that workspace succeeds and hands the caller the one-time `key` the model says is "not retrievable again". The token record lives on the workspace record, so `release_deleted` drops it with the workspace moments later: the key then authenticates nothing (`workspace_api::serve` answers 401, since `holds_live_bearer_digest` is read off a record that no longer exists) and `ListWorkspaceServiceAccountTokens` answers `ResourceNotFoundException`. The same hole admits a token mint against a workspace still in `CREATING` or `UPDATING`, where the crate's three other mutators answer 409.

The gate is not a missing feature: the helper exists in this crate, with a doc stating the rule, and three sibling handlers call it at exactly this point in their flow.

## Evidence

Side 1 — the rule and the helper, services/service-com-amazonaws-grafana-awsgrafanacontrolplane/src/state.rs:1296-1317:
```
/// The modelled `ConflictException` for a workspace whose previous accepted
/// change is still in flight, or `None` when it rests in a status a further
/// change is accepted in.
///
/// `ConflictException` documents "A resource was in an inconsistent state during
/// an update or a deletion", which is exactly what a workspace is between the
/// `202` that started a change and the status the clock owes it
/// ([`IN_FLIGHT_WORKSPACE_STATUSES`]).
pub fn workspace_in_flight(workspace: &Workspace) -> Option<ConflictException> {
```
and the siblings that apply it — src/ops/update_workspace.rs:401-410:
```
        // A change to a workspace whose previous accepted change is still in flight
        // is refused rather than written on top of it: the workspace is in an
        // inconsistent state until the clock settles it, which is the state
        // `ConflictException` is modelled for.
        if let Some(conflict) = crate::state::workspace_in_flight(workspace) {
            return Err(UpdateWorkspaceErrorModeled::ConflictException(conflict).into());
        }
```
src/ops/update_workspace_configuration.rs:228-230 and src/ops/delete_workspace.rs:198-200 do the same. `grep -n "workspace_in_flight" src/ops` matches only those three files.

Side 2 — this handler writes without it, src/ops/create_workspace_service_account_token.rs:212-219 and 287-313:
```
        let Some(workspace) = store.settled_mut(&input.workspace_id, now) else {
            return Err(
                CreateWorkspaceServiceAccountTokenErrorModeled::ResourceNotFoundException(
                    crate::state::workspace_not_found(&input.workspace_id),
                )
                .into(),
            );
        };
...
        // Re-reached mutably now that every refusal is behind us, so no refused request
        // has touched the store.
        let Some(account) = workspace.service_account_mut(&input.service_account_id) else {
...
        account.tokens.push(token);
```
The comment claims "every refusal is behind us", yet the modelled refusal for an inconsistent workspace is never taken. `ConflictException` IS modelled for this operation — crate OPERATIONS.md:155:
```
- **Errors:** `AccessDeniedException (HTTP 403)`, `ConflictException (HTTP 409)`, `InternalServerException (HTTP 500)`, `ResourceNotFoundException (HTTP 404)`, `ServiceQuotaExceededException (HTTP 402)`, `ThrottlingException (HTTP 429)`, `ValidationException (HTTP 400)`
```

Why the 200 is hollow — the record is dropped with the workspace, src/state.rs:1112-1123:
```
    pub fn release_deleted(&mut self, now: SystemTime) {
        let released: Vec<String> = self
            .workspaces
            .values()
            .filter(|workspace| workspace.removal_due(now))
...
            self.workspaces.remove(&id);
```
and the key the response handed out is recognised only off that record, src/state.rs:776-786 (`holds_live_bearer_digest`).

Test coverage: tests/all/workspace_mutation_gating.rs:19-25 states the gating rule and exercises it for the three 202 operations only; no test sends `POST /workspaces/{id}/serviceaccounts/{sa}/tokens` at a workspace in an in-flight status, so nothing pins the current acceptance.

## Steps to Reproduce

1. Start the emulator with this service mounted.
2. `POST /workspaces` with `{"accountAccessType":"CURRENT_ACCOUNT","permissionType":"CUSTOMER_MANAGED","authenticationProviders":["AWS_SSO"],"grafanaVersion":"9.4"}` and wait out `state::LIFECYCLE_TRANSITION` so the workspace reports ACTIVE.
3. `POST /workspaces/{id}/serviceaccounts` with `{"name":"ci","grafanaRole":"ADMIN"}` and note the service account id.
4. `DELETE /workspaces/{id}` — observe HTTP 202 with status `DELETING` (the removal is now owed by the clock, src/ops/delete_workspace.rs:201-208).
5. Immediately `POST /workspaces/{id}/serviceaccounts/{serviceAccountId}/tokens` with `{"name":"t1","secondsToLive":3600}` — observe HTTP 200 and a `serviceAccountToken.key`, where `PUT /workspaces/{id}` or `PUT /workspaces/{id}/configuration` at the same instant answers 409 `ConflictException` ("Workspace operation failed. Workspace is currently in the DELETING state.").
6. Wait out `state::LIFECYCLE_TRANSITION` and present the returned key as `Authorization: Bearer <key>` to `GET /api/org` on the announced endpoint — observe 401, i.e. the 200 above handed out a one-time key that authenticates nothing; `GET /workspaces/{id}/serviceaccounts/{serviceAccountId}/tokens` now answers 404.
