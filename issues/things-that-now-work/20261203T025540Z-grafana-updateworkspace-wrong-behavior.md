Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 0720ef90cb47c367a7ea0227f60e45171125aa1d

# UpdateWorkspace converts a CUSTOMER_MANAGED workspace to SERVICE_MANAGED, the one use of permissionType its own documentation rules out

_Filed: 2026-12-03T02:55:40Z_
_Operation: UpdateWorkspace | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `0720ef90cb47c367a7ea0227f60e45171125aa1d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`UpdateWorkspaceRequest$permissionType` documents exactly one thing this member may NOT be used for: converting a workspace that is already `CUSTOMER_MANAGED` back to `SERVICE_MANAGED` — that conversion is available only in the Amazon Managed Grafana console. The handler applies the member unconditionally (`workspace.permission_type = value;`), never reading the value the record already holds, so `PUT /workspaces/{id}` with `{"permissionType":"SERVICE_MANAGED"}` against a customer-managed workspace answers 202 and persists the conversion; `DescribeWorkspace` then reports `permissionType: SERVICE_MANAGED` for a workspace the API is documented as unable to move there.

This is not a rule the crate never attempts: the SAME handler hand-enforces the other two prose-only conditions stated in the very same member's documentation — `workspaceRoleArn` being required when `permissionType` is set to `CUSTOMER_MANAGED` (update_workspace.rs:352-372) and `organizationRoleName` being admitted only on a customer-managed record (update_workspace.rs:379-399) — both with the same `ValidationException` + `ValidationExceptionField` payload and the same `PERMISSION_TYPE_CUSTOMER_MANAGED` constant. Only the adjacent prohibition in the same doc paragraph is skipped, so the handler implements one half of `permissionType`'s documentation and contradicts the other.

Disclosure for the fixer: one existing test row pins today's acceptance — tests/all/workspace_lifecycle.rs:646-651, inside `update_workspace_mutates_only_the_members_the_request_carries`. Its stated reason is the general patch rule ("`UpdateWorkspace` mutates exactly the members the request carries"), not a reason for permitting this particular conversion, and that row's baseline workspace is `CUSTOMER_MANAGED` (workspace_lifecycle.rs:605-607), which is precisely the record the model says cannot be converted through the API.

## Evidence

Model — `UpdateWorkspaceRequest$permissionType` (`smithy_query(query="doc",shape="UpdateWorkspaceRequest",member="permissionType")`), note at the end of the member's own documentation:
```
Do not use this to convert a CUSTOMER_MANAGED workspace to SERVICE_MANAGED. Do not include this parameter if you want to leave the workspace as SERVICE_MANAGED.
You can convert a CUSTOMER_MANAGED workspace to SERVICE_MANAGED using the Amazon Managed Grafana console.
```

Handler — the conversion is applied with no look at the stored value, services/service-com-amazonaws-grafana-awsgrafanacontrolplane/src/ops/update_workspace.rs:421-423:
```
        if let Some(value) = input.permission_type {
            workspace.permission_type = value;
        }
```

The same handler DOES enforce the other prose rules of the same member's documentation — services/service-com-amazonaws-grafana-awsgrafanacontrolplane/src/ops/update_workspace.rs:334-343 and 352-355:
```
        // `permissionType` states the same kind of rule about `workspaceRoleArn`:
        // "If you SPECIFY this as CUSTOMER_MANAGED, you must also specify a
        // workspaceRoleArn that the workspace will use for accessing Amazon Web
        // Services resources" — the condition is on the member this request
        // carries, so an update that names something else entirely is not judged
        // against it.
...
        if input.permission_type.as_deref() == Some(PERMISSION_TYPE_CUSTOMER_MANAGED)
            && role_after.is_none()
        {
```
and update_workspace.rs:379-381:
```
        if input.organization_role_name.is_some()
            && permission_after != PERMISSION_TYPE_CUSTOMER_MANAGED
        {
```

Test coverage (the row a fix must revisit) — tests/all/workspace_lifecycle.rs:646-651, whose baseline create is `"permissionType": "CUSTOMER_MANAGED"` (workspace_lifecycle.rs:607):
```
        (
            "the permission type",
            json!({"permissionType": "SERVICE_MANAGED"}),
            "/permissionType",
            json!("SERVICE_MANAGED"),
        ),
```
No test asserts that the conversion is refused, and no comment anywhere in the crate states a reason for admitting it (`grep -n "SERVICE_MANAGED" src/ops/update_workspace.rs` matches only the generated doc header).

## Steps to Reproduce

1. Start the emulator with this service mounted.
2. POST /workspaces with {"accountAccessType":"CURRENT_ACCOUNT","permissionType":"CUSTOMER_MANAGED","authenticationProviders":["AWS_SSO"],"workspaceRoleArn":"arn:aws:iam::000000000000:role/Baseline"} and note the returned workspace id.
3. Wait out state::LIFECYCLE_TRANSITION so the workspace settles to ACTIVE (an in-flight workspace would be refused with ConflictException first).
4. PUT /workspaces/{id} with {"permissionType":"SERVICE_MANAGED"} — observe HTTP 202 and `workspace.permissionType = "SERVICE_MANAGED"` in the answer.
5. GET /workspaces/{id} — observe the stored record now reports permissionType SERVICE_MANAGED, i.e. the API performed the conversion its own `permissionType` documentation says is only available in the Amazon Managed Grafana console.
6. Contrast with PUT /workspaces/{id} carrying {"organizationRoleName":"GrafanaOrganizationRole"} against a service-managed record, which the same handler refuses 400 at update_workspace.rs:379-399 on the strength of an equally prose-only sentence of the same documentation.
