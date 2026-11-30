Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__lambda__stepfunctions.deploy-cdk-lambda-invoke-task-ends-execution-succeeded-with-function-output cloudformation__lambda__stepfunctions.deploy-cdk-state-machine-lambda-invoke-denied-fails
Issue-Key: cloudformation__lambda__stepfunctions.deploy-cdk-lambda-invoke-task-ends-execution-succeeded-with-function-output|_bootstrap#13|AssertionError|assert result.returncode == 0, (
Issue-Key: cloudformation__lambda__stepfunctions.deploy-cdk-state-machine-lambda-invoke-denied-fails|_bootstrap#19|AssertionError|assert r.returncode == 0, f"cdk bootstrap failed rc={r.returncode}: {(r.stdout + r.stderr)[-800:]!r}"
Issue-Commit: daeccd6501a5adfec414656c50fc68e2a8ca67b7

# cdk bootstrap cannot complete for the CDK Lambda/Step Functions deploy checks: IAM AttachRolePolicy answers 404 NoSuchEntity for arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess

> _Note: this issue was identified against the code base at commit `daeccd6501a5adfec414656c50fc68e2a8ca67b7`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
AttachRolePolicy

## Description
Cause 1 of 1: the emulator's IAM AWS-managed-policy catalog does not contain AWSCloudFormationReadOnlyAccess, so attaching it to a role is refused with a not-found and every `cdk bootstrap` fails while creating the toolkit stack's DeploymentActionRole. Both CDK-deployed LambdaInvoke-task checks abort in their _bootstrap step and never reach the Lambda/Step Functions behavior they test.

AWS: iam:AttachRolePolicy with PolicyArn = arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess succeeds and returns an empty 200 body. Smithy (service-com-amazonaws-iam-awsidentitymanagementv20100508): AttachRolePolicy input RoleName (roleNameType, required, length 1..64) and PolicyArn (arnType, required, length 20..2048); modeled errors NoSuchEntityException (httpError 404, awsQueryError NoSuchEntity), PolicyNotAttachableException (400), InvalidInputException (400), LimitExceededException (409), UnmodifiableEntityException (400), ServiceFailureException (500). NoSuchEntity is correct only when the PolicyArn names no policy; AWSCloudFormationReadOnlyAccess is a published AWS-managed policy present and attachable in every account.

Emulator: the attach is refused with HTTP 404, code NoSuchEntity and the message whose fixed text is "Policy <policy-arn> does not exist or is not attachable." (variable part: the PolicyArn from the request). CloudFormation's AWS::IAM::Role handler surfaces it as `Resource handler returned message: "Policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist or is not attachable. (Service: Iam, Status Code: 404, Request ID: <id>)" (RequestToken: <token>, HandlerErrorCode: NotFound)`; the resource fails, the toolkit stack rolls back and the CDK CLI exits 1 with deploymentErrorCode 'IAMRole:NotFound'.

Why: no CDK application can be bootstrapped or deployed against this emulator, and no role can be granted an AWS-managed policy by its published ARN. The refusal claims a policy AWS publishes does not exist, so a client misreads a missing catalog entry as a template error.

Fix: the IAM service's AWS-managed-policy catalog (seed data behind GetPolicy / ListPolicies Scope=AWS and the attachability check in AttachRolePolicy / AttachUserPolicy / AttachGroupPolicy) must contain AWSCloudFormationReadOnlyAccess with its published document; the CloudFormation AWS::IAM::Role handler's ManagedPolicyArns path then completes. The 404/NoSuchEntity wording is correct for a genuinely absent policy and needs no change.

Adjacent OPEN issues reporting the same cause for other service buckets, none of which covers these two checks: 20261130T131047Z-cloudformation-customer-profiles-ecs-iot-iam-attachrolepolicy-answers-404-nosuchentity-for-the-published.md, 20261130T123411Z-cloudformation-iam-2-causes-the-aws-managed-policy.md, 20261130T123441Z-cloudformation-kms-s3-cdk-bootstrap-cannot-be-completed.md, 20261130T132308Z-cloudformation-sns-sqs-cdk-deploy-checks-are-blocked-the-aws-iam.md.

Traces: cloudformation__lambda__stepfunctions.deploy-cdk-lambda-invoke-task-ends-execution-succeeded-with-function-output, cloudformation__lambda__stepfunctions.deploy-cdk-state-machine-lambda-invoke-denied-fails.

## Evidence
deploy-cdk-lambda-invoke-task-ends-execution-succeeded-with-function-output (_bootstrap):
AssertionError: `cdk bootstrap` for qualifier '<qualifier>' exited 1, expected 0. Output tail: ... Resource updates failed: <toolkit-stack>/DeploymentActionRole (AWS::IAM::Role DeploymentActionRole) Resource handler returned message: "Policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist or is not attachable. (Service: Iam, Status Code: 404, Request ID: <id>)" (RequestToken: <token>, HandlerErrorCode: NotFound) ... deploymentErrorCode: 'IAMRole:NotFound'

deploy-cdk-state-machine-lambda-invoke-denied-fails (_bootstrap):
AssertionError: cdk bootstrap failed rc=1: ... <toolkit-stack>/DeploymentActionRole (AWS::IAM::Role DeploymentActionRole) Resource handler returned message: "Policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist or is not attachable. (Service: Iam, Status Code: 404, Request ID: <id>)" ... HandlerErrorCode: NotFound

Expected: AttachRolePolicy(PolicyArn='arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess') returns 200; the role resource reaches CREATE_COMPLETE and `cdk bootstrap` exits 0.
Actual: HTTP 404 / NoSuchEntity with message "Policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist or is not attachable."

Fixed text: "Policy " + <PolicyArn> + " does not exist or is not attachable."; the PolicyArn is the only variable part. Qualifiers, stack names, Request IDs and RequestTokens shown are per-run values.

## Steps to Reproduce
1. iam.create_role(RoleName='r', AssumeRolePolicyDocument=<any trust policy>).
2. iam.attach_role_policy(RoleName='r', PolicyArn='arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess').
   Expected: 200, empty body.
   Actual: 404, Code 'NoSuchEntity', Message 'Policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist or is not attachable.'
3. iam.get_policy / iam.list_policies(Scope='AWS') — the policy is absent from the catalog.
4. Run `cdk bootstrap aws://<account>/<region>`: the toolkit stack's DeploymentActionRole fails with HandlerErrorCode NotFound, the CLI exits 1, and the subsequent `cdk deploy` of the LambdaInvoke state machine never runs.

Or replay the check ids in trace_ids.
