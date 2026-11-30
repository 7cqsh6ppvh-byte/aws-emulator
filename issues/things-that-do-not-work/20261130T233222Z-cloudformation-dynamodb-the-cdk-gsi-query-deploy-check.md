Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__dynamodb.deploy-cdk-table-with-gsi-returns-matching-items-from-query-on-the-index
Issue-Key: cloudformation__dynamodb.deploy-cdk-table-with-gsi-returns-matching-items-from-query-on-the-index|_bootstrap#9|AssertionError|assert r.returncode == 0, (
Issue-Commit: a956235875f634adf1b66155e3c213eb49ed12f9

# cloudformation__dynamodb: the CDK GSI-query deploy check cannot start — IAM AttachRolePolicy answers 404 NoSuchEntity for arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess, so `cdk bootstrap` fails at DeploymentActionRole

> _Note: this issue was identified against the code base at commit `a956235875f634adf1b66155e3c213eb49ed12f9`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
AttachRolePolicy

## Description
ONE root cause, grounded in one failing check the suite does NOT report owned by any open issue.

Cause 1 of 1: the emulator's catalog of AWS-published managed policies has no entry for arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess, so IAM AttachRolePolicy refuses it as a nonexistent entity; the CDK bootstrap template's DeploymentActionRole can therefore never be created and `cdk bootstrap` exits 1, which blocks the whole cloudformation__dynamodb CDK-GSI deploy check before any CloudFormation or DynamoDB behaviour is exercised.
Failing check: cloudformation__dynamodb.deploy-cdk-table-with-gsi-returns-matching-items-from-query-on-the-index (1 check).

AWS: Smithy (iam, awsQuery, com.amazonaws.iam#AWSIdentityManagementV20100508) AttachRolePolicy takes RoleName (required, @length 1-64, @pattern ^[\w+=,.@-]+$) and PolicyArn (required, @length 20-2048) and returns an EMPTY output with HTTP 200 when the ARN names an existing attachable policy; its modeled errors are InvalidInput (400), LimitExceeded (409), NoSuchEntity (404), PolicyNotAttachable (400), UnmodifiableEntity (400) and ServiceFailure (500). The message text is recorded behavior only: NoSuchEntity carries the sentence `Policy <PolicyArn> does not exist or is not attachable.` — fixed text `Policy ` + ` does not exist or is not attachable.`, with the request's PolicyArn as its only variable part — and AWS reserves that refusal for an ARN that resolves to NO policy. AWSCloudFormationReadOnlyAccess IS a policy AWS publishes in the `aws` namespace at the root path (no /service-role/ segment), and it is one of the managed policies the CDK bootstrap template (CDKToolkit) attaches to its DeploymentActionRole. In AWS the attach answers 200, the AWS::IAM::Role reaches CREATE_COMPLETE, the toolkit stack reaches CREATE_COMPLETE and `cdk bootstrap` exits 0, after which this check's app stack deploys a table with a GSI and Query on that index returns exactly the items put under the index key.
Emulator: the attach answers HTTP 404 with error code NoSuchEntity and message `Policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist or is not attachable.`. CloudFormation's AWS::IAM::Role handler surfaces it as a resource failure with HandlerErrorCode NotFound and reason `Resource handler returned message: "Policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist or is not attachable. (Service: Iam, Status Code: 404, Request ID: <id>) (SDK Attempt Count: <n>)"`; the toolkit stack update fails on logical resource DeploymentActionRole with deploymentErrorCode 'IAMRole:NotFound' and the CLI exits 1. The check dies in its `_bootstrap` step with ``cdk bootstrap` exited 1`. The qualifier, toolkit stack name, request id and request token in the tail are per-run values; the policy ARN, the logical id DeploymentActionRole, the 404 status and the NoSuchEntity code are the requirement.
Why: a client relying on AWS's behavior cannot bootstrap a CDK environment at all, so no CDK-synthesised DynamoDB deployment is reachable; worse, the refusal misleads in the most damaging direction — a real, attachable AWS-published ARN is reported as nonexistent, so a correct template reads as if the caller mistyped the ARN.
Fix: the IAM AWS-managed-policy catalog that the attach path resolves against, and the AttachRolePolicy handler that consults it — the catalog must contain the published `aws`-namespace policies (including AWSCloudFormationReadOnlyAccess at the root path, alongside the other CDK bootstrap policies), and the handler must not report catalog-absence of a published policy as NoSuchEntity. Open issue 20261130T123411Z-cloudformation-iam-2-causes-the-aws-managed-policy.md describes this same catalog gap and open issues 20261130T143112Z-cloudformation-dynamodb-ssm-the-cdk-bootstrap-version-gate.md, 20261130T143536Z-cloudformation-dynamodb-lambda-sqs-cdk-bootstrap-fails-at.md, 20261130T143800Z-cloudformation-dynamodb-stepfunctions-cdk-bootstrap-cannot-complete-for-the-cdk-dynamodb.md and 20261130T144759Z-cloudformation-dynamodb-lambda-cloudformation-iam-21-further-cdk-checks-none-carried.md carry further replay keys for it, but NONE of them carries this check's key and the suite does not report this check owned, so none covers it; closing the catalog gap closes all of them.
Traces: cloudformation__dynamodb.deploy-cdk-table-with-gsi-returns-matching-items-from-query-on-the-index.

## Evidence
From one replay of simparity-behavioral-aws-v1 against the emulator built from this checkout: 2264/2506 passed (90.3%), 230 mismatched, 12 errored, 0 skipped, bootstrap_signal false. cloudformation and dynamodb both answer (cloudformation__dynamodb 18/27, dynamodb 1555/1609).

[mismatch] cloudformation__dynamodb.deploy-cdk-table-with-gsi-returns-matching-items-from-query-on-the-index
  check_cloudformation__dynamodb_deploy_cdk_table_with_gsi_returns_matching_items_from_query_on_the_index.py:162, in _bootstrap
    assert r.returncode == 0, (...)
  AssertionError: `cdk bootstrap` exited 1; output tail:
    ... deploymentErrorCode: 'IAMRole:NotFound'
    Resource updates failed:
    <toolkit-stack>/DeploymentActionRole  (AWS::IAM::Role DeploymentActionRole)
      Resource handler returned message: "Policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist or is not attachable. (Service: Iam, Status Code: 404, Request ID: <id>) (SDK Attempt Count: 1)" (RequestToken: <token>, HandlerErrorCode: NotFound)

Expected (AWS): iam AttachRolePolicy(RoleName=<DeploymentActionRole physical name>, PolicyArn='arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess') -> HTTP 200 with an empty body, the policy then listed by ListAttachedRolePolicies; AWS::IAM::Role CREATE_COMPLETE; toolkit stack CREATE_COMPLETE; `cdk bootstrap` exit 0; the check then proceeds to `cdk deploy`, Query on the table's GSI and `cdk destroy`.
Actual (emulator): HTTP 404, Error.Code 'NoSuchEntity', Error.Message 'Policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist or is not attachable.' (fixed text 'Policy ' / ' does not exist or is not attachable.' with the request's PolicyArn interpolated — AWS's wording for a genuinely absent policy, but the condition raising it is wrong); DeploymentActionRole create fails with HandlerErrorCode NotFound; `cdk bootstrap` exit 1; the check never reaches a DynamoDB assertion.

Model grounding — smithy_query on the iam model: AttachRolePolicy input {RoleName required @length 1-64 @pattern ^[\w+=,.@-]+$, PolicyArn required @length 20-2048}, output Unit, errors InvalidInput(400)/LimitExceeded(409)/NoSuchEntity(404)/PolicyNotAttachable(400)/UnmodifiableEntity(400)/ServiceFailure(500). No message text is modelled, so the quoted sentence is recorded behavior only.

## Steps to Reproduce
1. git_clone the repo, build and boot the emulator from the checkout, then replay simparity-behavioral-aws-v1.
2. Minimal reproduction without CDK: iam.CreateRole(RoleName='t-<unique>', AssumeRolePolicyDocument={Version:'2012-10-17',Statement:[{Effect:'Allow',Principal:{Service:'cloudformation.amazonaws.com'},Action:'sts:AssumeRole'}]}) — succeeds. Then iam.AttachRolePolicy(RoleName='t-<unique>', PolicyArn='arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess').
   Expected: HTTP 200, empty output; ListAttachedRolePolicies(RoleName='t-<unique>') then lists (arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess, AWSCloudFormationReadOnlyAccess).
   Observed: HTTP 404, NoSuchEntity, 'Policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist or is not attachable.'
3. Through CloudFormation: CreateStack with Capabilities=['CAPABILITY_IAM'] and one AWS::IAM::Role whose ManagedPolicyArns is ['arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess'].
   Expected: resource CREATE_COMPLETE, stack CREATE_COMPLETE.
   Observed: resource create fails with HandlerErrorCode NotFound and the 404 message above.
4. End to end: run `cdk bootstrap aws://<account>/<region> --qualifier <q>` for the check's app.
   Expected: exit 0, toolkit stack CREATE_COMPLETE.
   Observed: exit 1, failure on logical resource DeploymentActionRole with deploymentErrorCode 'IAMRole:NotFound'.
5. Re-replay cloudformation__dynamodb.deploy-cdk-table-with-gsi-returns-matching-items-from-query-on-the-index and confirm it passes. Note the fix unblocks a check body that has never run past its bootstrap step, so it may then reveal further assertions; those are separate findings, not this issue.
