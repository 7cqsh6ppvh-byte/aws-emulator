Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__s3.cdk-gc-created-buffer-days-protects-a-freshly-isolated-asset-from-deletion cloudformation__s3.cdk-gc-tags-the-unused-asset-isolated-and-deletes-it-while-the-referenced-one-stays cloudformation__s3.cdk-publish-assets-uploads-without-a-stack-then-deploy-skips-the-reupload cloudformation__s3.deploy-cdk-bucket-deployment-denied-put-blocks-create-and-lands-nothing cloudformation__s3.deploy-cdk-bucket-deployment-lands-prunes-and-retains-on-destroy
Issue-Key: cloudformation__s3.cdk-gc-created-buffer-days-protects-a-freshly-isolated-asset-from-deletion|_bootstrap#15|AssertionError|assert result.returncode == 0, (
Issue-Key: cloudformation__s3.cdk-gc-tags-the-unused-asset-isolated-and-deletes-it-while-the-referenced-one-stays|_bootstrap#15|AssertionError|assert result.returncode == 0, (
Issue-Key: cloudformation__s3.cdk-publish-assets-uploads-without-a-stack-then-deploy-skips-the-reupload|_bootstrap#16|AssertionError|assert result.returncode == 0, (
Issue-Key: cloudformation__s3.deploy-cdk-bucket-deployment-denied-put-blocks-create-and-lands-nothing|_bootstrap#21|AssertionError|assert result.returncode == 0, (
Issue-Key: cloudformation__s3.deploy-cdk-bucket-deployment-lands-prunes-and-retains-on-destroy|_bootstrap#25|AssertionError|assert result.returncode == 0, (
Issue-Commit: 1f60444ea2054abf0b059236db9be52c89080c5e

# cloudformation__s3: all five CDK asset checks are unrunnable — IAM has no AWSCloudFormationReadOnlyAccess managed policy, so the toolkit stack's DeploymentActionRole fails and `cdk bootstrap` exits 1

> _Note: this issue was identified against the code base at commit `1f60444ea2054abf0b059236db9be52c89080c5e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
AttachRolePolicy

## Description
Cause 1 of 1: the AWS-managed-policy catalog does not contain arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess, so the CDK bootstrap template's DeploymentActionRole cannot be created and every CDK-based cloudformation__s3 asset check dies before its first assertion.

AWS: `arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess` is a published AWS managed policy. AttachRolePolicy (and the AWS::IAM::Role handler's ManagedPolicyArns) accept it and return 200; NoSuchEntity (HTTP 404) is reserved for an ARN that names no existing policy. The CDK bootstrap template (`CDKToolkit`) attaches exactly this ARN to its `DeploymentActionRole`, so `cdk bootstrap` creates the toolkit stack to CREATE_COMPLETE and exits 0.

Emulator: IAM answers 404 for that ARN, and the CloudFormation AWS::IAM::Role resource handler surfaces it as a resource-handler failure. The toolkit stack update fails on the `DeploymentActionRole` resource with:

  Resource handler returned message: "Policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist or is not attachable. (Service: Iam, Status Code: 404, Request ID: <request id>) (SDK Attempt Count: 1)" (RequestToken: <token>, HandlerErrorCode: NotFound)

and `cdk bootstrap` exits 1 with deploymentErrorCode 'IAMRole:NotFound'. The fixed text is `Policy <policy arn> does not exist or is not attachable.`; the policy ARN comes from the request and the request id / request token are per-run values.

Why: no customer can use the CDK against this emulator at all — bootstrap is the first command of every CDK workflow. For this service grouping it means none of the S3 asset behaviours CDK owns (asset publishing, content-addressing, `cdk gc` tag/delete passes, BucketDeployment landing/pruning/retention, denied-PUT rollback) can be exercised, so five checks report a bootstrap failure instead of an S3 verdict.

Why this is not already covered: the same root cause is filed for other service groupings (20261130T123411Z-cloudformation-iam-2-causes-the-aws-managed-policy.md, 20261130T143536Z-cloudformation-lambda-s3-sqs-cdk-bootstrap-fails-at.md, 20261130T144759Z-cloudformation-dynamodb-lambda-cloudformation-iam-21-further-cdk-checks-none-carried.md and others). None of them carries the replay key of any of the five cloudformation__s3 checks below, so those five would be closed unrun.

Fix: IAM's AWS-managed-policy catalog and AttachRolePolicy / AWS::IAM::Role ManagedPolicyArns validation — the published AWSCloudFormationReadOnlyAccess policy must resolve and attach.

Traces: the five cloudformation__s3 CDK checks listed in trace_ids, all failing with the identical DeploymentActionRole message.

## Evidence
Expected (AWS): `cdk bootstrap` for a fresh qualifier exits 0 and the toolkit stack reaches CREATE_COMPLETE, with DeploymentActionRole carrying arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess.

Actual (emulator), identical across all five checks (ids/tokens differ per run):

  AssertionError: `cdk bootstrap` for qualifier 'q75d8d431c' exited 1, expected 0; output tail:
  ... deploymentErrorCode: 'IAMRole:NotFound'
  Resource updates failed:
  sim2real-cdktk-<hash>/DeploymentActionRole  (AWS::IAM::Role DeploymentActionRole)
    Resource handler returned message: "Policy arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess does not exist or is not attachable. (Service: Iam, Status Code: 404, Request ID: <id>) (SDK Attempt Count: 1)" (RequestToken: <token>, HandlerErrorCode: NotFound)

The status/code pair is HTTP 404 / NoSuchEntity from IAM where AWS returns 200.

## Steps to Reproduce
1. iam.AttachRolePolicy(RoleName=<any role>, PolicyArn="arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess") — AWS returns 200; the emulator answers 404.
2. Equivalently: run `cdk bootstrap aws://<account>/<region> --qualifier <q> --toolkit-stack-name <name>` (the CDK bootstrap template attaches that ARN to DeploymentActionRole). AWS exits 0; the emulator rolls the toolkit stack back and the CLI exits 1 with HandlerErrorCode: NotFound.
3. Any subsequent `cdk deploy` / `cdk publish-assets` / `cdk gc` in that account then cannot run.
