Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__cloudwatch__sns__sqs.cdk-deploy-alarm-sns-sqs-ok-transition-without-ok-actions-delivers-nothing
Issue-Key: cloudformation__cloudwatch__sns__sqs.cdk-deploy-alarm-sns-sqs-ok-transition-without-ok-actions-delivers-nothing|_bootstrap#10|AssertionError|assert done.returncode == 0, (
Issue-Commit: 924dddfe500aa4fb301aaa82b46af607b8c570fe

# CDK-deployed alarm check is blocked: the AWS::IAM::Role handler's managed-policy attach refuses arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess with 404 NoSuchEntity, so `cdk bootstrap` can never create DeploymentActionRole

> _Note: this issue was identified against the code base at commit `924dddfe500aa4fb301aaa82b46af607b8c570fe`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
AttachRolePolicy

## Description
One net-new root cause, grounded in the failing check under the suite's `### cloudformation__cloudwatch__sns__sqs` heading. (The refusal is produced by IAM, reached through CloudFormation's `AWS::IAM::Role` resource handler while it attaches `ManagedPolicyArns`; the suite attributes the check to `cloudformation__cloudwatch__sns__sqs`, so the issue carries that service token, while the component to fix lives in the IAM crate's AWS-managed-policy catalog. It is filed separately from the identically-caused `cloudformation__sns__sqs` issue because an issue carries one service token.)

Cause 1 of 1: the CDK bootstrap stack cannot be created because attaching the published AWS-managed policy `arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess` to the bootstrap stack's `DeploymentActionRole` is refused with HTTP 404 / `NoSuchEntity`. `cdk bootstrap` therefore exits 1 and the check aborts in setup, never reaching its CloudWatch alarm-action assertions (OK transition delivering nothing, ALARM transition delivering an envelope naming the alarm).

AWS: Smithy (iam) `AttachRolePolicy` takes `RoleName` (required, roleNameType, @length 1-64, pattern `^[\w+=,.@-]+$`) and `PolicyArn` (required, arnType, @length 20-2048) and returns an empty output with HTTP 200 when the ARN names an existing, attachable policy. Its modeled errors are `InvalidInputException` (400/InvalidInput), `LimitExceededException` (409/LimitExceeded), `NoSuchEntityException` (404/NoSuchEntity), `PolicyNotAttachableException` (400/PolicyNotAttachable), `UnmodifiableEntityException` (400/UnmodifiableEntity) and `ServiceFailureException` (500/ServiceFailure). `NoSuchEntity` — message `Policy <PolicyArn> does not exist or is not attachable.`, fixed text `Policy ` ... ` does not exist or is not attachable.` with the request's `PolicyArn` as the only variable part — is reserved for an ARN that resolves to NO policy. `AWSCloudFormationReadOnlyAccess` IS published by AWS in the `aws` namespace at the root path, so in AWS this attach returns 200 and the bootstrap stack reaches CREATE_COMPLETE. Within CloudFormation a successful `AWS::IAM::Role` create reports CREATE_COMPLETE rather than a NotFound handler failure; recorded behavior for the CFN wrapper otherwise.

Emulator: the attach answers HTTP 404, error code `NoSuchEntity`, message `Policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist or is not attachable.` — the emulator's AWS-managed-policy catalog has no such entry and the handler treats catalog-absence as entity-absence. CloudFormation surfaces it on the role resource as `Resource handler returned message: "Policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist or is not attachable. (Service: Iam, Status Code: 404, Request ID: <per-run>)" ... HandlerErrorCode: NotFound`, and the CDK CLI reports `deploymentErrorCode: 'IAMRole:NotFound'`.

Why: no CDK-based deployment can be bootstrapped against the emulator, and more generally any template that attaches an AWS-managed policy by ARN fails. The refusal also misleads: a real, attachable AWS-published ARN is reported as nonexistent, so correct client code fails with an error that reads as if the ARN were a typo.

Fix: the IAM AWS-managed-policy catalog the attach path resolves against, and the `AttachRolePolicy`/`AttachGroupPolicy`/`AttachUserPolicy` handlers that consult it — the catalog must contain the published `aws`-namespace policies (including `AWSCloudFormationReadOnlyAccess` at the root path), and the handlers must not report a policy present in the `aws` namespace as `NoSuchEntity`. CloudFormation's `AWS::IAM::Role` `ManagedPolicyArns` path is only the caller.

Related but NOT covering this: open issue 20261130T114614Z-codecommit-approval-state-checks-are-blocked-iam-attachrolepolicy.md reports the same catalog gap for `AWSCodeCommitPowerUser` via a direct AttachRolePolicy call and carries only codecommit replay keys; open issue 20261127T173710Z-iam-five-refusals-the-control-plane-never-performs.md reports the mirror defect (unknown managed PolicyArns accepted with 200); open issue 20261115T003554Z-cloudformation-ec2-ecr-iam-lambda-logs-s-iam-simulateprincipalpolicy-answers-501-notimplemented-for-an-aws.md reports the same gap on SimulatePrincipalPolicy. None carries this check's replay key.

Traces: cloudformation__cloudwatch__sns__sqs.cdk-deploy-alarm-sns-sqs-ok-transition-without-ok-actions-delivers-nothing.

## Evidence
From one replay of the behavioral suite.

[mismatch] cloudformation__cloudwatch__sns__sqs.cdk-deploy-alarm-sns-sqs-ok-transition-without-ok-actions-delivers-nothing
  File "check_cloudformation__cloudwatch__sns__sqs_cdk_deploy_alarm_sns_sqs_ok_transition_without_ok_actions_delivers_nothing.py", line 58, in run
    _bootstrap(ctx, qualifier, toolkit_stack)
  File "...", line 298, in _bootstrap
    assert done.returncode == 0
  AssertionError: `cdk bootstrap` exited 1; output tail "... deploymentErrorCode: 'IAMRole:NotFound' } Resource updates failed: sim2real-cdktk-<per-run>/DeploymentActionRole (AWS::IAM::Role DeploymentActionRole) Resource handler returned message: \"Policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist or is not attachable. (Service: Iam, Status Code: 404, Request ID: <per-run>) (SDK Attempt Count: 1)\" (RequestToken: <per-run>, HandlerErrorCode: NotFound)"

Expected (AWS): `iam:AttachRolePolicy(RoleName=<bootstrap DeploymentActionRole>, PolicyArn='arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess')` returns HTTP 200 with an empty body; the `AWS::IAM::Role` resource reaches CREATE_COMPLETE and `cdk bootstrap` exits 0, after which the check's alarm stack deploys.

Actual (emulator): HTTP 404, error code `NoSuchEntity`, message `Policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist or is not attachable.` — fixed text `Policy ` + ` does not exist or is not attachable.`, single variable part the request's PolicyArn; wrapped by CFN with `HandlerErrorCode: NotFound`. Toolkit-stack name, request id and request token are per-run values and are not requirements.

## Steps to Reproduce
1. Point the AWS CDK CLI at the emulator endpoint.
2. Run `cdk bootstrap --qualifier <q> --toolkit-stack-name <name>` (equivalently, create any stack with an `AWS::IAM::Role` whose `ManagedPolicyArns` lists `arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess`).
   Expected: the role resource reaches CREATE_COMPLETE, bootstrap exits 0.
   Observed: the role resource fails with HandlerErrorCode NotFound and message `Policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist or is not attachable. (Service: Iam, Status Code: 404 ...)`; bootstrap exits 1 with deploymentErrorCode `IAMRole:NotFound`.
3. Minimal reproduction without CDK: `iam.CreateRole(RoleName='r-<unique>', AssumeRolePolicyDocument=<any valid trust policy>)` then `iam.AttachRolePolicy(RoleName='r-<unique>', PolicyArn='arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess')`. Expected 200 + empty output; observed 404 NoSuchEntity.
4. Equivalently, replay cloudformation__cloudwatch__sns__sqs.cdk-deploy-alarm-sns-sqs-ok-transition-without-ok-actions-delivers-nothing: it aborts in `_bootstrap` and never reaches `SetAlarmState`/delivery assertions.
