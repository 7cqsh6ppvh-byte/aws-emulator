Issue-Severity: MEDIUM
Issue-Gap-Class: validation
Issue-Commit: 7025202a5b9c65e58901ad30f0a0df1394edff39

# CreateWorkspace mints a CUSTOMER_MANAGED workspace with no workspaceRoleArn — the record its sibling UpdateWorkspace refuses to produce

_Filed: 2026-12-05T21:57:30Z_
_Operation: CreateWorkspace | Class: validation_

> _Note: this issue was identified against the code base at commit `7025202a5b9c65e58901ad30f0a0df1394edff39`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`CreateWorkspaceRequest$permissionType` documents, for an API/CLI/CloudFormation create, that "You must also specify a `workspaceRoleArn` for a role that you will manage for the workspace to use when accessing those datasources and notification channels", and the same note tells the caller to "Use only the CUSTOMER_MANAGED permission type when creating a workspace with the API, CLI or Amazon Web Services CloudFormation".

`CreateWorkspace`'s handler never looks at `input.workspace_role_arn` in relation to `input.permission_type`. It applies the OTHER two cross-member rules the create's own members document (the `ORGANIZATION` / `workspaceOrganizationalUnits` pairing, and `organizationRoleName` being admitted only on a customer-managed record), but stores `workspace_role_arn: input.workspace_role_arn` unconditionally — so `POST /workspaces` with `permissionType: CUSTOMER_MANAGED` and no `workspaceRoleArn` answers 202 and persists a customer-managed workspace holding no role, which `DescribeWorkspace` then reports with `workspaceRoleArn` absent.

Its sibling writer of the very same record, `UpdateWorkspace`, refuses exactly that combination with the modelled `ValidationException` naming `workspaceRoleArn` — so the record one writer of this crate refuses to produce reaches the store through the other, which is precisely the failure mode the crate's own shared cross-member helper says it exists to prevent. The fix is the same shape the crate already uses for its two other cross-member rules: one construction in `crate::state`, consulted by both writers on the record each request leaves behind.

## Evidence

Model — `smithy_query(query="doc",shape="CreateWorkspaceRequest",member="permissionType")`:
```
<p>When creating a workspace through the Amazon Web Services API, CLI or Amazon Web Services CloudFormation, you must manage IAM roles and provision the permissions that the workspace needs ...</p> <p>You must also specify a <code>workspaceRoleArn</code> for a role that you will manage for the workspace to use when accessing those datasources and notification channels.</p> ... <note> <p>Use only the <code>CUSTOMER_MANAGED</code> permission type when creating a workspace with the API, CLI or Amazon Web Services CloudFormation. </p> </note>
```

Side 1 — the sibling writer REFUSES this record, src/ops/update_workspace.rs:356-384:
```
        let permission_after = input
            .permission_type
            .as_deref()
            .unwrap_or(&workspace.permission_type);
        let role_after = input
            .workspace_role_arn
            .as_deref()
            .or(workspace.workspace_role_arn.as_deref());
        if input.permission_type.as_deref() == Some(PERMISSION_TYPE_CUSTOMER_MANAGED)
            && role_after.is_none()
        {
            return Err(UpdateWorkspaceErrorModeled::ValidationException(
                ValidationException {
                    message: format!(
                        "workspaceRoleArn is required when permissionType is \
                         {PERMISSION_TYPE_CUSTOMER_MANAGED}"
                    ),
```

Side 2 — the create writer does not, src/ops/create_workspace.rs:371 and :392 (the only two places it touches these members, and `grep -n "CUSTOMER_MANAGED" src/ops/create_workspace.rs` matches only the doc header at :85 and :93 and the `organizationRoleName` comment at :266):
```
            permission_type: input.permission_type,
...
            workspace_role_arn: input.workspace_role_arn,
```
The create DOES enforce the other two cross-member rules — src/ops/create_workspace.rs:243-262 (`ORGANIZATION` requires units) and :273-278:
```
        if let Some(refusal) = crate::state::organization_role_name_not_permitted(
            input.organization_role_name.as_deref(),
            &input.permission_type,
        ) {
            return Err(CreateWorkspaceErrorModeled::ValidationException(refusal).into());
        }
```

The rule the crate states about itself — src/state.rs:1665-1671 (doc of `organization_role_name_not_permitted`):
```
/// The member "can only be used with a workspace that has the `permissionType` set to
/// `CUSTOMER_MANAGED`", which is a condition on the RECORD and not on the call that
/// writes it: every writer of a workspace judges the member against the permission type
/// its own request leaves behind — the one it sets, or the one already stored — so a
/// combination one writer refuses cannot reach the store through another for
/// `DescribeWorkspace` to report.
```
`workspaceRoleArn` on a CUSTOMER_MANAGED record is exactly such a combination, and it DOES reach the store through the create.

Test coverage: nothing asserts a reason for the divergence — tests/all/workspace_refusal_messages.rs:467-476 only records the current behaviour as a premise for the UPDATE rows:
```
/// A create of a customer-managed workspace holding no role: `CreateWorkspace` admits
/// one, and an update that names neither member of the pair is not judged against the
/// condition `permissionType` states for a request that sets it.
fn customer_managed_without_role_create() -> Value {
    json!({
        "accountAccessType": "CURRENT_ACCOUNT",
        "permissionType": CUSTOMER_MANAGED,
        "authenticationProviders": ["AWS_SSO"],
    })
}
```
The rule itself is pinned for `UpdateWorkspace` only — tests/all/workspace_refusal_messages.rs:493-508 (`update_workspace_refuses_the_member_combinations_the_model_rules_out`) and tests/all/workspace_refusal_messages/validation_exception_reason.rs:189-191. Several `CreateWorkspace` rows in tests/all/workspace_lifecycle.rs:295-358 send `permissionType: CUSTOMER_MANAGED` with no `workspaceRoleArn` and expect 202, so those fixtures would need the role added alongside the fix.

## Steps to Reproduce

1. Start the emulator with this service mounted.
2. POST /workspaces with {"accountAccessType":"CURRENT_ACCOUNT","permissionType":"CUSTOMER_MANAGED","authenticationProviders":["AWS_SSO"]} — no workspaceRoleArn.
3. Observe HTTP 202 instead of the ValidationException the member's own documentation requires ("You must also specify a workspaceRoleArn"); note the workspace id.
4. GET /workspaces/{id} — observe permissionType CUSTOMER_MANAGED with workspaceRoleArn absent.
5. Wait out state::LIFECYCLE_TRANSITION so the workspace is ACTIVE, then PUT /workspaces/{id} with {"permissionType":"CUSTOMER_MANAGED"} — observe HTTP 400 ValidationException naming workspaceRoleArn (src/ops/update_workspace.rs:364-384), i.e. UpdateWorkspace refuses to leave behind the very record CreateWorkspace just minted.
