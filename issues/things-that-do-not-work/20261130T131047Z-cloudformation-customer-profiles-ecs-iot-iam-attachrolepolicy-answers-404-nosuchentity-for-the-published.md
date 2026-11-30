Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__customer-profiles__ecs__iot__kafka__kinesis__neptune__rds__s3tables.cdk-streaming-iot-estate-serves-and-destroys
Issue-Key: cloudformation__customer-profiles__ecs__iot__kafka__kinesis__neptune__rds__s3tables.cdk-streaming-iot-estate-serves-and-destroys|_run_cli#14|AssertionError|assert result.returncode == 0, (
Issue-Commit: 736663ea37070e81e4f9f73c974e92c7b4c8ff88

# iam AttachRolePolicy answers 404 NoSuchEntity for the published AWS-managed policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess, so the CDK streaming/IoT estate can never be bootstrapped (1 cause)

> _Note: this issue was identified against the code base at commit `736663ea37070e81e4f9f73c974e92c7b4c8ff88`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
AttachRolePolicy

## Description
ONE net-new root cause. It must be closed before this issue is submitted.

Scope note on the service token: the single failing check this issue is grounded in is listed by the suite under the heading `cloudformation__customer-profiles__ecs__iot__kafka__kinesis__neptune__rds__s3tables`, so that heading is this issue's service token even though the defective component is IAM's AWS-managed-policy catalog, which the estate reaches through CloudFormation's AWS::IAM::Role handler.

Relation to already-open issues: open issue 20261130T123411Z-cloudformation-iam-2-causes-the-aws-managed-policy.md (cause 1) describes the SAME catalog gap, and open issues 20261130T123441Z-cloudformation-kms-s3-cdk-bootstrap-cannot-be-completed.md, 20261130T123441Z-cloudformation-kms-sqs-the-cdk-kms-alias-encrypted.md, 20261130T123441Z-backup-kms-s3-the-cloudformation-backup-estate-rolls.md and 20261130T114614Z-codecommit-approval-state-checks-are-blocked-iam-attachrolepolicy.md (AWSCodeCommitPowerUser) are further manifestations of it. NONE of them carries this check's replay key — the suite reports this check neither ALREADY FILED nor OWNED — so none of them covers it, and a fixer closing them would never re-replay this estate. It is filed here so the check is gated.

=== Cause 1 of 1: the IAM AWS-managed-policy catalog has no entry for arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess, and the attach path reports catalog-absence as entity-absence, so `cdk bootstrap` for the ten-stack streaming/IoT estate exits 1 at DeploymentActionRole ===
Failing check: cloudformation__customer-profiles__ecs__iot__kafka__kinesis__neptune__rds__s3tables.cdk-streaming-iot-estate-serves-and-destroys (1 check).

AWS: Smithy (iam, awsQuery, com.amazonaws.iam#AWSIdentityManagementV20100508) AttachRolePolicy input {RoleName required roleNameType @length 1-64 @pattern ^[\w+=,.@-]+$, PolicyArn required arnType @length 20-2048}, output Unit (empty body, HTTP 200); modeled errors InvalidInputException (400/InvalidInput), LimitExceededException (409/LimitExceeded), NoSuchEntityException (404/NoSuchEntity), PolicyNotAttachableException (400/PolicyNotAttachable), UnmodifiableEntityException (400/UnmodifiableEntity), ServiceFailureException (500/ServiceFailure). ListAttachedRolePolicies then reports the attached (PolicyArn, PolicyName) pair. The message text is recorded behavior only: NoSuchEntity reads `Policy <PolicyArn> does not exist or is not attachable.` — fixed text `Policy ` plus ` does not exist or is not attachable.`, with the request's PolicyArn as the only variable part — and AWS reserves that refusal for an ARN that resolves to NO policy. AWSCloudFormationReadOnlyAccess IS an AWS-published policy in the `aws` namespace at the root path (arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess, no /service-role/ segment) and is one of the managed policies the CDK bootstrap template (CDKToolkit) attaches to its DeploymentActionRole. In AWS the attach answers 200, the AWS::IAM::Role resource reaches CREATE_COMPLETE, the toolkit stack reaches CREATE_COMPLETE and `cdk bootstrap` exits 0.
Emulator: the attach answers HTTP 404 with error code NoSuchEntity and message `Policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist or is not attachable.` CloudFormation's AWS::IAM::Role handler surfaces that as a resource failure on logical resource DeploymentActionRole with ResourceStatusReason `Resource handler returned message: "Policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist or is not attachable. (Service: Iam, Status Code: 404, Request ID: <id>) (SDK Attempt Count: <n>)"` and HandlerErrorCode NotFound; the CDK CLI reports `deploymentErrorCode: 'IAMRole:NotFound'` and exits 1. The check dies in its `_bootstrap` step with `` `cdk bootstrap` for qualifier '<q>' exited 1, expected 0 ``. The qualifier, toolkit stack name, request id and request token in the recording are per-run values; the policy ARN, the logical id DeploymentActionRole, the 404 status and the NoSuchEntity code are the requirement.
Why: a client relying on AWS's behavior cannot bootstrap a CDK environment, so none of the estate's behaviour is reachable at all — the ten stacks (AppRoles, Connect, S3Etl, Iot, EventBridge, Ecs, Kinesis, RdsDms, Msk, Neptune) never deploy, so Customer Profiles domains, the S3 ETL seeds, the IoT thing shadow, the EventBridge bus, the ECS container instance, the Kinesis stream, the S3 Tables buckets, the MSK topic and the Neptune graph are never served, the VPC interface endpoints and the operator/read-only role policy sets are never asserted, and the four modelled refusals (missing shadow, undefined search key, malformed detail, missing namespace) are never exercised. The refusal also misleads in the most damaging direction: a real, attachable AWS-published ARN is reported as nonexistent, so a correct template reads as a caller typo.
Fix: the IAM AWS-managed-policy catalog the attach path resolves against, and the AttachRolePolicy/AttachUserPolicy/AttachGroupPolicy handlers that consult it — the catalog must contain the published `aws`-namespace policies, including AWSCloudFormationReadOnlyAccess at the root path alongside the other CDK bootstrap policies, and the handlers must not report "published but absent from the emulator's catalog" as 404 NoSuchEntity.
Traces: cloudformation__customer-profiles__ecs__iot__kafka__kinesis__neptune__rds__s3tables.cdk-streaming-iot-estate-serves-and-destroys.

## Evidence
From one replay of simparity-behavioral-aws-v1 against the emulator built from this checkout: 62/68 passed (91.2%), 3 mismatched, 3 errored, 0 skipped, bootstrap_signal false. cloudformation, customer-profiles and iam all answer. The check is reported neither ALREADY FILED (no unimplemented scaffold stub) nor OWNED by any open issue.

[mismatch] cloudformation__customer-profiles__ecs__iot__kafka__kinesis__neptune__rds__s3tables.cdk-streaming-iot-estate-serves-and-destroys
  check_...cdk_streaming_iot_estate_serves_and_destroys.py:786 in _bootstrap -> _run_cli(...)
  check_...cdk_streaming_iot_estate_serves_and_destroys.py:810 in _run_cli -> assert result.returncode == 0
  AssertionError: `cdk bootstrap` for qualifier 'q5deda13d1' exited 1, expected 0; output tail:
    ...ole  (AWS::IAM::Role DeploymentActionRole)
      Resource handler returned message: "Policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist or is not attachable. (Service: Iam, Status Code: 404, Request ID: 8f030e87-131d-544e-18d1-2788b97f81be) (SDK Attempt Count: 1)" (RequestToken: ac9191aa-d016-96ce-1720-a0d6f1a525d2, HandlerErrorCode: NotFound)
    { type: 'deployment', source: 'user', cause: undefined, deploymentErrorCode: 'IAMRole:NotFound' }
    Resource updates failed:
    sim2real-cdktk-da725a0d841d/DeploymentActionRole  (AWS::IAM::Role DeploymentActionRole)

  The check calls require_tools("cdk", "node") and both were present — the CLI ran, synthesised and reached the toolkit-stack deployment, and the failure is the emulator's IAM 404 relayed through CloudFormation. The qualifier 'q5deda13d1', the toolkit stack name 'sim2real-cdktk-da725a0d841d', the Request ID and the RequestToken are per-run values and are not part of the requirement.

  Expected (AWS): iam AttachRolePolicy(RoleName=<DeploymentActionRole's physical name>, PolicyArn='arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess') -> HTTP 200 with an empty body; ListAttachedRolePolicies then lists (arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess, AWSCloudFormationReadOnlyAccess); AWS::IAM::Role CREATE_COMPLETE; toolkit stack CREATE_COMPLETE; `cdk bootstrap` exit 0.
  Actual (emulator): HTTP 404, Error.Code 'NoSuchEntity', Error.Message 'Policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist or is not attachable.' (AWS's wording for a genuinely absent policy, but raised for a policy AWS publishes); resource failure with HandlerErrorCode NotFound; `cdk bootstrap` exit 1.

Model grounding — smithy_query on services/service-com-amazonaws-iam-awsidentitymanagementv20100508/smithy-model/com-amazonaws-iam-awsidentitymanagementv20100508.json: AttachRolePolicy input {RoleName required roleNameType @length 1-64 @pattern ^[\w+=,.@-]+$, PolicyArn required arnType @length 20-2048}, output Unit, errors InvalidInput(400)/LimitExceeded(409)/NoSuchEntity(404)/PolicyNotAttachable(400)/UnmodifiableEntity(400)/ServiceFailure(500); ListAttachedRolePolicies output {AttachedPolicies, IsTruncated, Marker}, errors InvalidInput(400)/NoSuchEntity(404)/ServiceFailure(500). No message text is modelled, so every quoted sentence is recorded behavior only.

## Steps to Reproduce
1. git_clone the repo, build and boot the emulator from the checkout, then replay simparity-behavioral-aws-v1.
2. Minimal reproduction, no CDK needed: iam.CreateRole(RoleName='t-<unique>', AssumeRolePolicyDocument={Version:'2012-10-17',Statement:[{Effect:'Allow',Principal:{Service:'cloudformation.amazonaws.com'},Action:'sts:AssumeRole'}]}) — succeeds. Then iam.AttachRolePolicy(RoleName='t-<unique>', PolicyArn='arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess').
   Expected: HTTP 200 with an empty body; ListAttachedRolePolicies(RoleName='t-<unique>') then lists (arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess, AWSCloudFormationReadOnlyAccess).
   Observed: HTTP 404, NoSuchEntity, 'Policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist or is not attachable.'
3. Through CloudFormation: CreateStack with Capabilities=['CAPABILITY_IAM'] and one AWS::IAM::Role whose ManagedPolicyArns is ['arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess'].
   Expected: the resource reaches CREATE_COMPLETE and the stack CREATE_COMPLETE.
   Observed: the resource create fails with ResourceStatusReason 'Resource handler returned message: "Policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist or is not attachable. (Service: Iam, Status Code: 404, Request ID: <id>) (SDK Attempt Count: <n>)"' and HandlerErrorCode NotFound.
4. End to end: with cdk and node on PATH, run `cdk bootstrap aws://<account>/us-east-1 --qualifier <q> --ci --no-version-reporting --no-notices --toolkit-stack-name <name>`.
   Expected: exit 0, toolkit stack CREATE_COMPLETE with its cdk-<q>-* roles.
   Observed: exit 1, failure on logical resource DeploymentActionRole with deploymentErrorCode 'IAMRole:NotFound'.
5. Re-replay cloudformation__customer-profiles__ecs__iot__kafka__kinesis__neptune__rds__s3tables.cdk-streaming-iot-estate-serves-and-destroys and confirm it passes. Note that the fix unblocks a check body that has never run past its bootstrap step, so the ten-stack deploy, the data-plane assertions and the four refusal assertions may then reveal further divergences; those are separate findings, not this issue.
