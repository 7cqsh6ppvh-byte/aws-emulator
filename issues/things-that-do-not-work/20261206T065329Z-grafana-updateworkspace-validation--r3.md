Issue-Severity: MEDIUM
Issue-Gap-Class: validation
Issue-Commit: 45443fc86238feb7c1b3a26651f5d3ea34f611b0

# UpdateWorkspace leaves a stored organizationRoleName on a workspace it converts to SERVICE_MANAGED

_Filed: 2026-12-06T06:53:29Z_
_Operation: UpdateWorkspace | Class: validation_

> _Note: this issue was identified against the code base at commit `45443fc86238feb7c1b3a26651f5d3ea34f611b0`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The crate states that the `organizationRoleName` condition is a condition on the stored RECORD, judged against what a request leaves behind, and that both writers of a workspace run the one shared helper so that no sequence of calls can leave the ruled-out combination in the store. `UpdateWorkspace` breaks that: it hands the helper `input.organization_role_name.as_deref()` — the value the CALL carries — instead of the value the record holds AFTER the patch (`input.organization_role_name` falling back to `workspace.organization_role_name`). The helper returns `None` immediately when the request carries no member, so an update that only flips `permissionType` to `SERVICE_MANAGED` on a workspace that already stores an `organizationRoleName` passes the gate, writes the new permission type (update_workspace.rs:420-422) and leaves the stored role name untouched (update_workspace.rs:426-428). `DescribeWorkspace` then reports a SERVICE_MANAGED workspace carrying `organizationRoleName` — exactly the record the crate says cannot reach the store.

The same handler shows it knows how to do this: it computes `permission_after` (the post-patch permission type) and uses it, and it judges the sibling `accountAccessType: ORGANIZATION` rule on the post-patch value of BOTH of its members (`access_after`, `units_after`). Only the second half of the organizationRoleName pair is read off the request instead of off the record.

## Evidence

The helper's own doc says the judgement is on the record, not on the call — services/service-com-amazonaws-grafana-awsgrafanacontrolplane/src/state.rs:1762-1767:
```
/// The member "can only be used with a workspace that has the `permissionType` set to
/// `CUSTOMER_MANAGED`", which is a condition on the RECORD and not on the call that
/// writes it: every writer of a workspace judges the member against the permission type
/// its own request leaves behind — the one it sets, or the one already stored — so a
/// combination one writer refuses cannot reach the store through another for
/// `DescribeWorkspace` to report.
```

The handler's own comment repeats it — src/ops/update_workspace.rs:386-392:
```
        // `organizationRoleName` states the rule from the other direction: it
        // "can only be used with a workspace that has the permissionType set to
        // CUSTOMER_MANAGED", so carrying it against a record that is not customer
        // managed once this request's own members are applied is refused rather
        // than stored for `DescribeWorkspace` to report.
```
but the call passes the REQUEST's member, not the record's — src/ops/update_workspace.rs:393-398:
```
        if let Some(refusal) = crate::state::organization_role_name_not_permitted(
            input.organization_role_name.as_deref(),
            permission_after,
        ) {
            return Err(UpdateWorkspaceErrorModeled::ValidationException(refusal).into());
        }
```
and the stored value is never revisited — src/ops/update_workspace.rs:420-428:
```
        if let Some(value) = input.permission_type {
            workspace.permission_type = value;
        }
        ...
        if let Some(value) = input.organization_role_name {
            workspace.organization_role_name = Some(value);
        }
```
The same handler judges its sibling cross-member rule on post-patch values of both members — src/ops/update_workspace.rs:322-330:
```
        let access_after = input
            .account_access_type
            .as_deref()
            .unwrap_or(&workspace.account_access_type);
        let units_after = input
            .workspace_organizational_units
            .as_ref()
            .unwrap_or(&workspace.organizational_units);
        if access_after == "ORGANIZATION" && units_after.is_empty() {
```

The crate's own test suite states the rule the code breaks — tests/all/workspace_refusal_messages/organization_role_name_condition.rs:312-318:
```
/// THE RULE across the writers: the combination the condition rules out is refused the same
/// way by BOTH writers of a workspace record, so no order of calls leaves a workspace that
/// is not customer managed carrying the member.
```
and :13-18:
```
//! The condition is on the RECORD, not on the call that writes it, so EVERY writer of a
//! workspace judges the member against the permission type its own request leaves behind —
//! ... A workspace that is not customer managed therefore
//! never carries the member for a read to report, whichever call was made.
```
The same file shows the create that sets up the reachable state is ADMITTED — organization_role_name_condition.rs:212-222 ("a customer-managed workspace carrying the member", asserted 202 and reported back by DescribeWorkspace). No test exercises the two-call sequence: `neither_writer_stores_organization_role_name_off_a_customer_managed_workspace` (:316-373) only patches a workspace that was created SERVICE_MANAGED without the member, so nothing pins the current acceptance.

## Steps to Reproduce

1. Start the emulator with this service mounted.
2. POST /workspaces with {"accountAccessType":"CURRENT_ACCOUNT","permissionType":"CUSTOMER_MANAGED","authenticationProviders":["AWS_SSO"],"workspaceRoleArn":"arn:aws:iam::000000000000:role/GrafanaFixture","organizationRoleName":"org-role"} — observe 202 (the create admits this record) and note the workspace id.
3. Poll GET /workspaces/{id} until status is ACTIVE (otherwise the in-flight ConflictException gate answers first).
4. PUT /workspaces/{id} with {"permissionType":"SERVICE_MANAGED"} — observe HTTP 202: the helper is handed the request's absent organizationRoleName, so it returns None and nothing is refused.
5. GET /workspaces/{id} — observe permissionType SERVICE_MANAGED reported together with organizationRoleName "org-role", the combination state.rs:1762-1767 says "cannot reach the store through another" writer and organization_role_name_condition.rs:312-318 says "no order of calls" can leave.
6. Contrast with PUT /workspaces/{id} {"permissionType":"SERVICE_MANAGED","organizationRoleName":"org-role"} in one request, which IS refused 400 ValidationException (organization_role_name_condition.rs:349-352).
