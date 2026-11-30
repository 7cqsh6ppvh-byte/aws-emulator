Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__kms__sqs.cdk-deploy-kms-alias-encrypted-queue-names-the-key-and-round-trips-a-message-then-destroyed
Issue-Key: cloudformation__kms__sqs.cdk-deploy-kms-alias-encrypted-queue-names-the-key-and-round-trips-a-message-then-destroyed|_bootstrap#16|AssertionError|assert r.returncode == 0, (
Issue-Commit: 3f901d4c6cdebd5abd4f39dc482271a17adaf180

# cloudformation__kms__sqs: the CDK KMS-alias-encrypted-queue deploy never starts — `cdk bootstrap`'s DeploymentActionRole is refused because arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess is reported 404 NotFound/not attachable

> _Note: this issue was identified against the code base at commit `3f901d4c6cdebd5abd4f39dc482271a17adaf180`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
AttachRolePolicy

## Description
One net-new root cause, grounded in the one surviving failing check under the suite's `### cloudformation__kms__sqs` heading. (The refused call is served by the IAM control plane through CloudFormation's AWS::IAM::Role resource handler; the suite lists the check under `cloudformation__kms__sqs`, so the issue carries that token.)

Cause 1 of 1: `cdk bootstrap` cannot provision the toolkit stack's `DeploymentActionRole` (AWS::IAM::Role) because the published AWS-managed policy `arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess` is reported as nonexistent/not attachable with HTTP 404, so the CLI exits 1 and the subsequent `cdk deploy` of the KMS Key + Alias + SSE-SQS-queue stack — and therefore the GetQueueAttributes/KmsMasterKeyId, message round-trip and `cdk destroy` assertions — never run.

AWS: Smithy (iam) `AttachRolePolicy` takes `RoleName` (required, roleNameType, @length 1-64, pattern ^[\w+=,.@-]+$) and `PolicyArn` (required, arnType, @length 20-2048) and returns an EMPTY output with HTTP 200 when the ARN names an existing, attachable policy; modeled errors are InvalidInputException (400/InvalidInput), LimitExceededException (409/LimitExceeded), NoSuchEntityException (404/NoSuchEntity), PolicyNotAttachableException (400/PolicyNotAttachable), UnmodifiableEntityException (400/UnmodifiableEntity), ServiceFailureException (500/ServiceFailure). `NoSuchEntity` / `Policy <PolicyArn> does not exist or is not attachable.` — fixed text `Policy ` ... ` does not exist or is not attachable.`, with the request's `PolicyArn` as its only variable part — is reserved for an ARN that resolves to NO policy. `AWSCloudFormationReadOnlyAccess` IS published by AWS in the `aws` namespace at the root path, so in AWS the attach returns 200, the role provisions and `cdk bootstrap` exits 0. Stack/CLI level: recorded behavior only.

Emulator: the AWS::IAM::Role resource `DeploymentActionRole` fails with `Resource handler returned message: "Policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist or is not attachable. (Service: Iam, Status Code: 404, Request ID: <per-run>)"`, HandlerErrorCode `NotFound`, surfaced by the CLI as deploymentErrorCode `IAMRole:NotFound` and rc=1. The 404 status and the message's fixed text are AWS's wording for a genuinely absent policy; only the PolicyArn is a request value, and stack name/request token/request id are per-run. The cause is the emulator's IAM AWS-managed-policy catalog, which has no entry for this published policy while the attach path treats catalog-absence as entity-absence. Open issue 20261130T114614Z-codecommit-approval-state-checks-are-blocked-iam-attachrolepolicy.md reports the same gap for a different policy reached by a direct AttachRolePolicy call, and 20261115T003554Z-cloudformation-ec2-ecr-iam-lambda-logs-s-iam-simulateprincipalpolicy-answers-501-notimplemented-for-an-aws.md reports it for SimulatePrincipalPolicy; neither carries this check's replay key nor covers the bootstrap role failing on AWSCloudFormationReadOnlyAccess.

Why: no CDK environment can be bootstrapped, so a client cannot deploy any CDK app against the emulator, and the error it is given claims a real, attachable AWS-managed ARN does not exist.

Fix: the IAM AWS-managed-policy catalog the attach path resolves against (it must contain the published `aws`-namespace policies, `AWSCloudFormationReadOnlyAccess` at the root path included), the AttachRolePolicy handler, and the CloudFormation `AWS::IAM::Role` resource handler that resolves `ManagedPolicyArns` through that catalog; catalog-absence of a published policy must not be rendered as 404 NotFound/NoSuchEntity.

Traces: cloudformation__kms__sqs.cdk-deploy-kms-alias-encrypted-queue-names-the-key-and-round-trips-a-message-then-destroyed.

## Evidence
From one replay of the behavioral suite.

[mismatch] cloudformation__kms__sqs.cdk-deploy-kms-alias-encrypted-queue-names-the-key-and-round-trips-a-message-then-destroyed
  AssertionError: cdk bootstrap failed rc=1:
    deploymentErrorCode: 'IAMRole:NotFound'
    Resource updates failed:
    sim2real-cdktk-<unique>/DeploymentActionRole  (AWS::IAM::Role DeploymentActionRole)
      Resource handler returned message: "Policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist or is not attachable. (Service: Iam, Status Code: 404, Request ID: <per-run>)" (RequestToken: <per-run>, HandlerErrorCode: NotFound)

Expected (AWS): `cdk bootstrap --qualifier <q>` exits 0 and the toolkit stack settles COMPLETE; the AttachRolePolicy for arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess returns HTTP 200 with an empty body. The check then deploys its stack and asserts GetQueueAttributes reports KmsMasterKeyId == the deployed key's own ARN and that a message round-trips.

Actual (emulator): rc=1; HTTP 404 with HandlerErrorCode 'NotFound' and the message fixed text 'Policy ' + <the PolicyArn> + ' does not exist or is not attachable.'

Qualifier, toolkit/stack names, request token and request id are per-run; the policy ARN is fixed by the CDK bootstrap template.

## Steps to Reproduce
1. iam.CreateRole(RoleName=<any>, AssumeRolePolicyDocument=<any valid trust policy>) — succeeds.
2. iam.AttachRolePolicy(RoleName=<that role>, PolicyArn='arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess').
   Expected: HTTP 200, empty output. Observed: HTTP 404 'Policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist or is not attachable.'
3. Run `cdk bootstrap --qualifier <q> aws://<account>/<region>` against the emulator.
   Expected: rc=0, toolkit stack COMPLETE. Observed: rc=1; resource 'DeploymentActionRole' (AWS::IAM::Role) fails with HandlerErrorCode NotFound on that policy ARN (deploymentErrorCode 'IAMRole:NotFound').
4. Replay cloudformation__kms__sqs.cdk-deploy-kms-alias-encrypted-queue-names-the-key-and-round-trips-a-message-then-destroyed: it aborts at step 3 and never deploys the KMS Key/Alias/SSE-SQS-queue stack, so the KmsMasterKeyId, send/receive round-trip and `cdk destroy` assertions are unreached.
