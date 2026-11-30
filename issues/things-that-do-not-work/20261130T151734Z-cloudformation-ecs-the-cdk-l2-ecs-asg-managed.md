Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__ecs.cdk-l2-ecs-asg-capacity-provider-managed-scaling-reaches-the-ecs-api
Issue-Key: cloudformation__ecs.cdk-l2-ecs-asg-capacity-provider-managed-scaling-reaches-the-ecs-api|_bootstrap#17|AssertionError|assert r.returncode == 0, (
Issue-Commit: 531393fa30459a8cf0b72b683672ad2ef1bf97ef

# cloudformation__ecs: the CDK L2 ECS/ASG managed-scaling check can never be bootstrapped — IAM AttachRolePolicy answers 404 NoSuchEntity for the published AWS-managed policy AWSCloudFormationReadOnlyAccess (1 cause)

> _Note: this issue was identified against the code base at commit `531393fa30459a8cf0b72b683672ad2ef1bf97ef`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
AttachRolePolicy

## Description
ONE net-new root cause. It must be closed before this issue is submitted.

Scope note on the service token: the failing check is listed by the suite under the heading `cloudformation__ecs`, so that heading is this issue's service token even though the defective component is IAM's AWS-managed-policy catalog, reached here through CloudFormation's AWS::IAM::Role handler.

Relation to already-open issues: open issues 20261028T235427Z-cloudformation-ecs-the-cdk-l2-ecs-asg-capacity.md (the same check never settling after deploy) and 20261106T070552Z-cloudformation-ecs-the-cdk-l2-ecs-asg-capacity-d82e65.md (the same check failing at asset publication with s3:ListBucket denied) describe LATER stages of this check; it now fails EARLIER, in `cdk bootstrap`, for the managed-policy reason below, and the suite reports it neither ALREADY FILED nor OWNED by either. Open issues 20261130T123411Z-cloudformation-iam-2-causes-the-aws-managed-policy.md (cause 1), 20261130T131047Z-cloudformation-customer-profiles-ecs-iot-iam-attachrolepolicy-answers-404-nosuchentity-for-the-published.md and the two 20261130T132308Z CDK-deploy issues describe the SAME catalog gap for other checks but do not carry this check's replay key.

=== Cause 1 of 1: the IAM AWS-managed-policy catalog has no entry for arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess, and the attach path reports catalog-absence as entity-absence, so `cdk bootstrap` exits 1 at DeploymentActionRole and the CDK L2 capacity-provider scenario never deploys ===
Failing check: cloudformation__ecs.cdk-l2-ecs-asg-capacity-provider-managed-scaling-reaches-the-ecs-api (1 check).

AWS: Smithy (iam, awsQuery, com.amazonaws.iam#AWSIdentityManagementV20100508) AttachRolePolicy input {RoleName required roleNameType @length 1-64 @pattern ^[\w+=,.@-]+$, PolicyArn required arnType @length 20-2048}, output Unit (empty body, HTTP 200); modeled errors InvalidInput (400), LimitExceeded (409), NoSuchEntity (404), PolicyNotAttachable (400), UnmodifiableEntity (400), ServiceFailure (500). The message text is recorded behavior only: NoSuchEntity reads `Policy <PolicyArn> does not exist or is not attachable.` — fixed text `Policy ` plus ` does not exist or is not attachable.`, with the request's PolicyArn the only variable part — and AWS reserves that refusal for an ARN that resolves to NO policy. AWSCloudFormationReadOnlyAccess IS an AWS-published policy in the `aws` namespace at the root path and is one of the managed policies the CDK bootstrap template (CDKToolkit) attaches to its DeploymentActionRole. In AWS the attach answers 200 and `cdk bootstrap` exits 0.
Emulator: the attach answers HTTP 404 with error code NoSuchEntity and message `Policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist or is not attachable.`. CloudFormation's AWS::IAM::Role handler surfaces that as a resource failure on logical resource DeploymentActionRole with ResourceStatusReason `Resource handler returned message: "Policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist or is not attachable. (Service: Iam, Status Code: 404, Request ID: <id>) (SDK Attempt Count: <n>)"` and HandlerErrorCode NotFound; the CLI reports `deploymentErrorCode: 'IAMRole:NotFound'` and exits 1, and the check dies in `_bootstrap` with `cdk bootstrap failed rc=1`. The qualifier, toolkit stack name, request id and request token are per-run values; the policy ARN, the logical id DeploymentActionRole, the 404 status and the NoSuchEntity code are the requirement.
Why: a client relying on AWS's behavior cannot bootstrap a CDK environment, so the scenario's whole subject is unreachable: CDK L2 `enable_managed_scaling=True` never reaches the ECS API, ECS never creates the target-tracking policy on AWS/ECS/ManagedScaling CapacityProviderReservation that the stack never declares, and no container instance from the ASG ever registers ACTIVE. The refusal also misleads in the most damaging direction: a real, attachable AWS-published ARN is reported as nonexistent, so a correct template reads as a caller typo.
Fix: the IAM AWS-managed-policy catalog that the attach path resolves against, and the AttachRolePolicy/AttachUserPolicy/AttachGroupPolicy handlers that consult it — the catalog must contain the published `aws`-namespace policies, including AWSCloudFormationReadOnlyAccess at the root path alongside the other CDK bootstrap policies, and the handlers must not report "published but absent from the emulator's catalog" as 404 NoSuchEntity.
Traces: cloudformation__ecs.cdk-l2-ecs-asg-capacity-provider-managed-scaling-reaches-the-ecs-api.

## Evidence
From one replay of simparity-behavioral-aws-v1 against the emulator built from this checkout: 745/914 passed (81.5%), 119 mismatched, 50 errored, 0 skipped, bootstrap_signal false. cloudformation, ecs and iam all answer (cloudformation__ecs is 9/16). The check is reported neither ALREADY FILED nor OWNED.

[mismatch] cloudformation__ecs.cdk-l2-ecs-asg-capacity-provider-managed-scaling-reaches-the-ecs-api
  check_cloudformation__ecs_cdk_l2_ecs_asg_capacity_provider_managed_scaling_reaches_the_ecs_api.py:78 in run -> _bootstrap(ctx, qualifier, toolkit)
  check_...py:317 in _bootstrap -> assert r.returncode == 0
  AssertionError: cdk bootstrap failed rc=1: '...deploymentErrorCode: \'IAMRole:NotFound\' } Resource updates failed: sim2real-cdktk-830cd9fd31c7/DeploymentActionRole  (AWS::IAM::Role DeploymentActionRole)
    Resource handler returned message: "Policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist or is not attachable. (Service: Iam, Status Code: 404, Request ID: 380da090-7a3f-84d3-75db-7b7dc5612a90) (SDK Attempt Count: 1)" (RequestToken: c05be258-2a28-a3fe-9de5-51da185313b2, HandlerErrorCode: NotFound)'

  The CDK CLI ran, synthesised and reached the toolkit-stack deployment, so the failure is the emulator's IAM 404 relayed through CloudFormation, not a missing runner tool. The qualifier, toolkit stack name 'sim2real-cdktk-830cd9fd31c7', Request ID and RequestToken are per-run values and not part of the requirement.

  Expected (AWS): iam AttachRolePolicy(RoleName=<DeploymentActionRole's physical name>, PolicyArn='arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess') -> HTTP 200 with an empty body; AWS::IAM::Role CREATE_COMPLETE; toolkit stack CREATE_COMPLETE; `cdk bootstrap` exit 0, after which the scenario's stack deploys and the ECS capacity provider is created with managedScaling ENABLED.
  Actual (emulator): HTTP 404, Error.Code 'NoSuchEntity', Error.Message 'Policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist or is not attachable.'; resource failure with HandlerErrorCode NotFound; `cdk bootstrap` exit 1.

Model grounding — smithy_query on the iam service model: AttachRolePolicy input {RoleName required, PolicyArn required}, output Unit, errors InvalidInput(400)/LimitExceeded(409)/NoSuchEntity(404)/PolicyNotAttachable(400)/UnmodifiableEntity(400)/ServiceFailure(500). No message text is modelled, so every quoted sentence is recorded behavior only.

## Steps to Reproduce
1. git_clone the repo, build and boot the emulator from the checkout, then replay simparity-behavioral-aws-v1.
2. Minimal reproduction, no CDK needed: iam.CreateRole(RoleName='t-<unique>', AssumeRolePolicyDocument={Version:'2012-10-17',Statement:[{Effect:'Allow',Principal:{Service:'cloudformation.amazonaws.com'},Action:'sts:AssumeRole'}]}), then iam.AttachRolePolicy(RoleName='t-<unique>', PolicyArn='arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess').
   Expected: HTTP 200 with an empty body. Observed: HTTP 404, NoSuchEntity, 'Policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist or is not attachable.'
3. Through CloudFormation: CreateStack with Capabilities=['CAPABILITY_IAM'] and one AWS::IAM::Role whose ManagedPolicyArns is ['arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess'].
   Expected: CREATE_COMPLETE. Observed: resource failure with HandlerErrorCode NotFound.
4. End to end: with cdk and node on PATH, run `cdk bootstrap aws://<account>/us-east-1 --qualifier <q> --ci --no-version-reporting --no-notices --toolkit-stack-name <name>`.
   Expected: exit 0. Observed: exit 1 on DeploymentActionRole with deploymentErrorCode 'IAMRole:NotFound'.
5. Re-replay cloudformation__ecs.cdk-l2-ecs-asg-capacity-provider-managed-scaling-reaches-the-ecs-api and confirm it passes. The fix unblocks a check body that never ran past its bootstrap step, so the later stages already described by open issues 20261028T235427Z and 20261106T070552Z may then surface; those are separate findings, not this issue.
