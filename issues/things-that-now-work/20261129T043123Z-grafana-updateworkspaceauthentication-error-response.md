Issue-Severity: MEDIUM
Issue-Gap-Class: error-response
Issue-Commit: 24a1169fac9fb319d9b385195aa8663ce967af37

# UpdateWorkspaceAuthentication rewrites a workspace whose deletion is already accepted, skipping the crate's in-flight ConflictException gate

_Filed: 2026-11-29T04:31:23Z_
_Operation: UpdateWorkspaceAuthentication | Class: error-response_

> _Note: this issue was identified against the code base at commit `24a1169fac9fb319d9b385195aa8663ce967af37`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`UpdateWorkspaceAuthentication` is a mutator that declares `ConflictException` (HTTP 409) in its modelled error set, and this crate holds exactly one reading of that failure mode: `crate::state::workspace_in_flight`, whose own doc says a workspace between the accepted change and the status the clock owes it is what `ConflictException` ("A resource was in an inconsistent state during an update or a deletion") is for. Its sibling mutators `UpdateWorkspace` and `UpdateWorkspaceConfiguration` both call that gate and refuse such a workspace with 409.

The handler never calls it. After `DeleteWorkspace` has been accepted (the record reports `DELETING` and the clock owes the store its removal), `POST /workspaces/{id}/authentication` still resolves the record and writes to it — it replaces `workspace.authentication_providers`, may overwrite `workspace.saml_configuration`, and bumps `workspace.modified` — and answers 200 with the rewritten `AuthenticationDescription`. For the identical workspace state the crate's own suite pins the opposite answer for the sibling: `UpdateWorkspace on a DELETING workspace must answer 409 ConflictException`. The crate's data plane treats the same workspace as no longer serving (`workspace_api::serve` answers 503 for a non-`ACTIVE` workspace, "not once a deletion has been accepted for it"), so the authentication of a workspace being torn down is rewritten while nothing can use it.

Consequences inside this crate:
1. The same documented failure mode is answered 409 by `PUT /workspaces/{id}` and 200 by `POST /workspaces/{id}/authentication` for one and the same workspace state, so the `ConflictException` variant this operation's `#[operation_error]` enum declares (update_workspace_authentication.rs:105) can never be constructed by any input.
2. A refused-elsewhere write lands on a record whose removal is already due, so state a later caller can never read back is still accepted as if it had taken effect.

Note on scope, from the tests: the crate's authentication suite calls this operation immediately after a create and asserts 200 while the workspace is still `CREATING`, so that status is pinned; the `DELETING` case — a workspace whose deletion the service has already accepted — is pinned by nothing and is the state the sibling explicitly refuses.

## Evidence

Model — `UpdateWorkspaceAuthentication` declares the conflict (`smithy_query(query="operation", operation="UpdateWorkspaceAuthentication")`):
```
"errors": [... {"shape": "ConflictException", "errorKind": "client", "httpError": 409}, ...], "http": {"code": 200, "method": "POST", "uri": "/workspaces/{workspaceId}/authentication"}
```
and the handler's own doc header repeats its trigger — services/service-com-amazonaws-grafana-awsgrafanacontrolplane/src/ops/update_workspace_authentication.rs:76:
```
//! * `ConflictException` (HTTP 409) — A resource was in an inconsistent state during an
```

The crate's single reading of that state — src/state.rs:1119-1127:
```
/// `ConflictException` documents "A resource was in an inconsistent state during
/// an update or a deletion", which is exactly what a workspace is between the
/// `202` that started a change and the status the clock owes it
/// ([`IN_FLIGHT_WORKSPACE_STATUSES`]). ...
pub fn workspace_in_flight(workspace: &Workspace) -> Option<ConflictException> {
    IN_FLIGHT_WORKSPACE_STATUSES
        .contains(&workspace.status.as_str())
```
(`IN_FLIGHT_WORKSPACE_STATUSES` carries `CREATING`, `DELETING`, `UPDATING` — src/state.rs:141-143.)

Sibling 1 calls it — src/ops/update_workspace.rs:394-396:
```
        if let Some(conflict) = crate::state::workspace_in_flight(workspace) {
            return Err(UpdateWorkspaceErrorModeled::ConflictException(conflict).into());
        }
```
Sibling 2 calls it — src/ops/update_workspace_configuration.rs:226-228:
```
        if let Some(conflict) = crate::state::workspace_in_flight(workspace) {
            return Err(UpdateWorkspaceConfigurationErrorModeled::ConflictException(conflict).into());
        }
```

The handler under review does not — src/ops/update_workspace_authentication.rs:191-209 (its whole state path; `grep -n workspace_in_flight src/ops/update_workspace_authentication.rs` finds nothing):
```
        let Some(workspace) = store.settled_mut(&input.workspace_id, now) else {
            return Err(
                UpdateWorkspaceAuthenticationErrorModeled::ResourceNotFoundException(
                    crate::state::workspace_not_found(&input.workspace_id),
                )
                .into(),
            );
        };

        // `authenticationProviders` is `@required`, so it REPLACES the stored
        // list: ...
        workspace.authentication_providers = input.authentication_providers;
        if let Some(configuration) = input.saml_configuration {
            workspace.saml_configuration = Some(configuration);
        }
        workspace.modified = now;
```

The sibling's answer for the very same state is pinned — tests/all/workspace_lifecycle.rs:903-911:
```
        let refused = update(&router, &id, json!({"workspaceName": "zombie"})).await;
        assert_eq!(
            (refused.status, refused.error_code()),
            (409, "ConflictException"),
            "case {index}: UpdateWorkspace on a DELETING workspace must answer 409 \
             ConflictException, got {} with {:?}",
```
and the same crate calls such a workspace not serving — src/service/workspace_api.rs:294-304:
```
    // A workspace announces its endpoint from the moment it is created, but its
    // Grafana server is running only while the workspace is ACTIVE — not before it
    // is up, and not once a deletion has been accepted for it.
    if workspace.status != ACTIVE {
        return json(
            503,
```

Test coverage for THIS operation: tests/all/workspace_authentication.rs:325-334 drives it immediately after `create_with` (so against a `CREATING` workspace) and asserts 200 —
```
        let id = create_with(&router, &case.create_providers).await;
        ...
            let updated = update_authentication(&router, &id, request.clone()).await;
            assert_eq!(
                updated.status, 200,
```
No test anywhere calls `POST /workspaces/{id}/authentication` after a `DeleteWorkspace`: the only rows that drive an operation against a `DELETING` workspace are tests/all/workspace_mutation_gating.rs:266-270 (UpdateWorkspace / UpdateWorkspaceConfiguration) and workspace_mutation_gating.rs:461-466 (the four READS), so nothing pins the current acceptance of a write on a workspace whose deletion was accepted.

## Steps to Reproduce

1. Start the emulator with this service mounted.
2. POST /workspaces with {"accountAccessType":"CURRENT_ACCOUNT","permissionType":"CUSTOMER_MANAGED","authenticationProviders":["AWS_SSO"]} — note the workspace id.
3. Wait out state::LIFECYCLE_TRANSITION so GET /workspaces/{id} reports status ACTIVE.
4. DELETE /workspaces/{id} — observe 202 with status DELETING (the removal is owed by the clock).
5. Inside that span, PUT /workspaces/{id} with {"workspaceName":"zombie"} — observe 409 ConflictException "Workspace operation failed. Workspace is currently in the DELETING state." from crate::state::workspace_in_flight.
6. Inside that same span, POST /workspaces/{id}/authentication with {"authenticationProviders":["SAML"]} — observe HTTP 200 and the rewritten authentication, i.e. the write the sibling refuses for the identical state is accepted and stored.
7. GET /workspaces/{id}/authentication before the removal falls due — observe the new provider list on a workspace that is being deleted; observe also that no input can make this operation emit the ConflictException its error enum declares (update_workspace_authentication.rs:105).
