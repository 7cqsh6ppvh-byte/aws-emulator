Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__lambda__ssm.cdk-custom-resource-onevent-raise-create-failed-rolls-back-cleanly cloudformation__lambda__ssm.cdk-custom-resource-lifecycle-wires-response-field-and-rejects-conflict
Issue-Key: cloudformation__lambda__ssm.cdk-custom-resource-onevent-raise-create-failed-rolls-back-cleanly|_bootstrap#14|AssertionError|assert r.returncode == 0, (
Issue-Key: cloudformation__lambda__ssm.cdk-custom-resource-lifecycle-wires-response-field-and-rejects-conflict|_teardown#18|AssertionError|raise AssertionError("teardown left residue: " + "; ".join(errors))
Issue-Commit: 1a9ff27f41ce31e6501df9f2c634905f51cd2986

# cloudformation__lambda__ssm: 2 causes — `cdk bootstrap` cannot complete because IAM has no AWSCloudFormationReadOnlyAccess managed policy, and deleting the toolkit stack leaves its bootstrap deploy-role behind

> _Note: this issue was identified against the code base at commit `1a9ff27f41ce31e6501df9f2c634905f51cd2986`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
AttachRolePolicy

## Description
Two net-new root causes on the CDK custom-resource checks of this service group.

Cause 1 of 2: the AWS-managed policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist in the emulator's IAM managed-policy catalog, so every `cdk bootstrap` fails at the toolkit stack's DeploymentActionRole.
AWS: IAM publishes AWSCloudFormationReadOnlyAccess as an AWS-managed policy at the fixed ARN arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess; it exists in every commercial account and is attachable. Smithy com.amazonaws.iam AttachRolePolicy(RoleName required, PolicyArn required) answers 200 with an empty body for an attachable policy and raises NoSuchEntityException (httpError 404, "The request was rejected because it referenced a resource entity that does not exist") only for an ARN that names no policy. The modern CDK bootstrap template lists that ARN in the ManagedPolicyArns of its DeploymentActionRole, so AWS::IAM::Role DeploymentActionRole creates and the toolkit stack reaches CREATE_COMPLETE.
Emulator: AttachRolePolicy answers 404 NoSuchEntity for that ARN. The AWS::IAM::Role resource provider therefore fails the resource with HandlerErrorCode NotFound and the message `Policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist or is not attachable. (Service: Iam, Status Code: 404, Request ID: <request id>)`, the bootstrap stack rolls back with deploymentErrorCode 'IAMRole:NotFound', and `cdk bootstrap` exits 1. In that message `Policy <policy arn> does not exist or is not attachable.` is the fixed text with the ARN taken from the request; the Service/Status Code/Request ID parenthetical is the SDK's, and the request id is a per-run value.
Why: no CDK app can be deployed at all. Every check in this group stops at its first `cdk bootstrap`, and any client following AWS's documented bootstrap procedure gets a stack that rolls back with an error blaming a policy ARN that really does exist in AWS.
Fix: the iam crate's AWS-managed-policy catalog — the data AttachRolePolicy/AttachUserPolicy/GetPolicy resolve `aws`-managed policy ARNs against — must carry AWSCloudFormationReadOnlyAccess so the attach succeeds. Open issue 20261130T123411Z-cloudformation-iam-2-causes-the-aws-managed-policy.md records this same missing-policy root cause and owns the checks it names; it does not carry this service group's checks.
Traces: cloudformation__lambda__ssm.cdk-custom-resource-onevent-raise-create-failed-rolls-back-cleanly.

Cause 2 of 2: deleting the CDK toolkit stack reports success but does not delete the AWS::IAM::Role resources it created — the bootstrap deploy-role survives the stack.
AWS: Smithy com.amazonaws.cloudformation DeleteStack deletes the stack and every resource in it whose DeletionPolicy is the default Delete; the CDK toolkit template's deploy role (logical DeploymentActionRole, physical name cdk-<qualifier>-deploy-role-<account>-<region>) carries no retention policy, so once the stack is gone iam.GetRole/ListRoles for that role name raises NoSuchEntityException and `cdk bootstrap`'s resources leave no residue.
Emulator: after the toolkit stack is deleted, the role named cdk-<qualifier>-deploy-role-<account>-<region> is still listed by IAM for the whole 420 s teardown budget. Observed: `teardown left residue: bootstrap remnants still present after 420.0s: ["bootstrap roles ['cdk-<qualifier>-deploy-role-<account>-<region>']"]` (the qualifier/account/region in the name are per-run values; the requirement is that no role the deleted stack created remains).
Why: a client that tears a bootstrap down and re-bootstraps under the same qualifier hits EntityAlreadyExists on the leftover role, and stale deploy roles accumulate as live privileged principals the account owner believes were removed with the stack.
Fix: the cloudformation stack-delete path for the AWS::IAM::Role resource provider — the delete of a stack resource must issue the owning service's delete (iam.DeleteRole, after detaching its managed policies and deleting its inline policies) rather than only dropping the resource from stack state.
Traces: cloudformation__lambda__ssm.cdk-custom-resource-lifecycle-wires-response-field-and-rejects-conflict.

## Evidence
Cause 1 — Expected (AWS): `cdk bootstrap` exits 0 and the toolkit stack reaches CREATE_COMPLETE, because iam.AttachRolePolicy(RoleName=<DeploymentActionRole>, PolicyArn='arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess') answers 200.
Actual (emulator): `[mismatch] cloudformation__lambda__ssm.cdk-custom-resource-onevent-raise-create-failed-rolls-back-cleanly — AssertionError: `cdk bootstrap` for qualifier '<q>' exited 1: ... deploymentErrorCode: 'IAMRole:NotFound' ... Resource updates failed: <toolkit stack>/DeploymentActionRole (AWS::IAM::Role DeploymentActionRole) Resource handler returned message: "Policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist or is not attachable. (Service: Iam, Status Code: 404, Request ID: <id>)" (RequestToken: <token>, HandlerErrorCode: NotFound)`.

Cause 2 — Expected (AWS): once the toolkit stack is deleted, IAM reports no role named cdk-<qualifier>-deploy-role-<account>-<region>.
Actual (emulator): `[mismatch] cloudformation__lambda__ssm.cdk-custom-resource-lifecycle-wires-response-field-and-rejects-conflict — File "...", line 467, in _teardown / AssertionError: teardown left residue: bootstrap remnants still present after 420.0s: ["bootstrap roles ['cdk-qb83e4f840-deploy-role-000000000000-us-west-2']"]`. In that run `cdk bootstrap` and the two stack deploys all succeeded, so the only divergence is that the stack delete did not remove the IAM role.

## Steps to Reproduce
Cause 1:
1. In a scratch dir, stage any CDK v2 app and run `cdk bootstrap --qualifier <q> --toolkit-stack-name <stack> --ci --no-version-reporting --no-notices aws://<account>/<region>`.
2. Observe exit code 1 and the DeploymentActionRole failure above. Equivalently, call iam.AttachRolePolicy(RoleName=<any role>, PolicyArn='arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess') directly — observed 404 NoSuchEntity; expected 200.

Cause 2:
1. `cdk bootstrap` a toolkit stack under qualifier <q> (with cause 1 fixed, or by creating the equivalent AWS::IAM::Role through a CloudFormation template).
2. cloudformation.DeleteStack(StackName=<toolkit stack>) and poll DescribeStacks until the stack is gone.
3. iam.GetRole(RoleName='cdk-<q>-deploy-role-<account>-<region>') — observed: the role is still returned; expected: NoSuchEntityException.
