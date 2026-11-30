Issue-Severity: MEDIUM
Issue-Gap-Class: error-response
Issue-Commit: bc83987fcdf03d7311a2589b04471b3215da6fcf

# CreateWorkspaceApiKey mints a key on a workspace whose deletion is already accepted, skipping the crate's in-flight ConflictException gate

_Filed: 2026-11-30T19:10:29Z_
_Operation: CreateWorkspaceApiKey | Class: error-response_

> _Note: this issue was identified against the code base at commit `bc83987fcdf03d7311a2589b04471b3215da6fcf`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`CreateWorkspaceApiKey` declares `ConflictException` (HTTP 409) whose documented trigger is "A resource was in an inconsistent state during an update or a deletion". The crate holds exactly one reading of that state — `crate::state::workspace_in_flight`, whose own doc says it is the modelled `ConflictException` "for a workspace whose previous accepted change is still in flight" — and two handlers call it. `CreateWorkspaceApiKey` does not: it resolves the workspace through `store.settled_mut` (which keeps returning the record for the whole span between the accepted `DeleteWorkspace` and the removal falling due) and then inserts the key unconditionally.

So inside that span: `PUT /workspaces/{id}` answers 409 naming the `DELETING` state, while `POST /workspaces/{id}/apikeys` answers 200 and hands the caller a key. The key is written onto a record the clock is already owed the removal of, so when the removal falls due `release_deleted` drops the workspace and the key with it: the caller was told the mint succeeded and holds a credential that authenticates nothing, with no error anywhere in between. The `ConflictException` variant this operation's own `#[operation_error]` enum declares is constructed only for the key-name clash, so no workspace state can ever produce it.

The same omission is in the two sibling sub-resource creates (`CreateWorkspaceServiceAccount`, `CreateWorkspaceServiceAccountToken`), which also declare `ConflictException`; they are the same single missing call and are described here rather than filed separately.

## Evidence

The documented trigger, in this operation's own modelled contract — services/service-com-amazonaws-grafana-awsgrafanacontrolplane/src/ops/create_workspace_api_key.rs:74:
```
//! * `ConflictException` (HTTP 409) — A resource was in an inconsistent state during an
```
(also OPERATIONS.md:61, which lists `ConflictException (HTTP 409)` among this operation's errors) and the variant it declares — create_workspace_api_key.rs:105:
```
    ConflictException(ConflictException),
```

The crate's one reading of that state — src/state.rs:1155-1165:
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
and `IN_FLIGHT_WORKSPACE_STATUSES` includes `WORKSPACE_DELETING` (src/state.rs:147-153).

Siblings that call it — src/ops/update_workspace.rs:394-396:
```
        if let Some(conflict) = crate::state::workspace_in_flight(workspace) {
            return Err(UpdateWorkspaceErrorModeled::ConflictException(conflict).into());
        }
```
and src/ops/update_workspace_configuration.rs:226-228:
```
        if let Some(conflict) = crate::state::workspace_in_flight(workspace) {
            return Err(UpdateWorkspaceConfigurationErrorModeled::ConflictException(conflict).into());
        }
```
`grep -rn workspace_in_flight src/` returns only those three sites (state.rs:1165, update_workspace.rs:394, update_workspace_configuration.rs:226) — the handler under review is not among them.

The handler under review resolves a `DELETING` workspace and writes to it — src/ops/create_workspace_api_key.rs:216-227 and :278-287:
```
        let now = ::std::time::SystemTime::now();
        let mut store = state.lock();

        // A key is minted ON a workspace, so an id naming none has nothing to mint a
        // key against. Settling first is what drops the keys whose `secondsToLive`
        // has already run out.
        let Some(workspace) = store.settled_mut(&input.workspace_id, now) else {
```
```
        workspace.api_keys.insert(
            input.key_name.clone(),
            crate::state::ApiKey { ... },
        );
```
`settled_mut` keeps returning the record until the removal is due — src/state.rs:919-924 / :971-981 (`release_deleted` drops the workspace, and the keys live on that record, src/state.rs:380-383: "They live on the workspace record, so deleting the workspace forgets them too").

Test coverage: nothing pins the current acceptance. `grep -rn DELETING tests/` shows the in-flight rows only in tests/all/workspace_mutation_gating.rs, whose `fn mutations()` (workspace_mutation_gating.rs:212-224) drives `UpdateWorkspace` and `UpdateWorkspaceConfiguration` only, and tests/all/workspace_api_keys.rs never issues a create against a workspace whose delete was accepted.

## Steps to Reproduce

1. Start the emulator with this service mounted.
2. POST /workspaces with {"accountAccessType":"CURRENT_ACCOUNT","permissionType":"CUSTOMER_MANAGED","authenticationProviders":["AWS_SSO"]} and wait until DescribeWorkspace reports status ACTIVE.
3. DELETE /workspaces/{id} — observe 202 with workspace.status == "DELETING" (the clock owes the store the removal for state::LIFECYCLE_TRANSITION).
4. Immediately, inside that span, PUT /workspaces/{id} with {"workspaceDescription":"x"} — observe 409 ConflictException "Workspace operation failed. Workspace is currently in the DELETING state." from crate::state::workspace_in_flight.
5. Immediately, inside the same span, POST /workspaces/{id}/apikeys with {"keyName":"k","keyRole":"ADMIN","secondsToLive":3600} — observe HTTP 200 and a `key` handed back for the same in-flight workspace.
6. Wait out state::LIFECYCLE_TRANSITION, then GET /workspaces/{id} — observe 404: the workspace and the key just minted are gone, so the 200 of step 5 reported a mint that could not survive.
7. Observe that no input and no workspace state can make CreateWorkspaceApiKey emit the ConflictException its error enum declares other than a duplicate keyName (create_workspace_api_key.rs:232).
