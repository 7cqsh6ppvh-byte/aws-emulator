Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: apigateway__cloudformation.deploy-cdk-restapi-request-validator-model-rejects-invalid-body-test-invoke
Issue-Key: apigateway__cloudformation.deploy-cdk-restapi-request-validator-model-rejects-invalid-body-test-invoke|_run_cli#12|AssertionError|assert result.returncode == 0, (
Issue-Commit: b62be638b4c53dfa96eb24ee2bd0bc15fb9ea30f

# apigateway + cloudformation: the CDK RestApi request-validator check never starts — `cdk bootstrap` exits 1 because AttachRolePolicy answers 404 NoSuchEntity for arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess

> _Note: this issue was identified against the code base at commit `b62be638b4c53dfa96eb24ee2bd0bc15fb9ea30f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
AttachRolePolicy

## Description
ONE net-new root cause for this service heading.

Cause 1 of 1: the CDK bootstrap stack's DeploymentActionRole can never be created, because IAM AttachRolePolicy refuses the AWS-published managed policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess with HTTP 404 / NoSuchEntity. `cdk bootstrap` therefore exits 1 and the check's body (a CDK-deployed REST API whose RequestValidator + Model must reject an invalid body on TestInvokeMethod) never runs.
Failing check: apigateway__cloudformation.deploy-cdk-restapi-request-validator-model-rejects-invalid-body-test-invoke (1 check).

AWS: Smithy (iam, awsQuery, com.amazonaws.iam#AWSIdentityManagementV20100508): AttachRolePolicy input {RoleName required roleNameType @length 1-64 @pattern ^[\w+=,.@-]+$, PolicyArn required arnType @length 20-2048}, output Unit (empty, HTTP 200); modeled errors InvalidInput(400), LimitExceeded(409), NoSuchEntity(404), PolicyNotAttachable(400), UnmodifiableEntity(400), ServiceFailure(500). No message text is modeled, so the message is recorded behavior only: NoSuchEntity reads `Policy <PolicyArn> does not exist or is not attachable.` — fixed text `Policy ` + ` does not exist or is not attachable.` with the request's PolicyArn as the only variable part — and AWS raises it ONLY for an ARN that resolves to no policy. AWSCloudFormationReadOnlyAccess IS published by AWS in the `aws` namespace at the root path and is one of the five managed policies the CDK bootstrap template (CDKToolkit) attaches to its DeploymentActionRole, so in AWS the attach answers 200, the AWS::IAM::Role reaches CREATE_COMPLETE, the toolkit stack reaches CREATE_COMPLETE and `cdk bootstrap` exits 0.
Emulator: the attach answers HTTP 404 with code NoSuchEntity and message `Policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist or is not attachable.`; CloudFormation's AWS::IAM::Role handler surfaces it as a resource failure with HandlerErrorCode NotFound and ResourceStatusReason `Resource handler returned message: "Policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist or is not attachable. (Service: Iam, Status Code: 404, Request ID: <id>) (SDK Attempt Count: <n>)"`; the CDK CLI reports deploymentErrorCode 'IAMRole:NotFound' on logical resource DeploymentActionRole and exits 1. The check asserts `cdk bootstrap` returncode 0 and dies in its _bootstrap step.
Why: a client relying on AWS's behavior cannot bootstrap a CDK environment in this service at all, so no CDK-synthesised API Gateway deployment is reachable; and the refusal claims a real, attachable AWS-published ARN does not exist, which sends the caller looking for a typo in a correct template.
Fix: the IAM AWS-managed-policy catalog the attach path resolves against, and the AttachRolePolicy handler that consults it. Open issue 20261130T123411Z-cloudformation-iam-2-causes-the-aws-managed-policy.md describes the SAME catalog gap, but its trace_ids and Issue-Keys do NOT contain this check's replay key and the suite does not report this check owned, so it does not cover it; closing that issue will likely fix this one, and this check must be replayed to confirm it.
Traces: apigateway__cloudformation.deploy-cdk-restapi-request-validator-model-rejects-invalid-body-test-invoke.

## Evidence
One replay of simparity-behavioral-aws-v1 against the emulator built from this checkout: 1492/2813 passed (53.0%), 765 mismatched, 556 errored, 0 skipped, bootstrap_signal false. apigateway and cloudformation both answer (33/43 and 33/37 of their headings' checks pass).

[mismatch] apigateway__cloudformation.deploy-cdk-restapi-request-validator-model-rejects-invalid-body-test-invoke
  check_apigateway__cloudformation_deploy_cdk_restapi_request_validator_model_rejects_invalid_body_test_invoke.py:167 in _run_cli
  assert result.returncode == 0
  AssertionError: `cdk bootstrap` for qualifier '<q>' exited 1, expected 0; output tail:
    Resource updates failed:
    <toolkit-stack>/DeploymentActionRole  (AWS::IAM::Role DeploymentActionRole)
      Resource handler returned message: "Policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist or is
      not attachable. (Service: Iam, Status Code: 404, Request ID: <id>) (SDK Attempt Count: 1)" (RequestToken: <token>, HandlerErrorCode: NotFound)
    deploymentErrorCode: 'IAMRole:NotFound'

Expected (AWS): AttachRolePolicy(RoleName=<DeploymentActionRole physical name>, PolicyArn='arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess') -> HTTP 200, empty body; AWS::IAM::Role CREATE_COMPLETE; CDKToolkit CREATE_COMPLETE; `cdk bootstrap` exit 0.
Actual (emulator): HTTP 404, Error.Code NoSuchEntity, Error.Message 'Policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist or is not attachable.'; resource failure HandlerErrorCode NotFound; `cdk bootstrap` exit 1.
The qualifier, toolkit stack name, request id and request token are per-run values and are not part of the requirement; the policy ARN, the logical id DeploymentActionRole, the 404 status and the NoSuchEntity code are.

## Steps to Reproduce
1. git_clone the repo, build and boot the emulator from the checkout, then replay simparity-behavioral-aws-v1.
2. Minimal reproduction without CDK: iam.CreateRole(RoleName='t-<unique>', AssumeRolePolicyDocument={Version:'2012-10-17',Statement:[{Effect:'Allow',Principal:{Service:'cloudformation.amazonaws.com'},Action:'sts:AssumeRole'}]}), then iam.AttachRolePolicy(RoleName='t-<unique>', PolicyArn='arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess').
   Expected: HTTP 200, empty output; ListAttachedRolePolicies then lists AWSCloudFormationReadOnlyAccess.
   Observed: HTTP 404, NoSuchEntity, 'Policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist or is not attachable.'
3. End to end: run `cdk bootstrap aws://<account>/<region> --qualifier <q>` in the check's scratch app.
   Expected: exit 0 with CDKToolkit CREATE_COMPLETE.
   Observed: exit 1, failure on DeploymentActionRole with deploymentErrorCode 'IAMRole:NotFound'.
4. Re-replay apigateway__cloudformation.deploy-cdk-restapi-request-validator-model-rejects-invalid-body-test-invoke. Note the body of this check has never run past its bootstrap step, so it may then reveal further API Gateway assertions; those are separate findings, not this issue.
