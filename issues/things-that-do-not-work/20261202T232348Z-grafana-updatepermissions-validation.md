Issue-Severity: MEDIUM
Issue-Gap-Class: validation
Issue-Commit: 2e5e0337327437fa953f502747073e9b33c173b5

# UpdatePermissions stores any SsoId, ignoring the pattern User$id documents, where the crate hand-enforces every other prose-documented constraint

_Filed: 2026-12-02T23:23:48Z_
_Operation: UpdatePermissions | Class: validation_

> _Note: this issue was identified against the code base at commit `2e5e0337327437fa953f502747073e9b33c173b5`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`UpdatePermissions` writes the identity of every `UpdateInstruction$users` entry into the workspace's permission map verbatim, with no check on `User$id`. The Smithy model documents a pattern for that member in prose, and the target shape `SsoId` carries NO `@pattern` trait (only `@length(min: 1, max: 47)`) — so the request-boundary validator cannot refuse an id outside it, and nothing in the handler does either. The result is that a request naming an identity like `platform-oncall` is accepted with HTTP 200 and an empty `errors` list, the record is persisted, and `ListPermissions` then reports it as a `PermissionEntry$user` whose `id` can never have come from IAM Identity Center.

This is also inconsistent with how this crate treats every OTHER constraint the model states in prose rather than as a trait: `CreateWorkspaceApiKey` hand-enforces the documented `keyRole` value set precisely because the member is unconstrained on the wire, `CreateWorkspace`/`UpdateWorkspace` hand-enforce the documented `accountAccessType`/`permissionType` cross-member rules, `TagResource`/`CreateWorkspace` hand-enforce the `TagKey`/`TagValue` bounds the validator does not walk, and `UpdateWorkspaceConfiguration`/`CreateWorkspace` hand-enforce `@mediaType("application/json")` on `configuration`. `UpdatePermissions` is the one writer of a caller-supplied identifier that runs no such check, and it already has the modelled `ValidationException` (with `reason` and `fieldList`) to report it with.

## Evidence

Smithy, the sentence that states the constraint — `smithy_query(query="shape", shape="User")`:
  "id": {"target": "SsoId", "required": true, "length": {"min": 1, "max": 47}, "doc": "<p>The ID of the user or group.</p> <p>Pattern: <code>^([0-9a-fA-F]{10}-|)[A-Fa-f0-9]{8}-[A-Fa-f0-9]{4}-[A-Fa-f0-9]{4}-[A-Fa-f0-9]{4}-[A-Fa-f0-9]{12}$</code> </p>"}

And the target shape carries no such trait, so the framework cannot enforce it — `smithy_query(query="shape", shape="SsoId")`:
  {"shape_id": "com.amazonaws.grafana#SsoId", "type": "string", "length": {"min": 1, "max": 47}}

The handler applies every instruction with no check on the id — services/service-com-amazonaws-grafana-awsgrafanacontrolplane/src/ops/update_permissions.rs:190-193:
        let mut updated = workspace.permissions.clone();
        for instruction in &input.update_instruction_batch {
            crate::state::apply_instruction(&mut updated, instruction);
        }

and the identity is keyed verbatim — services/service-com-amazonaws-grafana-awsgrafanacontrolplane/src/state/permissions.rs:221-231:
    for user in &instruction.users {
        let holder = PermissionHolder::of(user);
        ...
        } else if instruction.action == ADD_ACTION {
            permissions.insert(holder, instruction.role.clone());
        }

The sibling rule this one skips — services/service-com-amazonaws-grafana-awsgrafanacontrolplane/src/ops/create_workspace_api_key.rs:195-198:
        // `keyRole` is modelled as a bare `String`, so the boundary validator admits
        // any value: the documented set ("Valid values: ADMIN|EDITOR|VIEWER", the same
        // three this service's `Role` shape declares) is enforced here instead.
        if !crate::state::API_KEY_ROLES.contains(&input.key_role.as_str()) {

Test coverage: services/service-com-amazonaws-grafana-awsgrafanacontrolplane/tests/all/state_roundtrip/permissions.rs:292 pins the current behaviour with a row deliberately spanning "a non-UUID label":
        ("a user whose id is a label, EDITOR", SSO_USER, "platform-oncall", "EDITOR"),
that row's premise is exactly what the `User$id` doc sentence above contradicts, so the fix moves it to the refusal side. services/service-com-amazonaws-grafana-awsgrafanacontrolplane/tests/all/request_body_refusals.rs:54 shows the crate currently reads SsoId as length-only: "`ListPermissions$userId` / `$groupId` target `SsoId`: `@length(min: 1, max: 47)`."

## Steps to Reproduce

1. Create a workspace: POST /workspaces with {"accountAccessType":"CURRENT_ACCOUNT","permissionType":"CUSTOMER_MANAGED","authenticationProviders":["AWS_SSO"]}, and note the workspace id.
2. Wait out LIFECYCLE_TRANSITION so the workspace is ACTIVE.
3. PATCH /workspaces/{workspaceId}/permissions with {"updateInstructionBatch":[{"action":"ADD","role":"ADMIN","users":[{"id":"platform-oncall","type":"SSO_USER"}]}]}.
4. Observe HTTP 200 with {"errors":[]} — the id is accepted although it does not satisfy the pattern User$id documents (^([0-9a-fA-F]{10}-|)[A-Fa-f0-9]{8}-...-[A-Fa-f0-9]{12}$).
5. GET /workspaces/{workspaceId}/permissions and observe the stored entry reported back with "id":"platform-oncall".
6. Compare with POST /workspaces/{workspaceId}/apikeys carrying {"keyName":"k","keyRole":"OWNER","secondsToLive":60}: that handler refuses the equally prose-documented-only value set with a modelled ValidationException naming the member.
