Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: grafana.deploy-workspace-via-cloudformation-persists-update
Issue-Shape-Id: com.amazonaws.grafana#AWSGrafanaControlPlane
Issue-Key: grafana.deploy-workspace-via-cloudformation-persists-update|_error#16|AssertionError|raise AssertionError(
Issue-Commit: 5e57c963dc704293af77ea4f3d694769fe561b3c

# A deleted CloudFormation stack reports DELETE_COMPLETE while its AWS::Grafana::Workspace is still DELETING, so the workspace is still describable after its owning stack is gone

> _Note: this issue was identified against the code base at commit `5e57c963dc704293af77ea4f3d694769fe561b3c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DeleteWorkspace

## Description
Cause 1 of 1: CloudFormation does not hold a stack deletion open on the ASYNCHRONOUS Amazon Managed Grafana workspace delete, so DeleteStack reaches DELETE_COMPLETE while the workspace it provisioned is still in DELETING and still answers DescribeWorkspace/UpdateWorkspace with 200. Failing check id: grafana.deploy-workspace-via-cloudformation-persists-update.

AWS: Smithy (services/service-com-amazonaws-grafana-awsgrafanacontrolplane/smithy-model/com-amazonaws-grafana-awsgrafanacontrolplane.json): DeleteWorkspace is DELETE /workspaces/{workspaceId} with success status 202 and returns the workspace record — i.e. the deletion is ACCEPTED, not finished, and the workspace is reported in a transient deleting status first. DescribeWorkspace is GET /workspaces/{workspaceId}, 200, and models ResourceNotFoundException (HTTP 404, "The request references a resource that does not exist"); UpdateWorkspace (PUT, 202) models the same error. CloudFormation's own contract is that a stack in DELETE_COMPLETE has had every one of its resources deleted in the owning service — a resource is only moved to DELETE_COMPLETE once the owning service no longer holds it. So once the stack that declared an AWS::Grafana::Workspace reports DELETE_COMPLETE, the workspace id names nothing: DescribeWorkspace answers 404 ResourceNotFoundException and UpdateWorkspace on that id answers the same. Message requirement for that refusal, as this emulator itself already words it (fixed text) with the variable parts taken from the request and the emulator's identity: code ResourceNotFoundException, message "Workspace with id=<workspaceId from the request path> of account=<the emulator's account id> does not exist." — the id and the account are per-request/per-environment values filling that template, not literals.

Emulator: the check deploys an AWS::Grafana::Workspace stack, waits for CREATE_COMPLETE, applies a direct UpdateWorkspace, then deletes the stack and waits until DescribeStacks reports the stack DELETE_COMPLETE (or ValidationError for a stack that no longer resolves). Immediately after that, DescribeWorkspace on the stack's PhysicalResourceId still returns HTTP 200 with the full workspace record, carrying 'status': 'DELETING' and a 'modified' timestamp equal to the instant the stack's teardown called DeleteWorkspace. No error is raised at all, so the workspace outlives its own owning stack's completed deletion.

Why: a client that tears a stack down and then treats DELETE_COMPLETE as "the resource is gone" is wrong on this emulator. Deleting the stack and re-creating a workspace, asserting the workspace is gone, or deleting a dependency of the workspace all see a live, mutable record CloudFormation has already reported deleted; worse, a mutation on the id (UpdateWorkspace) is still accepted against a record the stack says no longer exists, so a caller can keep writing to a resource nothing owns any more. Stack teardown in this emulator is therefore not a reliable barrier for the Grafana workspace type.

Fix: the CloudFormation provisioner's per-type lifecycle-progress dispatch — the Provisioner::removal arm set — carries no entry for the Grafana workspace type, so it falls through to the "nothing to wait for" default and the stack operation is settled the moment DeleteWorkspace's 202 is answered. It needs the same treatment the other asynchronously-deleted types already get (the Firehose delivery stream, the Kinesis stream, the Bedrock knowledge base, the Client VPN endpoint): a removal arm that reads the workspace back from Amazon Managed Grafana and reports it still present while that service answers it, and gone only once DescribeWorkspace refuses with ResourceNotFoundException, so the resource (and the stack) is not reported DELETE_COMPLETE until the workspace record is really released. Note for the fixer, NOT itself grounded in a failing assertion: the mirror arm in the same dispatch (Provisioner::readiness) likewise has no Grafana entry, while CreateWorkspace is equally asynchronous (202, workspace reported CREATING) — the check tolerated that only because it polls DescribeWorkspace for ACTIVE after the stack completes.

None of the ten open grafana issues covers this: they concern tag writes, UpdatePermissions, TagResource authorization, service-account tokens, ValidationException bodies, CreateWorkspace/UpdateWorkspace field rules and a maintainability duplication — none the CloudFormation deletion ordering.

Traces: grafana.deploy-workspace-via-cloudformation-persists-update. Code: the delete arm is dispatched at services/service-com-amazonaws-cloudformation-cloudformation/src/state/provisioner.rs:3010 (Self::GrafanaWorkspace => delete_workspace(...)); the removal dispatch is services/service-com-amazonaws-cloudformation-cloudformation/src/state/provisioner/lifecycle_progress.rs:841-1159 with its catch-all at line 1158 and no Grafana arm; the accepted-but-unfinished delete is services/service-com-amazonaws-grafana-awsgrafanacontrolplane/src/ops/delete_workspace.rs:191-209 (status set to DELETING with a pending Removal owed to the clock); the refusal wording a settled removal must then produce is services/service-com-amazonaws-grafana-awsgrafanacontrolplane/src/state.rs:1625-1634.

## Evidence
Check grafana.deploy-workspace-via-cloudformation-persists-update, after DeleteStack has been waited to DELETE_COMPLETE.

Expected (AWS): DescribeWorkspace(workspaceId=<stack's PhysicalResourceId>) is REFUSED — HTTP 404, Error.Code 'ResourceNotFoundException', Error.Message 'Workspace with id=<that workspaceId> of account=<account> does not exist.'

Actual (emulator): HTTP 200 with the workspace record, no error:
  {'ResponseMetadata': {'HTTPStatusCode': 200, ...}, 'workspace': {'id': 'g-0000000001', 'status': 'DELETING', 'description': 'behav-direct-update', 'accountAccessType': 'CURRENT_ACCOUNT', 'permissionType': 'SERVICE_MANAGED', 'grafanaVersion': '13.2', 'created': <create instant>, 'modified': <the instant the stack teardown called DeleteWorkspace>, ...}}
(the id, timestamps, endpoint, name and role ARN above are per-run values; the requirement is the 404/ResourceNotFoundException, not those values.)

The harness raises: AssertionError: expected the call to be rejected, but it SUCCEEDED and returned {...'status': 'DELETING'...} — raised from the _error() helper, i.e. the emulator accepted a call AWS refuses.

## Steps to Reproduce
1. Create an IAM role for grafana.amazonaws.com (CreateRole).
2. CreateStack with a template declaring one resource GrafanaWorkspace of type AWS::Grafana::Workspace (AccountAccessType=CURRENT_ACCOUNT, AuthenticationProviders=[SAML], PermissionType=SERVICE_MANAGED, RoleArn=<that role>, Name=<unique>, Description=<any>) and an output WorkspaceId = {"Ref": "GrafanaWorkspace"}.
3. Poll DescribeStacks until StackStatus=CREATE_COMPLETE and read the WorkspaceId output; poll DescribeWorkspace until status=ACTIVE.
4. UpdateWorkspace(workspaceId, workspaceDescription=<new>) and poll back to ACTIVE.
5. DeleteStack(StackName) and poll DescribeStacks until StackStatus=DELETE_COMPLETE (or until the stack no longer resolves).
6. Immediately call DescribeWorkspace(workspaceId=<that id>). AWS: 404 ResourceNotFoundException. Emulator: HTTP 200 with the workspace still present and status 'DELETING'. Calling UpdateWorkspace on the same id instead of DescribeWorkspace shows the same gap — the id is still writable after its owning stack reported its deletion complete.
