Issue-Severity: MEDIUM
Issue-Gap-Class: validation
Issue-Commit: 7548c84c06b183eee2435460c0a00bfa3c8570f1

# CreateWorkspace stores organizationRoleName on a SERVICE_MANAGED workspace, the record its sibling UpdateWorkspace refuses to produce

_Filed: 2026-12-01T01:52:26Z_
_Operation: CreateWorkspace | Class: validation_

> _Note: this issue was identified against the code base at commit `7548c84c06b183eee2435460c0a00bfa3c8570f1`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`organizationRoleName` is documented as usable only on a workspace whose `permissionType` is `CUSTOMER_MANAGED`, and this crate already implements that rule — but only on the UPDATE path. `UpdateWorkspace` judges the member against the post-patch record and refuses with the modelled `ValidationException` (update_workspace.rs:365-385). `CreateWorkspace` stores the member unconditionally (create_workspace.rs:365), so `POST /workspaces` with `{"permissionType":"SERVICE_MANAGED","organizationRoleName":"..."}` answers 202 and persists exactly the combination the update path declares impossible; `DescribeWorkspace` then reports `organizationRoleName` on a `SERVICE_MANAGED` workspace.

The gap is not a missing feature: the create handler already implements the OTHER documented cross-member rule of the same shape in the same function — `accountAccessType: ORGANIZATION` requires `workspaceOrganizationalUnits` (create_workspace.rs:239-262) — with the same `ValidationException` + `ValidationExceptionField` payload the update path uses. Only this one condition is skipped, so the two writers of the same record disagree about which records are legal.

Out of scope deliberately: the create-side acceptance of `permissionType: CUSTOMER_MANAGED` with no `workspaceRoleArn`, which tests/all/workspace_refusal_messages.rs:416-425 pins ("A create of a customer-managed workspace holding no role: `CreateWorkspace` admits one"). This issue is only about `organizationRoleName`, which no test pins on the create path.

## Evidence

Model — `UpdateWorkspaceRequest$organizationRoleName` (`smithy_query(query="doc",shape="UpdateWorkspaceRequest",member="organizationRoleName")`), the sentence the crate itself quotes:
```
The name of an IAM role that already exists to use to access resources through Organizations. This can only be used with a workspace that has the permissionType set to CUSTOMER_MANAGED.
```

Side 1 — the rule IS implemented, services/service-com-amazonaws-grafana-awsgrafanacontrolplane/src/ops/update_workspace.rs:360-385:
```
        // `organizationRoleName` states the rule from the other direction: it
        // "can only be used with a workspace that has the permissionType set to
        // CUSTOMER_MANAGED", so carrying it against a record that is not customer
        // managed once this request's own members are applied is refused rather
        // than stored for `DescribeWorkspace` to report.
        if input.organization_role_name.is_some()
            && permission_after != PERMISSION_TYPE_CUSTOMER_MANAGED
        {
            return Err(UpdateWorkspaceErrorModeled::ValidationException(
                ValidationException {
                    message: format!(
                        "organizationRoleName can only be used with a workspace whose \
                         permissionType is {PERMISSION_TYPE_CUSTOMER_MANAGED}"
                    ),
```

Side 2 — the create path stores it with no such check, services/service-com-amazonaws-grafana-awsgrafanacontrolplane/src/ops/create_workspace.rs:364-365:
```
            organizational_units: input.workspace_organizational_units.unwrap_or_default(),
            organization_role_name: input.organization_role_name,
```
`grep -n "CUSTOMER_MANAGED" src/ops/create_workspace.rs` matches only the generated doc header (create_workspace.rs:85-94), never the handler body.

The create handler already implements the sibling cross-member rule, so the pattern is present in the very same function — create_workspace.rs:239-262:
```
        // `accountAccessType` documents the one cross-member rule the model
        // cannot express: "If you specify ORGANIZATION, you must specify which
        // organizational units the workspace can access in the
        // workspaceOrganizationalUnits parameter."
        if input.account_access_type == "ORGANIZATION"
            && input
                .workspace_organizational_units
                .as_ref()
                .is_none_or(Vec::is_empty)
        {
            return Err(CreateWorkspaceErrorModeled::ValidationException(
```

Test coverage: the refusal is pinned for UpdateWorkspace — tests/all/workspace_refusal_messages.rs:476-481:
```
        (
            "organizationRoleName with the service-managed permission type in one request",
            customer_managed_create(),
            json!({"permissionType": SERVICE_MANAGED, "organizationRoleName": ORGANIZATION_ROLE}),
            "organizationRoleName",
        ),
```
No test sends `organizationRoleName` on a create whose `permissionType` is `SERVICE_MANAGED`: every create carrying the member is customer managed — tests/all/workspace_lifecycle.rs:259-268:
```
        (
            "organization access with the organizational units it requires",
            json!({
                "accountAccessType": "ORGANIZATION",
                "permissionType": "CUSTOMER_MANAGED",
                "authenticationProviders": ["SAML"],
                "workspaceOrganizationalUnits": ["ou-1234-abcdefgh", "ou-1234-ijklmnop"],
                "organizationRoleName": "GrafanaOrganizationRole",
```
so adding the gate to the create leaves every existing test green.

## Steps to Reproduce

1. Start the emulator with this service mounted.
2. POST /workspaces with {"accountAccessType":"CURRENT_ACCOUNT","permissionType":"SERVICE_MANAGED","authenticationProviders":["AWS_SSO"],"organizationRoleName":"GrafanaOrganizationRole"} — observe HTTP 202 instead of the ValidationException the member's own documentation requires ("This can only be used with a workspace that has the permissionType set to CUSTOMER_MANAGED"), and note the returned workspace id.
3. GET /workspaces/{id} — observe permissionType SERVICE_MANAGED reported together with organizationRoleName "GrafanaOrganizationRole".
4. Wait out state::LIFECYCLE_TRANSITION so the workspace reports ACTIVE, then PUT /workspaces/{id} with {"organizationRoleName":"GrafanaOrganizationRole"} — observe 400 ValidationException from update_workspace.rs:365-385 for the same member/record combination the create just stored, i.e. the two writers of one record disagree.
5. Contrast with POST /workspaces carrying {"accountAccessType":"ORGANIZATION"} and no workspaceOrganizationalUnits, which the same handler refuses 400 at create_workspace.rs:243-262.
