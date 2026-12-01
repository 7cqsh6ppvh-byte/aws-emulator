Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation.cdk-default-synthesizer-needs-bootstrap-without-user-assets cloudformation.cdk-rebootstrap-with-a-custom-template-updates-the-toolkit-stack-in-place cloudformation.cfn-bootstrap-version-rule-blocks-stale-qualifier
Issue-Shape-Id: com.amazonaws.cloudformation#CloudFormation
Issue-Key: cloudformation.cdk-default-synthesizer-needs-bootstrap-without-user-assets|_bootstrap#36|AssertionError|assert result.returncode == 0, (
Issue-Key: cloudformation.cdk-rebootstrap-with-a-custom-template-updates-the-toolkit-stack-in-place|_bootstrap#11|AssertionError|assert result.returncode == 0, (
Issue-Key: cloudformation.cfn-bootstrap-version-rule-blocks-stale-qualifier|_bootstrap#18|AssertionError|assert result.returncode == 0, (
Issue-Commit: b62be638b4c53dfa96eb24ee2bd0bc15fb9ea30f

# cloudformation: three CDK bootstrap/synthesizer checks never start — `cdk bootstrap` exits 1 because AttachRolePolicy answers 404 NoSuchEntity for arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess

> _Note: this issue was identified against the code base at commit `b62be638b4c53dfa96eb24ee2bd0bc15fb9ea30f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
AttachRolePolicy

## Description
ONE net-new root cause for this service heading, grounded in three failing checks.

Cause 1 of 1: the CDK bootstrap template's DeploymentActionRole can never be created, because IAM AttachRolePolicy refuses the AWS-published managed policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess with HTTP 404 / NoSuchEntity. `cdk bootstrap` exits 1, so the bodies of all three checks — the default synthesizer's bootstrap requirement, an in-place re-bootstrap with a custom template, and the CDK bootstrap-version rule that must block a stale qualifier — never run.
Failing checks: cloudformation.cdk-default-synthesizer-needs-bootstrap-without-user-assets, cloudformation.cdk-rebootstrap-with-a-custom-template-updates-the-toolkit-stack-in-place, cloudformation.cfn-bootstrap-version-rule-blocks-stale-qualifier (3 checks).

AWS: Smithy (iam, awsQuery, com.amazonaws.iam#AWSIdentityManagementV20100508): AttachRolePolicy input {RoleName required roleNameType @length 1-64 @pattern ^[\w+=,.@-]+$, PolicyArn required arnType @length 20-2048}, output Unit (empty, HTTP 200); modeled errors InvalidInput(400), LimitExceeded(409), NoSuchEntity(404), PolicyNotAttachable(400), UnmodifiableEntity(400), ServiceFailure(500). The message is recorded behavior only: NoSuchEntity reads `Policy <PolicyArn> does not exist or is not attachable.` — fixed text `Policy ` + ` does not exist or is not attachable.`, with the request's PolicyArn as the only variable part — and AWS raises it only when the ARN resolves to no policy. AWSCloudFormationReadOnlyAccess IS an AWS-published policy in the `aws` namespace at the root path and one of the five managed policies the CDKToolkit template attaches to DeploymentActionRole, so in AWS the attach answers 200, the role reaches CREATE_COMPLETE, the toolkit stack reaches CREATE_COMPLETE (or UPDATE_COMPLETE on a re-bootstrap) and `cdk bootstrap` exits 0.
Emulator: the attach answers HTTP 404, code NoSuchEntity, message `Policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist or is not attachable.`; CloudFormation's AWS::IAM::Role handler records the failure with HandlerErrorCode NotFound and reason `Resource handler returned message: "Policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist or is not attachable. (Service: Iam, Status Code: 404, Request ID: <id>) (SDK Attempt Count: <n>)"`; the CLI reports deploymentErrorCode 'IAMRole:NotFound' on DeploymentActionRole and exits 1. The same tail appears for a plain bootstrap, for a bootstrap with `--template <custom>` and for a qualifier-scoped bootstrap, so the defect is in the attach, not in the bootstrap options.
Why: a client relying on AWS's behavior cannot bootstrap or re-bootstrap a CDK environment, so no default-synthesizer deploy, custom-template re-bootstrap or bootstrap-version gate is reachable; and a real, attachable AWS-published ARN is reported as nonexistent, so a correct bootstrap template fails with an error that blames the caller's ARN.
Fix: the IAM AWS-managed-policy catalog the attach path resolves against, plus the AttachRolePolicy/AttachUserPolicy/AttachGroupPolicy handlers that consult it — the catalog must contain the published `aws`-namespace policies (AWSCloudFormationReadOnlyAccess at the root path alongside the other CDK bootstrap policies), and catalog-absence must not be reported as entity-absence. Open issue 20261130T123411Z-cloudformation-iam-2-causes-the-aws-managed-policy.md is the same catalog gap but carries NONE of these three replay keys (its trace_ids and Issue-Keys list other check ids) and the suite reports none of these three owned, so it does not cover them; they must be replayed separately to confirm a fix.
Traces: the three check ids above.

## Evidence
One replay of simparity-behavioral-aws-v1 against the emulator built from this checkout: 1492/2813 passed (53.0%), 765 mismatched, 556 errored, 0 skipped, bootstrap_signal false. The `cloudformation` heading itself passes 411/474, so the service answers.

[mismatch] cloudformation.cdk-default-synthesizer-needs-bootstrap-without-user-assets
  check_...py:160 in _bootstrap — assert result.returncode == 0
  AssertionError: `cdk bootstrap` for qualifier '<q>' exited 1, expected 0; the restore beat cannot run without it. Output tail: ... deploymentErrorCode: 'IAMRole:NotFound' / Resource updates failed: <toolkit-stack>/DeploymentActionRole (AWS::IAM::Role DeploymentActionRole) / Resource handler returned message: "Policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist or is not attachable. (Service: Iam, Status Code: 404, Request ID: <id>) (SDK Attempt Count: 1)" (RequestToken: <token>, HandlerErrorCode: NotFound)

[mismatch] cloudformation.cdk-rebootstrap-with-a-custom-template-updates-the-toolkit-stack-in-place
  check_...py:192 in _bootstrap — AssertionError: `cdk bootstrap` for qualifier '<q>' (template=None) exited 1, expected 0 — identical 404 tail and deploymentErrorCode 'IAMRole:NotFound'.

[mismatch] cloudformation.cfn-bootstrap-version-rule-blocks-stale-qualifier
  check_...py:192 in _bootstrap — AssertionError: `cdk bootstrap` for qualifier '<q>' exited 1, expected 0 — identical 404 tail.

Expected (AWS): AttachRolePolicy(..., PolicyArn='arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess') -> HTTP 200 empty; DeploymentActionRole CREATE_COMPLETE; toolkit stack CREATE_COMPLETE/UPDATE_COMPLETE; `cdk bootstrap` exit 0.
Actual (emulator): HTTP 404 / NoSuchEntity / 'Policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist or is not attachable.'; resource failure HandlerErrorCode NotFound; exit 1.
The qualifier, toolkit stack name, request ids and tokens are per-run; the policy ARN, the logical id, the 404 and the NoSuchEntity code are the requirement.

## Steps to Reproduce
1. git_clone the repo, build and boot the emulator from the checkout, then replay simparity-behavioral-aws-v1.
2. Minimal reproduction: iam.CreateRole(RoleName='t-<unique>', AssumeRolePolicyDocument={Version:'2012-10-17',Statement:[{Effect:'Allow',Principal:{Service:'cloudformation.amazonaws.com'},Action:'sts:AssumeRole'}]}); then iam.AttachRolePolicy(RoleName='t-<unique>', PolicyArn='arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess').
   Expected: HTTP 200, empty output. Observed: HTTP 404, NoSuchEntity, 'Policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist or is not attachable.'
3. Through CloudFormation: CreateStack(Capabilities=['CAPABILITY_IAM']) with one AWS::IAM::Role whose ManagedPolicyArns is ['arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess'].
   Expected: resource and stack CREATE_COMPLETE. Observed: resource create fails with HandlerErrorCode NotFound and the 404-wrapped reason above.
4. End to end: `cdk bootstrap aws://<account>/<region>`, then again with `--qualifier <q>` and with `--template <custom-toolkit.yaml>`.
   Expected: exit 0 each time. Observed: exit 1 with deploymentErrorCode 'IAMRole:NotFound' on DeploymentActionRole.
5. Re-replay the three check ids in trace_ids. Their bodies have never run past the bootstrap step, so they may then reveal further CloudFormation assertions; those are separate findings, not this issue.
