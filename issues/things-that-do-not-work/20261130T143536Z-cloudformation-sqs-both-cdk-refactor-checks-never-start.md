Issue-Severity: CRITICAL
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__sqs.cdk-refactor-refuses-a-combined-rename-and-property-change cloudformation__sqs.cdk-refactor-renames-a-construct-keeping-the-queues-physical-id-and-messages
Issue-Key: cloudformation__sqs.cdk-refactor-refuses-a-combined-rename-and-property-change|_bootstrap#12|AssertionError|assert result.returncode == 0, (
Issue-Key: cloudformation__sqs.cdk-refactor-renames-a-construct-keeping-the-queues-physical-id-and-messages|_bootstrap#13|AssertionError|assert result.returncode == 0, (
Issue-Commit: 1a9ff27f41ce31e6501df9f2c634905f51cd2986

# cloudformation__sqs: both `cdk refactor` checks never start — `cdk bootstrap` fails at DeploymentActionRole because IAM AttachRolePolicy answers 404 NoSuchEntity for arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess

> _Note: this issue was identified against the code base at commit `1a9ff27f41ce31e6501df9f2c634905f51cd2986`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
AttachRolePolicy

## Description
ONE net-new root cause, grounded in two failing behavioral checks the suite report lists under `### cloudformation__sqs`. Neither check reaches its body: both die in their `cdk bootstrap` step.

=== Cause 1 of 1: AttachRolePolicy refuses the AWS-published managed policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess with 404 NoSuchEntity, so the CDK bootstrap template's DeploymentActionRole can never be created and `cdk bootstrap` exits 1 ===
Failing checks: cloudformation__sqs.cdk-refactor-refuses-a-combined-rename-and-property-change, cloudformation__sqs.cdk-refactor-renames-a-construct-keeping-the-queues-physical-id-and-messages (2 checks).

AWS: Smithy (iam, awsQuery, com.amazonaws.iam#AWSIdentityManagementV20100508) AttachRolePolicy takes RoleName (required, roleNameType, @length 1-64, @pattern ^[\w+=,.@-]+$) and PolicyArn (required, arnType, @length 20-2048) and returns an EMPTY output (output_shape Unit) with HTTP 200 when the ARN names an existing attachable policy. Modeled errors: InvalidInputException (400/InvalidInput), LimitExceededException (409/LimitExceeded), NoSuchEntityException (404/NoSuchEntity), PolicyNotAttachableException (400/PolicyNotAttachable), UnmodifiableEntityException (400/UnmodifiableEntity), ServiceFailureException (500/ServiceFailure). The message is recorded behavior only: NoSuchEntity reads `Policy <PolicyArn> does not exist or is not attachable.` — fixed text `Policy ` and ` does not exist or is not attachable.`, with the request's PolicyArn as the only variable part — and AWS reserves it for an ARN that resolves to NO policy. `AWSCloudFormationReadOnlyAccess` IS an AWS-published `aws`-namespace policy at the root path (no /service-role/ segment) and one of the managed policies the CDK bootstrap template attaches to DeploymentActionRole; in AWS the attach answers 200, the AWS::IAM::Role reaches CREATE_COMPLETE, the toolkit stack reaches CREATE_COMPLETE and `cdk bootstrap` exits 0.
Emulator: the attach answers HTTP 404, error code NoSuchEntity, message `Policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist or is not attachable.` — the emulator's AWS-managed-policy catalog has no entry for the ARN and the handler reports catalog-absence as entity-absence. CloudFormation's AWS::IAM::Role handler surfaces it on logical resource DeploymentActionRole with HandlerErrorCode NotFound and deploymentErrorCode 'IAMRole:NotFound', and the CLI exits 1. The qualifier, refactor stack name, request ids and tokens are per-run values; the policy ARN, the logical id DeploymentActionRole, the 404 status and the NoSuchEntity code are the requirement.
Why: a client relying on AWS's behavior cannot bootstrap a CDK environment, so the whole `cdk refactor` surface is unreachable: neither the refusal of a combined construct rename plus property change, nor a pure rename that must keep the queue's physical id and its in-flight messages, can be exercised. The refusal also reports a real, attachable AWS-published ARN as nonexistent, which reads as a typo in a correct template.
Fix: the IAM AWS-managed-policy catalog the attach path resolves against, and the AttachRolePolicy handler that consults it — the catalog must hold the published `aws`-namespace policies (including AWSCloudFormationReadOnlyAccess at the root path, alongside the other CDK bootstrap policies), and a policy absent only from the emulator's catalog must not be reported as NoSuchEntity.
Note on what is already filed: open issue 20261130T123411Z-cloudformation-iam-2-causes-the-aws-managed-policy.md describes the same catalog gap as its cause 1 but carries NEITHER of these checks' replay keys, and the suite reports both as neither blocked by an unimplemented stub nor owned, so they are not covered there.
Traces: the two check ids above.

## Evidence
From one replay of simparity-behavioral-aws-v1 against the emulator built from this checkout: 1648/1931 passed (85.3%), 240 mismatched, 43 errored, 0 skipped, bootstrap_signal false.

[mismatch] cloudformation__sqs.cdk-refactor-refuses-a-combined-rename-and-property-change
  check_..._cdk_refactor_refuses_a_combined_rename_and_property_change.py:56 in run -> _bootstrap(ctx, account, qualifier, toolkit_stack)
  check_...py:184 in _bootstrap -> assert result.returncode == 0
  AssertionError: `cdk bootstrap` for qualifier '<q>' exited 1, expected 0; output tail:
    deploymentErrorCode: 'IAMRole:NotFound'
    Resource updates failed:
    <refactor-toolkit-stack>/DeploymentActionRole  (AWS::IAM::Role DeploymentActionRole)
      Resource handler returned message: "Policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist or is
      not attachable. (Service: Iam, Status Code: 404, Request ID: <id>) (SDK Attempt Count: 1)" (RequestToken: <token>, HandlerErrorCode: NotFound)

[mismatch] cloudformation__sqs.cdk-refactor-renames-a-construct-keeping-the-queues-physical-id-and-messages
  check_..._cdk_refactor_renames_a_construct_keeping_the_queues_physical_id_and_messages.py:58 in run -> _bootstrap(ctx, account, qualifier, toolkit_stack)
  check_...py:152 in _bootstrap -> assert result.returncode == 0
  AssertionError: `cdk bootstrap` for qualifier '<q>' exited 1, expected 0; output tail: identical 'Policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist or is not attachable. (Service: Iam, Status Code: 404 ...)' / deploymentErrorCode: 'IAMRole:NotFound' failure on DeploymentActionRole.

Expected (AWS): AttachRolePolicy(RoleName=<DeploymentActionRole physical name>, PolicyArn='arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess') -> HTTP 200 with an empty body; AWS::IAM::Role CREATE_COMPLETE; CDKToolkit CREATE_COMPLETE; `cdk bootstrap` exit 0.
Actual (emulator): HTTP 404, Error.Code 'NoSuchEntity', Error.Message 'Policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist or is not attachable.'; `cdk bootstrap` exit 1. Identical tail in both checks, which places the defect in the attach, not in the refactor flow.

Model grounding — smithy_query on services/service-com-amazonaws-iam-awsidentitymanagementv20100508/smithy-model/com-amazonaws-iam-awsidentitymanagementv20100508.json: AttachRolePolicy input {RoleName required @length 1-64 @pattern ^[\w+=,.@-]+$, PolicyArn required @length 20-2048}, output_shape Unit, errors InvalidInput(400)/LimitExceeded(409)/NoSuchEntity(404)/PolicyNotAttachable(400)/UnmodifiableEntity(400)/ServiceFailure(500). No message text is modelled.

## Steps to Reproduce
1. Clone the repo, build and boot the emulator, then replay simparity-behavioral-aws-v1.
2. Minimal reproduction: iam.CreateRole(RoleName='t-<unique>', trust policy allowing cloudformation.amazonaws.com to sts:AssumeRole), then iam.AttachRolePolicy(RoleName='t-<unique>', PolicyArn='arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess').
   Expected: HTTP 200, empty body; ListAttachedRolePolicies then lists it. Observed: HTTP 404 NoSuchEntity 'Policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist or is not attachable.'
3. Through CloudFormation: CreateStack with Capabilities=['CAPABILITY_IAM'] and one AWS::IAM::Role whose ManagedPolicyArns is ['arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess']. Expected CREATE_COMPLETE; observed create failure, HandlerErrorCode NotFound.
4. End to end: `cdk bootstrap aws://<account>/<region> --qualifier <q>`. Expected exit 0; observed exit 1 on DeploymentActionRole with deploymentErrorCode 'IAMRole:NotFound'.
5. Re-replay both check ids in trace_ids and confirm they pass. The fix unblocks two bodies that have never run, so further assertions may surface as separate findings.
