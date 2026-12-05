Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: codecommit.author-cannot-approve-own-pull-request-rejected codecommit.pull-request-approval-state-transitions codecommit.pull-request-approval-states-reflect-rule-evaluation
Issue-Shape-Id: com.amazonaws.codecommit#CodeCommit_20150413
Issue-Key: iam|AttachRolePolicy|NoSuchEntity
Issue-Commit: 6737765a47c27e49082b46e354eeccf6504504c5

# codecommit approval-state checks are blocked: IAM AttachRolePolicy refuses the real AWS-managed policy arn:aws:iam::aws:policy/AWSCodeCommitPowerUser with 404 NoSuchEntity

> _Note: this issue was identified against the code base at commit `6737765a47c27e49082b46e354eeccf6504504c5`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
AttachRolePolicy

## Description
One net-new root cause, grounded in three failing checks under the suite's `### codecommit` heading. (The failing call is served by the IAM control plane, but the suite attributes these checks to `codecommit`, so the issue carries that service token; the component to fix lives in the IAM crate's managed-policy catalog.)

Cause 1 of 1: AttachRolePolicy refuses an attach of the published AWS-managed policy `arn:aws:iam::aws:policy/AWSCodeCommitPowerUser` with HTTP 404 / `NoSuchEntity`, so no second (non-author) principal can ever be given CodeCommit permissions and every CodeCommit pull-request approval scenario aborts before it reaches CodeCommit.

AWS: Smithy (iam) `AttachRolePolicy` takes `RoleName` (required, roleNameType, @length 1-64, pattern ^[\w+=,.@-]+$) and `PolicyArn` (required, arnType, @length 20-2048) and returns an empty output with HTTP 200 when the ARN names an existing, attachable policy. Its modeled errors are `InvalidInputException` (400/InvalidInput), `LimitExceededException` (409/LimitExceeded), `NoSuchEntityException` (404/NoSuchEntity), `PolicyNotAttachableException` (400/PolicyNotAttachable), `UnmodifiableEntityException` (400/UnmodifiableEntity) and `ServiceFailureException` (500). `NoSuchEntity` with the message `Policy <PolicyArn> does not exist or is not attachable.` — fixed text `Policy ` ... ` does not exist or is not attachable.`, with the request's `PolicyArn` as the only variable part — is reserved for an ARN that resolves to NO policy. `AWSCodeCommitPowerUser` IS a policy AWS publishes in the `aws` namespace at the root path (`arn:aws:iam::aws:policy/AWSCodeCommitPowerUser`, no `/service-role/` segment), so in AWS this attach succeeds with 200 and the policy is then listed by ListAttachedRolePolicies.

Emulator: the attach answers 404 `NoSuchEntity` with `Policy arn:aws:iam::aws:policy/AWSCodeCommitPowerUser does not exist or is not attachable.` — i.e. the emulator's catalog of AWS-managed policies does not contain this entry and the handler treats catalog-absence as entity-absence. botocore raises `NoSuchEntityException` and the three checks terminate in their setup, before any CodeCommit call is made.

Why: a client cannot build a second identity with CodeCommit permissions, which is the standard prerequisite for exercising anything CodeCommit scopes by caller ARN (self-approval refusal, approval-state transitions, approval-rule evaluation). Worse, the refusal is semantically wrong in the direction that misleads: a real, attachable AWS-managed ARN is reported as nonexistent, so correct client code (CDK/Terraform/CloudFormation templates and bootstrap scripts that attach AWS-managed policies by ARN) fails with an error that says the caller's ARN is a typo when it is not. Note this is the mirror image of open issue 20261127T173710Z-iam-five-refusals-the-control-plane-never-performs.md cause 1 (which reports ARNs that name NO policy being accepted with 200): the catalog is both too small and non-authoritative. It is also the same catalog gap open issue 20261115T003554Z-cloudformation-ec2-ecr-iam-lambda-logs-s-iam-simulateprincipalpolicy-answers-501-notimplemented-for-an-aws.md reports for SimulatePrincipalPolicy (501/NotImplemented on an uncatalogued managed policy). Neither of those issues carries any of this issue's replay keys, and neither covers AttachRolePolicy returning NoSuchEntity for a published policy.

Fix: the IAM AWS-managed-policy catalog the attach path resolves against, and the `AttachRolePolicy`/`AttachGroupPolicy`/`AttachUserPolicy` handlers that consult it — the catalog must contain the published `aws`-namespace policies (including `AWSCodeCommitPowerUser` at the root path) and the handlers must distinguish "no such policy in the aws namespace" (404 NoSuchEntity) from "present in the namespace but absent from the emulator's document store", which must not be reported as NoSuchEntity.

Traces: codecommit.author-cannot-approve-own-pull-request-rejected, codecommit.pull-request-approval-state-transitions, codecommit.pull-request-approval-states-reflect-rule-evaluation.

## Evidence
From one replay of the behavioral suite. All three checks fail identically in their approver-identity setup, at the AttachRolePolicy call that follows CreateRole:

[error] codecommit.author-cannot-approve-own-pull-request-rejected
[error] codecommit.pull-request-approval-state-transitions
[error] codecommit.pull-request-approval-states-reflect-rule-evaluation
  File "client.py", line 1094, in _make_api_call
    raise error_class(parsed_response, operation_name)
  botocore.errorfactory.NoSuchEntityException: An error occurred (NoSuchEntity) when calling the AttachRolePolicy operation: Policy arn:aws:iam::aws:policy/AWSCodeCommitPowerUser does not exist or is not attachable.

Expected (AWS): HTTP 200, empty AttachRolePolicy output; the policy is attached and appears in ListAttachedRolePolicies for the role. `AWSCodeCommitPowerUser` is published by AWS at `arn:aws:iam::aws:policy/AWSCodeCommitPowerUser`.

Actual (emulator): HTTP 404, error code `NoSuchEntity`, message `Policy arn:aws:iam::aws:policy/AWSCodeCommitPowerUser does not exist or is not attachable.` (fixed text `Policy `/` does not exist or is not attachable.` with the request's PolicyArn interpolated — the wording matches AWS's for a genuinely absent policy, but the condition under which it is raised does not).

The role name in each check is per-run (`sim2real-cc-approver-<unique>`), so it is not part of the requirement; the PolicyArn is fixed by the checks.

## Steps to Reproduce
1. sts.GetCallerIdentity to obtain the account id.
2. iam.CreateRole(RoleName='sim2real-cc-approver-<unique>', AssumeRolePolicyDocument={Version:'2012-10-17', Statement:[{Effect:'Allow', Principal:{AWS:'arn:aws:iam::<account>:root'}, Action:'sts:AssumeRole'}]}) — succeeds.
3. iam.AttachRolePolicy(RoleName=<that role>, PolicyArn='arn:aws:iam::aws:policy/AWSCodeCommitPowerUser').
   Expected: HTTP 200, empty output; ListAttachedRolePolicies(RoleName=<that role>) then lists the policy.
   Observed: HTTP 404 NoSuchEntity 'Policy arn:aws:iam::aws:policy/AWSCodeCommitPowerUser does not exist or is not attachable.'
4. Equivalently, replay codecommit.author-cannot-approve-own-pull-request-rejected, codecommit.pull-request-approval-state-transitions and codecommit.pull-request-approval-states-reflect-rule-evaluation: each aborts in setup at step 3 and never reaches its CodeCommit assertions (self-approval refusal message, ApprovalState transitions, Approved/Overridden rule evaluation).
