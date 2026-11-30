Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__secretsmanager__ssm.cdk-deploy-generated-secret-and-tagged-parameter-read-back-then-destroyed
Issue-Key: cloudformation__secretsmanager__ssm.cdk-deploy-generated-secret-and-tagged-parameter-read-back-then-destroyed|_bootstrap#15|AssertionError|assert r.returncode == 0, (
Issue-Commit: 1a9ff27f41ce31e6501df9f2c634905f51cd2986

# cloudformation__secretsmanager__ssm: the CDK generated-secret deploy never starts — IAM has no AWSCloudFormationReadOnlyAccess managed policy, so `cdk bootstrap` rolls back at DeploymentActionRole

> _Note: this issue was identified against the code base at commit `1a9ff27f41ce31e6501df9f2c634905f51cd2986`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
AttachRolePolicy

## Description
Cause 1 of 1: the AWS-managed policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist in the emulator's IAM managed-policy catalog, so the CDK toolkit stack's DeploymentActionRole cannot be created and `cdk bootstrap` exits 1.
AWS: IAM publishes AWSCloudFormationReadOnlyAccess as an AWS-managed policy at the fixed ARN arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess; it exists in every commercial account and is attachable. Smithy com.amazonaws.iam AttachRolePolicy(RoleName required, PolicyArn required) answers 200 with an empty body for an attachable policy and raises NoSuchEntityException (httpError 404) only for an ARN that names no policy. The modern CDK bootstrap template lists that ARN in the ManagedPolicyArns of its DeploymentActionRole, so AWS::IAM::Role DeploymentActionRole creates and the toolkit stack reaches CREATE_COMPLETE.
Emulator: AttachRolePolicy answers 404 NoSuchEntity for that ARN, so the AWS::IAM::Role resource provider fails the resource with HandlerErrorCode NotFound and the message `Policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist or is not attachable. (Service: Iam, Status Code: 404, Request ID: <request id>)`; the toolkit stack rolls back with deploymentErrorCode 'IAMRole:NotFound' and `cdk bootstrap` exits 1. `Policy <policy arn> does not exist or is not attachable.` is the fixed text with the ARN taken from the request; the request id is a per-run value.
Why: the behaviour this check exercises — a CDK-deployed generated SecretsManager secret and a tagged SSM StringParameter read back through GetSecretValue/GetParameter/ListTagsForResource and then destroyed — is never reached, so no CDK-managed secret or parameter can be deployed at all.
Fix: the iam crate's AWS-managed-policy catalog — the data AttachRolePolicy/AttachUserPolicy/GetPolicy resolve `aws`-managed policy ARNs against — must carry AWSCloudFormationReadOnlyAccess. Open issue 20261130T123411Z-cloudformation-iam-2-causes-the-aws-managed-policy.md records this same missing-policy root cause and owns the checks it names; it does not carry this check.
Traces: cloudformation__secretsmanager__ssm.cdk-deploy-generated-secret-and-tagged-parameter-read-back-then-destroyed.

## Evidence
Expected (AWS): `cdk bootstrap` exits 0 and the toolkit stack reaches CREATE_COMPLETE, after which `cdk deploy` creates the secret and parameter.
Actual (emulator): `[mismatch] cloudformation__secretsmanager__ssm.cdk-deploy-generated-secret-and-tagged-parameter-read-back-then-destroyed — File "...", line 151, in _bootstrap / AssertionError: cdk bootstrap failed rc=1: '... deploymentErrorCode: 'IAMRole:NotFound' ... Resource updates failed: <toolkit stack>/DeploymentActionRole (AWS::IAM::Role DeploymentActionRole) Resource handler returned message: "Policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist or is not attachable. (Service: Iam, Status Code: 404, Request ID: <id>)" (RequestToken: <token>, HandlerErrorCode: NotFound)'`.

## Steps to Reproduce
1. iam.AttachRolePolicy(RoleName=<any existing role>, PolicyArn='arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess') — observed 404 NoSuchEntity; expected 200 with an empty body.
2. Equivalently, run `cdk bootstrap --qualifier <q> --toolkit-stack-name <stack> --ci --no-version-reporting --no-notices aws://<account>/<region>` — observed exit 1 with the DeploymentActionRole failure above; expected exit 0 and a CREATE_COMPLETE toolkit stack.
