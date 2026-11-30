Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__kms__s3.cdk-bootstrap-customer-key-encrypts-the-staging-bucket-and-published-assets cloudformation__kms__s3.cdk-bootstrap-customer-key-disabled-blocks-asset-publish-and-the-deploy
Issue-Key: cloudformation__kms__s3.cdk-bootstrap-customer-key-encrypts-the-staging-bucket-and-published-assets|_bootstrap#13|AssertionError|assert result.returncode == 0, (
Issue-Key: cloudformation__kms__s3.cdk-bootstrap-customer-key-disabled-blocks-asset-publish-and-the-deploy|_bootstrap#14|AssertionError|assert result.returncode == 0, (
Issue-Commit: 3f901d4c6cdebd5abd4f39dc482271a17adaf180

# cloudformation__kms__s3: `cdk bootstrap` cannot be completed — the toolkit stack's DeploymentActionRole is refused because arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess is reported 404 NotFound/not attachable

> _Note: this issue was identified against the code base at commit `3f901d4c6cdebd5abd4f39dc482271a17adaf180`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
AttachRolePolicy

## Description
One net-new root cause, grounded in both failing checks under the suite's `### cloudformation__kms__s3` heading. (The refused call is served by the IAM control plane through CloudFormation's AWS::IAM::Role resource handler; the suite lists the checks under `cloudformation__kms__s3`, so the issue carries that token.)

Cause 1 of 1: provisioning the CDK toolkit stack's `DeploymentActionRole` (AWS::IAM::Role) fails because the published AWS-managed policy `arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess` is reported as nonexistent/not attachable with HTTP 404, so `cdk bootstrap` exits 1 and NOTHING that depends on a bootstrapped environment can run — in these checks, the `--bootstrap-customer-key` staging-bucket/CMK assertions and the disabled-key asset-publish refusal are never reached.

AWS: Smithy (iam) `AttachRolePolicy` takes `RoleName` (required, roleNameType, @length 1-64, pattern ^[\w+=,.@-]+$) and `PolicyArn` (required, arnType, @length 20-2048) and returns an EMPTY output with HTTP 200 when the ARN names an existing, attachable policy; modeled errors are InvalidInputException (400/InvalidInput), LimitExceededException (409/LimitExceeded), NoSuchEntityException (404/NoSuchEntity), PolicyNotAttachableException (400/PolicyNotAttachable), UnmodifiableEntityException (400/UnmodifiableEntity), ServiceFailureException (500/ServiceFailure). `NoSuchEntity` / `Policy <PolicyArn> does not exist or is not attachable.` — fixed text `Policy ` ... ` does not exist or is not attachable.`, with the request's `PolicyArn` as the only variable part — is reserved for an ARN that resolves to NO policy. `AWSCloudFormationReadOnlyAccess` IS a policy AWS publishes in the `aws` namespace at the root path (`arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess`, no `/service-role/` segment), so in AWS this attach returns 200, the DeploymentActionRole provisions, and the toolkit stack reaches CREATE_COMPLETE/UPDATE_COMPLETE with `cdk bootstrap` exiting 0. Stack/CLI level: recorded behavior only.

Emulator: the AWS::IAM::Role resource for `DeploymentActionRole` fails with `Resource handler returned message: "Policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist or is not attachable. (Service: Iam, Status Code: 404, Request ID: <per-run>)"`, HandlerErrorCode `NotFound`, which the CDK CLI surfaces as deploymentErrorCode `IAMRole:NotFound` and rc=1. The status (404) and the message's fixed text are AWS's wording for a genuinely absent policy; the variable part is the request's PolicyArn, and the stack name, request token and request id are per-run. The root cause is the emulator's IAM AWS-managed-policy catalog: it has no entry for this published policy and the attach path treats catalog-absence as entity-absence. Open issue 20261130T114614Z-codecommit-approval-state-checks-are-blocked-iam-attachrolepolicy.md reports the same catalog gap for a DIFFERENT policy (AWSCodeCommitPowerUser) reached by a direct AttachRolePolicy call, and open issue 20261115T003554Z-cloudformation-ec2-ecr-iam-lambda-logs-s-iam-simulateprincipalpolicy-answers-501-notimplemented-for-an-aws.md reports it for SimulatePrincipalPolicy; neither carries these checks' replay keys nor covers the bootstrap role failing on AWSCloudFormationReadOnlyAccess.

Why: a client cannot bootstrap a CDK environment at all, so every CDK workflow (asset publishing, `cdk deploy`, customer-managed bootstrap keys) is unavailable, and the diagnosis the client is handed says a real, attachable AWS-managed ARN is a typo. Correct templates, bootstrap stacks and IaC that attach AWS-managed policies by ARN fail with a misleading NotFound.

Fix: the IAM AWS-managed-policy catalog the attach path resolves against (it must contain the published `aws`-namespace policies, including `AWSCloudFormationReadOnlyAccess` at the root path) and the AttachRolePolicy handler plus the CloudFormation `AWS::IAM::Role` resource handler that resolves `ManagedPolicyArns` through it; the handlers must distinguish "no such policy in the aws namespace" (404 NoSuchEntity) from "present in the namespace but absent from the emulator's document store", which must not be reported as NotFound.

Traces: cloudformation__kms__s3.cdk-bootstrap-customer-key-encrypts-the-staging-bucket-and-published-assets, cloudformation__kms__s3.cdk-bootstrap-customer-key-disabled-blocks-asset-publish-and-the-deploy.

## Evidence
From one replay of the behavioral suite. Both checks fail at the same point, inside their `_bootstrap(...)` helper:

[mismatch] cloudformation__kms__s3.cdk-bootstrap-customer-key-encrypts-the-staging-bucket-and-published-assets
[mismatch] cloudformation__kms__s3.cdk-bootstrap-customer-key-disabled-blocks-asset-publish-and-the-deploy
  AssertionError: `cdk bootstrap` for qualifier '<per-run>' exited 1, expected 0:
    deploymentErrorCode: 'IAMRole:NotFound'
    Resource updates failed:
    sim2real-cdktk-<unique>/DeploymentActionRole  (AWS::IAM::Role DeploymentActionRole)
      Resource handler returned message: "Policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist or is not attachable. (Service: Iam, Status Code: 404, Request ID: <per-run>)" (RequestToken: <per-run>, HandlerErrorCode: NotFound)

Expected (AWS): `cdk bootstrap --bootstrap-customer-key --qualifier <q>` exits 0; the toolkit stack settles COMPLETE; every AttachRolePolicy implied by the bootstrap template's roles returns HTTP 200 with an empty body, `AWSCloudFormationReadOnlyAccess` included. The checks then read s3.GetBucketEncryption on the staging bucket and kms.DescribeKey on the CMK.

Actual (emulator): rc=1; the DeploymentActionRole resource fails with HTTP 404, HandlerErrorCode 'NotFound' and the message fixed text 'Policy ' + <the PolicyArn> + ' does not exist or is not attachable.'

Qualifier, stack name, request token and request id are per-run; the policy ARN is fixed by the CDK bootstrap template.

## Steps to Reproduce
1. iam.CreateRole(RoleName=<any>, AssumeRolePolicyDocument=<any valid trust policy>) — succeeds.
2. iam.AttachRolePolicy(RoleName=<that role>, PolicyArn='arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess').
   Expected: HTTP 200, empty output; ListAttachedRolePolicies(RoleName=<that role>) then lists it.
   Observed: HTTP 404 'Policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist or is not attachable.'
3. Equivalently, run `cdk bootstrap --bootstrap-customer-key --qualifier <q> aws://<account>/<region>` against the emulator.
   Expected: rc=0, toolkit stack COMPLETE. Observed: rc=1, resource 'DeploymentActionRole' (AWS::IAM::Role) failed with HandlerErrorCode NotFound on that policy ARN; CDK reports deploymentErrorCode 'IAMRole:NotFound'.
4. Replay cloudformation__kms__s3.cdk-bootstrap-customer-key-encrypts-the-staging-bucket-and-published-assets and cloudformation__kms__s3.cdk-bootstrap-customer-key-disabled-blocks-asset-publish-and-the-deploy: both abort at step 3 and never reach their staging-bucket SSE-KMS / HeadObject / disabled-key publish-refusal assertions.
