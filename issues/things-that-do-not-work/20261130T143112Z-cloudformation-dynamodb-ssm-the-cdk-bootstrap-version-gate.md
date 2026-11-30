Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__dynamodb__ssm.cdk-bootstrap-version-gate-blocks-deploy-until-rebootstrapped
Issue-Key: cloudformation__dynamodb__ssm.cdk-bootstrap-version-gate-blocks-deploy-until-rebootstrapped|_bootstrap#21|AssertionError|assert result.returncode == 0, (
Issue-Commit: 1a9ff27f41ce31e6501df9f2c634905f51cd2986

# cloudformation__dynamodb__ssm: the CDK bootstrap-version gate check never starts — IAM has no AWSCloudFormationReadOnlyAccess managed policy, so `cdk bootstrap` rolls back at DeploymentActionRole

> _Note: this issue was identified against the code base at commit `1a9ff27f41ce31e6501df9f2c634905f51cd2986`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
AttachRolePolicy

## Description
Cause 1 of 1: the AWS-managed policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist in the emulator's IAM managed-policy catalog, so the CDK toolkit stack's DeploymentActionRole cannot be created and `cdk bootstrap` exits 1.
AWS: IAM publishes AWSCloudFormationReadOnlyAccess as an AWS-managed policy at the fixed ARN arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess; it exists in every commercial account and is attachable. Smithy com.amazonaws.iam AttachRolePolicy(RoleName required, PolicyArn required) answers 200 with an empty body for an attachable policy and raises NoSuchEntityException (httpError 404) only for an ARN that names no policy. The modern CDK bootstrap template lists that ARN in the ManagedPolicyArns of its DeploymentActionRole, so AWS::IAM::Role DeploymentActionRole creates, the toolkit stack reaches CREATE_COMPLETE, and the /cdk-bootstrap/<qualifier>/version SSM parameter is written.
Emulator: AttachRolePolicy answers 404 NoSuchEntity for that ARN, so the AWS::IAM::Role resource provider fails the resource with HandlerErrorCode NotFound and the message `Policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist or is not attachable. (Service: Iam, Status Code: 404, Request ID: <request id>)`; the toolkit stack rolls back with deploymentErrorCode 'IAMRole:NotFound' and `cdk bootstrap` exits 1 (observed with custom template=False, force=False). `Policy <policy arn> does not exist or is not attachable.` is the fixed text with the ARN taken from the request; the request id is a per-run value.
Why: the bootstrap-version gate itself — `cdk deploy` refusing while /cdk-bootstrap/<qualifier>/version is below the app's requiresBootstrapStackVersion, then succeeding after a re-bootstrap — can never be exercised, because the first bootstrap that would write that version parameter fails.
Fix: the iam crate's AWS-managed-policy catalog — the data AttachRolePolicy/AttachUserPolicy/GetPolicy resolve `aws`-managed policy ARNs against — must carry AWSCloudFormationReadOnlyAccess. Open issue 20261130T123411Z-cloudformation-iam-2-causes-the-aws-managed-policy.md records this same missing-policy root cause and owns the checks it names; it does not carry this check.
Traces: cloudformation__dynamodb__ssm.cdk-bootstrap-version-gate-blocks-deploy-until-rebootstrapped.

## Evidence
Expected (AWS): `cdk bootstrap` exits 0, the toolkit stack reaches CREATE_COMPLETE and ssm.GetParameter(Name='/cdk-bootstrap/<qualifier>/version') returns the template version.
Actual (emulator): `[mismatch] cloudformation__dynamodb__ssm.cdk-bootstrap-version-gate-blocks-deploy-until-rebootstrapped — File "...", line 223, in _bootstrap / AssertionError: `cdk bootstrap` for qualifier '<q>' (custom template=False, force=False) exited 1, expected 0. Output tail: '... deploymentErrorCode: 'IAMRole:NotFound' ... <toolkit stack>/DeploymentActionRole (AWS::IAM::Role DeploymentActionRole) Resource handler returned message: "Policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist or is not attachable. (Service: Iam, Status Code: 404, Request ID: <id>)" (RequestToken: <token>, HandlerErrorCode: NotFound)'`.

## Steps to Reproduce
1. iam.AttachRolePolicy(RoleName=<any existing role>, PolicyArn='arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess') — observed 404 NoSuchEntity; expected 200 with an empty body.
2. Equivalently, run `cdk bootstrap --qualifier <q> --toolkit-stack-name <stack> --ci --no-version-reporting --no-notices aws://<account>/<region>` — observed exit 1 with the DeploymentActionRole failure above; expected exit 0, a CREATE_COMPLETE toolkit stack and an SSM parameter /cdk-bootstrap/<q>/version.
