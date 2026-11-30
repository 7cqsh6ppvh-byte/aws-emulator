Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__sns__sqs.deploy-cdk-sns-topic-sqs-subscription-queue-policy-gates-delivery
Issue-Key: cloudformation__sns__sqs.deploy-cdk-sns-topic-sqs-subscription-queue-policy-gates-delivery|_bootstrap#14|AssertionError|assert r.returncode == 0, (
Issue-Commit: 924dddfe500aa4fb301aaa82b46af607b8c570fe

# CDK-deploy checks are blocked: the AWS::IAM::Role handler's managed-policy attach refuses arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess with 404 NoSuchEntity, so `cdk bootstrap` can never create DeploymentActionRole

> _Note: this issue was identified against the code base at commit `924dddfe500aa4fb301aaa82b46af607b8c570fe`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
AttachRolePolicy

## Description
One net-new root cause, grounded in the failing check under the suite's `### cloudformation__sns__sqs` heading. (The refusal is produced by IAM, reached through CloudFormation's `AWS::IAM::Role` resource handler while it attaches `ManagedPolicyArns`; the suite attributes the check to `cloudformation__sns__sqs`, so the issue carries that service token, while the component to fix lives in the IAM crate's AWS-managed-policy catalog.)

Cause 1 of 1: the CDK bootstrap stack cannot be created because attaching the published AWS-managed policy `arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess` to the bootstrap stack's `DeploymentActionRole` is refused with HTTP 404 / `NoSuchEntity`. `cdk bootstrap` therefore exits 1 and every check that deploys through the CDK toolkit aborts in its setup, before it reaches a single CloudFormation/SNS/SQS assertion.

AWS: Smithy (iam) `AttachRolePolicy` takes `RoleName` (required, roleNameType, @length 1-64, pattern `^[\w+=,.@-]+$`) and `PolicyArn` (required, arnType, @length 20-2048) and returns an empty output with HTTP 200 when the ARN names an existing, attachable policy. Its modeled errors are `InvalidInputException` (400/InvalidInput), `LimitExceededException` (409/LimitExceeded), `NoSuchEntityException` (404/NoSuchEntity), `PolicyNotAttachableException` (400/PolicyNotAttachable), `UnmodifiableEntityException` (400/UnmodifiableEntity) and `ServiceFailureException` (500/ServiceFailure). `NoSuchEntity` — message `Policy <PolicyArn> does not exist or is not attachable.`, whose fixed text is `Policy ` ... ` does not exist or is not attachable.` with the request's `PolicyArn` as the only variable part — is reserved for an ARN that resolves to NO policy. `AWSCloudFormationReadOnlyAccess` IS a policy AWS publishes in the `aws` namespace at the root path (`arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess`, no `/service-role/` segment), so in AWS this attach succeeds with 200, the role is created, and the bootstrap stack reaches CREATE_COMPLETE. Within CloudFormation, a successful `AWS::IAM::Role` create reports the role resource CREATE_COMPLETE rather than a NotFound handler failure; recorded behavior for the CFN wrapper otherwise.

Emulator: the attach answers HTTP 404, error code `NoSuchEntity`, message `Policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist or is not attachable.` — i.e. the emulator's catalog of AWS-managed policies does not contain this entry and the handler treats catalog-absence as entity-absence. CloudFormation surfaces it as a resource failure on the role: `Resource handler returned message: "Policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist or is not attachable. (Service: Iam, Status Code: 404, Request ID: <per-run>)" ... HandlerErrorCode: NotFound`, with the CDK CLI reporting `deploymentErrorCode: 'IAMRole:NotFound'` and `Resource updates failed: <toolkit-stack>/DeploymentActionRole (AWS::IAM::Role DeploymentActionRole)`. The toolkit stack name, request id and request token in that text are per-run values, not part of the requirement; the PolicyArn is fixed by the CDK bootstrap template.

Why: a client cannot stand up the CDK bootstrap stack at all, so no CDK-based deployment works against the emulator — and the refusal misleads in the worst direction, reporting a real, attachable AWS-published ARN as nonexistent, so correct client code (CDK bootstrap templates, Terraform, and any CloudFormation template using `ManagedPolicyArns`) fails with an error that reads as if the caller's ARN were a typo. Any template or script that attaches an AWS-managed policy by ARN is affected, not just CDK.

Fix: the IAM AWS-managed-policy catalog the attach path resolves against, and the `AttachRolePolicy`/`AttachGroupPolicy`/`AttachUserPolicy` handlers that consult it — the catalog must contain the published `aws`-namespace policies (including `AWSCloudFormationReadOnlyAccess` at the root path), and the handlers must not report a policy that exists in the `aws` namespace as `NoSuchEntity`. The CloudFormation `AWS::IAM::Role` handler's `ManagedPolicyArns` path is the caller and needs no change beyond ceasing to fail once IAM answers 200.

Related but NOT covering this: open issue 20261130T114614Z-codecommit-approval-state-checks-are-blocked-iam-attachrolepolicy.md reports the same catalog gap for `AWSCodeCommitPowerUser` reached by a direct `AttachRolePolicy` call (its replay keys are codecommit checks only); open issue 20261127T173710Z-iam-five-refusals-the-control-plane-never-performs.md reports the mirror defect (unknown managed PolicyArns accepted with 200); open issue 20261115T003554Z-cloudformation-ec2-ecr-iam-lambda-logs-s-iam-simulateprincipalpolicy-answers-501-notimplemented-for-an-aws.md reports the same catalog gap on SimulatePrincipalPolicy. None of them carries this check's replay key or names `AWSCloudFormationReadOnlyAccess` or the CloudFormation role-handler path.

Traces: cloudformation__sns__sqs.deploy-cdk-sns-topic-sqs-subscription-queue-policy-gates-delivery.

## Evidence
From one replay of the behavioral suite.

[mismatch] cloudformation__sns__sqs.deploy-cdk-sns-topic-sqs-subscription-queue-policy-gates-delivery
  File "check_cloudformation__sns__sqs_deploy_cdk_sns_topic_sqs_subscription_queue_policy_gates_delivery.py", line 61, in run
    _bootstrap(ctx, qualifier, toolkit)
  File "...", line 295, in _bootstrap
    assert r.returncode == 0
  AssertionError: cdk bootstrap failed rc=1: "... deploymentErrorCode: 'IAMRole:NotFound' } Resource updates failed: sim2real-cdktk-<per-run>/DeploymentActionRole (AWS::IAM::Role DeploymentActionRole) Resource handler returned message: \"Policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist or is not attachable. (Service: Iam, Status Code: 404, Request ID: <per-run>) (SDK Attempt Count: 1)\" (RequestToken: <per-run>, HandlerErrorCode: NotFound)"

Expected (AWS): `iam:AttachRolePolicy(RoleName=<bootstrap DeploymentActionRole>, PolicyArn='arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess')` returns HTTP 200 with an empty body and the policy then appears in ListAttachedRolePolicies; the `AWS::IAM::Role` resource reaches CREATE_COMPLETE and `cdk bootstrap` exits 0.

Actual (emulator): HTTP 404, error code `NoSuchEntity`, message `Policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist or is not attachable.` The message's fixed text is `Policy ` + ` does not exist or is not attachable.`; its single variable part is the request's PolicyArn. The CFN wrapper adds `HandlerErrorCode: NotFound`. Toolkit-stack name, request id, request token and SDK attempt count are per-run values and are not requirements.

## Steps to Reproduce
1. Point the AWS CDK CLI at the emulator endpoint.
2. Run `cdk bootstrap --qualifier <q> --toolkit-stack-name <name>` (equivalently, create any stack containing an `AWS::IAM::Role` whose `ManagedPolicyArns` lists `arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess`).
   Expected: the role resource reaches CREATE_COMPLETE and the bootstrap stack reaches CREATE_COMPLETE (exit 0).
   Observed: the role resource fails with HandlerErrorCode NotFound and the message `Policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist or is not attachable. (Service: Iam, Status Code: 404 ...)`; `cdk bootstrap` exits 1 with deploymentErrorCode `IAMRole:NotFound`.
3. Minimal reproduction without CDK: `iam.CreateRole(RoleName='r-<unique>', AssumeRolePolicyDocument=<any valid trust policy>)` then `iam.AttachRolePolicy(RoleName='r-<unique>', PolicyArn='arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess')`. Expected 200 + empty output; observed 404 NoSuchEntity.
4. Equivalently, replay cloudformation__sns__sqs.deploy-cdk-sns-topic-sqs-subscription-queue-policy-gates-delivery: it aborts in `_bootstrap` and never reaches its topic/queue-policy delivery assertions.
