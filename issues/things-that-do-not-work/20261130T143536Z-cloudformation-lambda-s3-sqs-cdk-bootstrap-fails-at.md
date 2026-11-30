Issue-Severity: CRITICAL
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__lambda__s3__sqs.deploy-cdk-bucket-sqs-notification-prefix-filter-and-auto-delete-objects-on-destroy
Issue-Key: cloudformation__lambda__s3__sqs.deploy-cdk-bucket-sqs-notification-prefix-filter-and-auto-delete-objects-on-destroy|_bootstrap#15|AssertionError|assert r.returncode == 0, (
Issue-Commit: 1a9ff27f41ce31e6501df9f2c634905f51cd2986

# cloudformation__lambda__s3__sqs: `cdk bootstrap` fails at DeploymentActionRole — IAM AttachRolePolicy answers 404 NoSuchEntity for arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess

> _Note: this issue was identified against the code base at commit `1a9ff27f41ce31e6501df9f2c634905f51cd2986`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
AttachRolePolicy

## Description
ONE net-new root cause, grounded in the failing behavioral check the suite report lists under `### cloudformation__lambda__s3__sqs`. The check never reaches its body: it dies in its `cdk bootstrap` step.

=== Cause 1 of 1: AttachRolePolicy refuses the AWS-published managed policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess with 404 NoSuchEntity, so the CDK bootstrap template's DeploymentActionRole can never be created and `cdk bootstrap` exits 1 ===
Failing check: cloudformation__lambda__s3__sqs.deploy-cdk-bucket-sqs-notification-prefix-filter-and-auto-delete-objects-on-destroy (1 check).

AWS: Smithy (iam, awsQuery, com.amazonaws.iam#AWSIdentityManagementV20100508) AttachRolePolicy takes RoleName (required, roleNameType, @length 1-64, @pattern ^[\w+=,.@-]+$) and PolicyArn (required, arnType, @length 20-2048) and returns an EMPTY output (output_shape Unit) with HTTP 200 when the ARN names an existing attachable policy. Modeled errors: InvalidInputException (400/InvalidInput), LimitExceededException (409/LimitExceeded), NoSuchEntityException (404/NoSuchEntity), PolicyNotAttachableException (400/PolicyNotAttachable), UnmodifiableEntityException (400/UnmodifiableEntity), ServiceFailureException (500/ServiceFailure). The message is recorded behavior only: NoSuchEntity reads `Policy <PolicyArn> does not exist or is not attachable.` — fixed text `Policy ` and ` does not exist or is not attachable.`, with the request's PolicyArn the only variable part — and AWS reserves it for an ARN that resolves to NO policy. `AWSCloudFormationReadOnlyAccess` IS an AWS-published `aws`-namespace policy at the root path and one of the managed policies the CDK bootstrap template attaches to DeploymentActionRole; in AWS the attach answers 200 and `cdk bootstrap` exits 0.
Emulator: the attach answers HTTP 404 / NoSuchEntity with that message because the emulator's AWS-managed-policy catalog has no entry for the ARN and reports catalog-absence as entity-absence; CloudFormation's AWS::IAM::Role handler surfaces it on logical resource DeploymentActionRole with HandlerErrorCode NotFound and deploymentErrorCode 'IAMRole:NotFound', and the CLI exits 1. The qualifier, toolkit stack name, request ids and tokens are per-run; the policy ARN, the logical id, the 404 and the NoSuchEntity code are the requirement.
Why: a client relying on AWS's behavior cannot bootstrap a CDK environment, so a CDK-deployed bucket with an SQS notification prefix filter and the auto-delete-objects custom resource on destroy cannot be exercised at all. The refusal also reports a real, attachable AWS-published ARN as nonexistent, which reads as a typo in a correct template.
Fix: the IAM AWS-managed-policy catalog the attach path resolves against, and the AttachRolePolicy handler that consults it — the catalog must hold the published `aws`-namespace policies (including AWSCloudFormationReadOnlyAccess at the root path), and a policy absent only from the emulator's catalog must not be reported as NoSuchEntity.
Note on what is already filed: open issue 20261130T123411Z-cloudformation-iam-2-causes-the-aws-managed-policy.md describes the same catalog gap as its cause 1 but carries NONE of this check's replay keys, and the suite reports this check as neither blocked by an unimplemented stub nor owned, so it is not covered there.
Traces: cloudformation__lambda__s3__sqs.deploy-cdk-bucket-sqs-notification-prefix-filter-and-auto-delete-objects-on-destroy.

## Evidence
From one replay of simparity-behavioral-aws-v1 against the emulator built from this checkout: 1648/1931 passed (85.3%), 240 mismatched, 43 errored, 0 skipped, bootstrap_signal false.

[mismatch] cloudformation__lambda__s3__sqs.deploy-cdk-bucket-sqs-notification-prefix-filter-and-auto-delete-objects-on-destroy
  check_..._deploy_cdk_bucket_sqs_notification_prefix_filter_and_auto_delete_objects_on_destroy.py:65 in run -> _bootstrap(ctx, qualifier, toolkit)
  check_...py:314 in _bootstrap -> assert r.returncode == 0
  AssertionError: cdk bootstrap failed rc=1:
    deploymentErrorCode: 'IAMRole:NotFound'
    Resource updates failed:
    <toolkit-stack>/DeploymentActionRole  (AWS::IAM::Role DeploymentActionRole)
      Resource handler returned message: "Policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist or is
      not attachable. (Service: Iam, Status Code: 404, Request ID: <id>) (SDK Attempt Count: 1)" (RequestToken: <token>, HandlerErrorCode: NotFound)

Expected (AWS): AttachRolePolicy -> HTTP 200 empty body; AWS::IAM::Role CREATE_COMPLETE; CDKToolkit CREATE_COMPLETE; `cdk bootstrap` exit 0.
Actual (emulator): HTTP 404, Error.Code 'NoSuchEntity', Error.Message 'Policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist or is not attachable.'; `cdk bootstrap` exit 1.

Model grounding — smithy_query on services/service-com-amazonaws-iam-awsidentitymanagementv20100508/smithy-model/com-amazonaws-iam-awsidentitymanagementv20100508.json: AttachRolePolicy input {RoleName required @length 1-64 @pattern ^[\w+=,.@-]+$, PolicyArn required @length 20-2048}, output_shape Unit, errors InvalidInput(400)/LimitExceeded(409)/NoSuchEntity(404)/PolicyNotAttachable(400)/UnmodifiableEntity(400)/ServiceFailure(500). No message text is modelled.

## Steps to Reproduce
1. Clone the repo, build and boot the emulator, then replay simparity-behavioral-aws-v1.
2. Minimal reproduction: iam.CreateRole(RoleName='t-<unique>', trust policy for cloudformation.amazonaws.com), then iam.AttachRolePolicy(RoleName='t-<unique>', PolicyArn='arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess').
   Expected: HTTP 200, empty body. Observed: HTTP 404 NoSuchEntity 'Policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist or is not attachable.'
3. End to end: `cdk bootstrap aws://<account>/<region>`. Expected exit 0; observed exit 1 on DeploymentActionRole with deploymentErrorCode 'IAMRole:NotFound'.
4. Re-replay cloudformation__lambda__s3__sqs.deploy-cdk-bucket-sqs-notification-prefix-filter-and-auto-delete-objects-on-destroy and confirm it passes. The fix unblocks a body that has never run, so further assertions may surface as separate findings.
