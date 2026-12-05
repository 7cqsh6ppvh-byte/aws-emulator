Issue-Severity: MEDIUM
Issue-Gap-Class: validation
Issue-Commit: e11da922ae2cd9d2046bbf0386d2925304a59ae1

# A vpcConfiguration carrying duplicate securityGroupIds or subnetIds is stored, though both members document "Duplicates not allowed"

_Filed: 2026-12-01T12:33:51Z_
_Operation: UpdateWorkspace | Class: validation_

> _Note: this issue was identified against the code base at commit `e11da922ae2cd9d2046bbf0386d2925304a59ae1`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`VpcConfiguration`'s two members each document, in the member's own text, that duplicates are not allowed. The model expresses that with prose only — `SecurityGroupIds` and `SubnetIds` carry `@length` and nothing else, no `@uniqueItems` — so the request-boundary validator has no trait to refuse a repeated id with, and the rule is the handler's to enforce. Neither handler that accepts the member enforces it: `UpdateWorkspace` assigns `workspace.vpc_configuration = Some(value)` unconditionally (update_workspace.rs:431-433) and `CreateWorkspace` stores `vpc_configuration: input.vpc_configuration` verbatim (create_workspace.rs:368), so `{"securityGroupIds":["sg-1","sg-1"],"subnetIds":["subnet-1","subnet-1"]}` is accepted with 202 and `DescribeWorkspace` / `ListWorkspaces` then report the duplicated lists back as the workspace's VPC configuration.

This is the same KIND of rule these two handlers already implement for the cross-member conditions the model states in prose — `CreateWorkspace` refuses `accountAccessType: ORGANIZATION` with no organizational unit, `UpdateWorkspace` judges the same rule on the post-patch record, and `CreateWorkspaceApiKey` enforces the documented `keyRole` value set that `keyRole`'s bare `String` type cannot express — and the `ValidationException` + `ValidationExceptionField` payload shape is already built in the same function.

It is a DIFFERENT rule from the already-fixed UpdateWorkspace/validation issue (which was about `permissionType` / `workspaceRoleArn` / `organizationRoleName`); nothing in the crate mentions uniqueness of the VPC id lists.

## Evidence

Model, `VpcConfiguration` members (`smithy_query(query="shape",shape="VpcConfiguration")`):
```
"securityGroupIds": {"target": "SecurityGroupIds", "required": true, "length": {"min": 1, "max": 5}, "type": "list", "doc": "<p>The list of Amazon EC2 security group IDs attached to the Amazon VPC for your Grafana workspace to connect. Duplicates not allowed.</p>"}
"subnetIds": {"target": "SubnetIds", "required": true, "length": {"min": 2, "max": 6}, "type": "list", "doc": "<p>The list of Amazon EC2 subnet IDs created in the Amazon VPC for your Grafana workspace to connect. Duplicates not allowed.</p>"}
```
The two list shapes declare NO `@uniqueItems`, so the boundary validator cannot refuse a repeat (`smithy_query(query="shape",shape="SecurityGroupIds,SubnetIds")`):
```
"SecurityGroupIds": {"type": "list", "length": {"min": 1, "max": 5}, "member": {"target": "SecurityGroupId", "length": {"min": 0, "max": 255}}}
"SubnetIds": {"type": "list", "length": {"min": 2, "max": 6}, "member": {"target": "SubnetId", "length": {"min": 0, "max": 255}}}
```

The handler under review stores the member with no check — services/service-com-amazonaws-grafana-awsgrafanacontrolplane/src/ops/update_workspace.rs:431-436:
```
        if let Some(value) = input.vpc_configuration {
            workspace.vpc_configuration = Some(value);
        }
        if input.remove_vpc_configuration == Some(true) {
            workspace.vpc_configuration = None;
        }
```
and its create sibling likewise — src/ops/create_workspace.rs:368:
```
            vpc_configuration: input.vpc_configuration,
```

The same handlers DO enforce the prose-only rules they were given — src/ops/create_workspace.rs:239-250:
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
```
and src/ops/create_workspace_api_key.rs:195-198:
```
        // `keyRole` is modelled as a bare `String`, so the boundary validator admits
        // any value: the documented set ("Valid values: ADMIN|EDITOR|VIEWER", the same
        // three this service's `Role` shape declares) is enforced here instead.
        if !crate::state::API_KEY_ROLES.contains(&input.key_role.as_str()) {
```

Test coverage: nothing pins the current acceptance. `grep -rn "securityGroupIds\|duplicate" services/service-com-amazonaws-grafana-awsgrafanacontrolplane/{src,tests}` matches only distinct-id rows — tests/all/workspace_lifecycle.rs:293 (`["sg-0123456789abcdef0"]`), :561, :622-627 (`["sg-00000000000000001", "sg-00000000000000002"]`), :709 — and src/ops/types/shared_types.rs:177 (`pub security_group_ids: Vec<String>`); no handler, comment or test mentions duplicates at all.

## Steps to Reproduce

1. Start the emulator with this service mounted.
2. POST /workspaces with {"accountAccessType":"CURRENT_ACCOUNT","permissionType":"CUSTOMER_MANAGED","authenticationProviders":["AWS_SSO"]} and note the workspace id.
3. Wait out state::LIFECYCLE_TRANSITION so DescribeWorkspace reports ACTIVE (otherwise the in-flight ConflictException gate answers first).
4. PUT /workspaces/{id} with {"vpcConfiguration":{"securityGroupIds":["sg-0123456789abcdef0","sg-0123456789abcdef0"],"subnetIds":["subnet-0123456789abcdef0","subnet-0123456789abcdef0"]}} — observe HTTP 202 instead of the modelled ValidationException, although both members document "Duplicates not allowed." (the @length bounds 1..5 and 2..6 are satisfied, and no @uniqueItems exists for the boundary validator to refuse on).
5. GET /workspaces/{id} — observe workspace.vpcConfiguration reporting the duplicated securityGroupIds and subnetIds back.
6. POST /workspaces with the same vpcConfiguration in the create body — observe 202 and the same duplicated lists on the created workspace.
7. Contrast with PUT /workspaces/{id} {"accountAccessType":"ORGANIZATION"} on a workspace with no organizational units, which IS refused 400 ValidationException by update_workspace.rs:296-318 for the same class of prose-only rule.
