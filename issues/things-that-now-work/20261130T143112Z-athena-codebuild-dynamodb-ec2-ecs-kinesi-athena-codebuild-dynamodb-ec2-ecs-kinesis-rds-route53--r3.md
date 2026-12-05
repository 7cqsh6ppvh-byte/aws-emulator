Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: athena__codebuild__dynamodb__ec2__ecs__kinesis__rds__route53__s3__sqs__ssm.cdk-storage-estate-two-regions-serves-and-destroys
Issue-Key: athena__codebuild__dynamodb__ec2__ecs__kinesis__rds__route53__s3__sqs__ssm.cdk-storage-estate-two-regions-serves-and-destroys|_run_cli#12|AssertionError|assert result.returncode == 0, (
Issue-Commit: 1a9ff27f41ce31e6501df9f2c634905f51cd2986

# athena__codebuild__dynamodb__ec2__ecs__kinesis__rds__route53__s3__sqs__ssm: the two-region CDK storage estate cannot start — IAM has no AWSCloudFormationReadOnlyAccess managed policy, so `cdk bootstrap` rolls back at DeploymentActionRole

> _Note: this issue was identified against the code base at commit `1a9ff27f41ce31e6501df9f2c634905f51cd2986`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
AttachRolePolicy

## Description
Cause 1 of 1: the AWS-managed policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist in the emulator's IAM managed-policy catalog, so the CDK toolkit stack's DeploymentActionRole cannot be created and `cdk bootstrap` exits 1 in every region it is run for.
AWS: IAM publishes AWSCloudFormationReadOnlyAccess as an AWS-managed policy at the fixed ARN arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess; it exists in every commercial account and is attachable, and because managed-policy ARNs under the `aws` account are global it resolves identically in every region. Smithy com.amazonaws.iam AttachRolePolicy(RoleName required, PolicyArn required) answers 200 with an empty body for an attachable policy and raises NoSuchEntityException (httpError 404) only for an ARN that names no policy. The modern CDK bootstrap template lists that ARN in the ManagedPolicyArns of its DeploymentActionRole, so the toolkit stack reaches CREATE_COMPLETE.
Emulator: AttachRolePolicy answers 404 NoSuchEntity for that ARN, so AWS::IAM::Role DeploymentActionRole fails with HandlerErrorCode NotFound and the message `Policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist or is not attachable. (Service: Iam, Status Code: 404, Request ID: <request id>)`; the environment reports `Environment aws://<account>/<region> failed bootstrapping: DeploymentError` and the CLI exits 1 — observed for both of the two regions the estate bootstraps. `Policy <policy arn> does not exist or is not attachable.` is the fixed text with the ARN from the request; the request id is a per-run value.
Why: the whole multi-region storage estate (Athena, DynamoDB, Kinesis, RDS, Route 53, S3, SQS, ECS, CodeBuild resources) is never deployed, served or destroyed, because bootstrapping fails in both regions before any stack is attempted.
Fix: the iam crate's AWS-managed-policy catalog — the data AttachRolePolicy/AttachUserPolicy/GetPolicy resolve `aws`-managed policy ARNs against — must carry AWSCloudFormationReadOnlyAccess, in every region. Open issue 20261130T123411Z-cloudformation-iam-2-causes-the-aws-managed-policy.md records this same missing-policy root cause and owns the checks it names; it does not carry this check.
Traces: athena__codebuild__dynamodb__ec2__ecs__kinesis__rds__route53__s3__sqs__ssm.cdk-storage-estate-two-regions-serves-and-destroys.

## Evidence
Expected (AWS): `cdk bootstrap` exits 0 for both environments, because iam.AttachRolePolicy(PolicyArn='arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess') answers 200 in each region.
Actual (emulator): `[mismatch] athena__codebuild__dynamodb__ec2__ecs__kinesis__rds__route53__s3__sqs__ssm.cdk-storage-estate-two-regions-serves-and-destroys — AssertionError: `cdk bootstrap` for qualifier '<q>' exited 1, expected 0; output tail: '...icy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist or is not attachable. (Service: Iam, Status Code: 404, Request ID: <id>)" (RequestToken: <token>, HandlerErrorCode: NotFound) ❌ Environment aws://<account>/<region> failed bootstrapping: DeploymentError: Resource updates failed: <toolkit stack>/DeploymentActionRole (AWS::IAM::Role DeploymentActionRole) ... deploymentErrorCode: 'IAMRole:NotFound''`.

## Steps to Reproduce
1. iam.AttachRolePolicy(RoleName=<any existing role>, PolicyArn='arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess') — observed 404 NoSuchEntity; expected 200 with an empty body. Repeat against a second region's endpoint — same result.
2. Equivalently, run `cdk bootstrap --qualifier <q> --toolkit-stack-name <stack> --ci --no-version-reporting --no-notices aws://<account>/<region-a> aws://<account>/<region-b>` — observed exit 1 with the DeploymentActionRole failure above for the environment; expected exit 0 and CREATE_COMPLETE toolkit stacks in both regions.
