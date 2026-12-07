Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__ecr__iam__s3__sqs__ssm__sts.cdk-bootstrap-deploy-without-execution-role-runs-as-the-session-tagged-deploy-role
Issue-Key: cloudformation__ecr__iam__s3__sqs__ssm__sts.cdk-bootstrap-deploy-without-execution-role-runs-as-the-session-tagged-deploy-role|_run_cdk#26|AssertionError|assert result.returncode == 0, (
Issue-Commit: 3d90268d0049b87ab90e11a45a5baa798cc5ca02

# cdk deploy without an execution role: the session-tagged bootstrap deploy-role is denied cloudformation:CreateChangeSet although its policy grants it, so the deploy exits 1

> _Note: this issue was identified against the code base at commit `3d90268d0049b87ab90e11a45a5baa798cc5ca02`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateChangeSet

## Description
One net-new root cause, grounded in the failing behavioral check listed under `### cloudformation__ecr__iam__s3__sqs__ssm__sts`.

Cause 1 of 1: when a stack artifact carries no cfn-execution-role, CloudFormation must act with the deploy role's own session; the emulator refuses that session cloudformation:CreateChangeSet on the stack it is deploying, even though the deploy role's policy grants it, so the deploy aborts after the template asset has already published.

AWS: recorded behavior only for the authorization decision — no Smithy model describes IAM evaluation. Smithy (cloudformation) models CreateChangeSet with required StackName and ChangeSetName (plus TemplateBody/TemplateURL, ChangeSetType, Parameters, Capabilities, RoleARN, ...) returning Id/StackId, and its only modeled errors are AlreadyExistsException (400), InsufficientCapabilitiesException (400) and LimitExceededException (400); an authorization refusal is therefore the service-common 403 AccessDenied, not a modeled error. `cdk bootstrap` creates the CDKToolkit stack whose `cdk-<qualifier>-deploy-role-<account>-<region>` is granted the CloudFormation stack actions (CreateChangeSet/ExecuteChangeSet/DescribeStacks/DescribeChangeSet/...) on `arn:aws:cloudformation:<region>:<account>:stack/<name>/*`; in this scenario that grant is gated on the session tag the CLI passes, `Condition: {"StringEquals": {"aws:PrincipalTag/Department": "Engineering"}}`. On AWS the CLI assumes the deploy role with Tags=[{Key: Department, Value: Engineering}], the condition is satisfied from the session's principal tags, CreateChangeSet is ALLOWED and `cdk deploy --require-approval=never` exits 0 with the queue stack created.

Emulator: the call is DENIED after the template asset publishes. The CLI prints `User: arn:aws:sts::<account>:assumed-role/cdk-<qualifier>-deploy-role-<account>-<region>/aws-cdk-mockforge is not authorized to perform: cloudformation:CreateChangeSet on resource: arn:aws:cloudformation:<region>:<account>:stack/<stack-name>/* because no identity-based policy allows the cloudformation:CreateChangeSet action` and exits 1 instead of 0. The fixed text (`is not authorized to perform:`, `on resource:`, `because no identity-based policy allows the <action> action`) is AWS's wording for an AccessDenied of this shape; the variable parts (assumed-role ARN, qualifier, account, region, stack ARN pattern, action) come from the request and the emulator's state. The wording is right, the DECISION is wrong.

Hypothesis (neither the model nor the recording states the mechanism): the session tags the CLI passes to AssumeRole never populate the aws:PrincipalTag condition context, so the deploy role's conditioned grant can never evaluate true and the authorizer concludes no policy allows the action. The open issue `20261027T130805Z-sts-5-net-new-behavioral-root-causes-temporary.md` describes that mechanism for sts; it does not cover this check (the suite does not report it as owned) and the refusal here is CloudFormation's. The fixed issue `20261106T070552Z-cloudformation-3-net-new-causes-the-cdk-bootstrap.md` addressed the same class of denial for a different role and action (file-publishing-role / s3:ListBucket) under the `cloudformation` heading.

Why: no CDK deployment that relies on the deploy role's own session (any stack synthesized without a cfn-execution-role, which is the documented way to deploy with a restricted deploy role and session tags) can reach CloudFormation at all. The asset is published and then the deploy dies, leaving a half-populated staging bucket and no stack; a client that follows AWS's documented bootstrap-and-deploy flow is refused where AWS succeeds.

Fix: the IAM authorization evaluation for an assumed-role session — population of the aws:PrincipalTag condition context from AssumeRole session tags (and resolution of the deploy role's inline grant) in the authorizer that gates the CloudFormation control-plane handlers.

Traces: cloudformation__ecr__iam__s3__sqs__ssm__sts.cdk-bootstrap-deploy-without-execution-role-runs-as-the-session-tagged-deploy-role.

## Evidence
Expected (AWS): `cdk deploy --require-approval=never` exits 0; the session-tagged deploy role is authorized for cloudformation:CreateChangeSet on `arn:aws:cloudformation:<region>:<account>:stack/<stack>/*` and the change set is created and executed.

Actual (emulator): AssertionError: `cdk deploy --require-approval=never` exited 1, expected 0; output tail: `... success: Published <stack> Template (current_account-current_region-8d82ecb0)` / `<stack>: creating CloudFormation changeset...` / `User: arn:aws:sts::000000000000:assumed-role/cdk-q16c1c582c-deploy-role-000000000000-us-west-2/aws-cdk-mockforge is not authorized to perform: cloudformation:CreateChangeSet on resource: arn:aws:cloudformation:us-west-2:000000000000:stack/sim2real-cdksqs-c8c8172125f8/* because no identity-based policy allows the cloudformation:CreateChangeSet action`. (Account, region, qualifier and stack name are per-run values; the requirement is the allow decision and a 200 CreateChangeSet response carrying Id/StackId.)

## Steps to Reproduce
1. `cdk bootstrap --qualifier <q>` against the emulator so `cdk-<q>-deploy-role-<account>-<region>` exists with the CloudFormation stack grant gated on `aws:PrincipalTag/Department == Engineering`.
2. Synthesize a stack with `DefaultStackSynthesizer(deploy_role_additional_options={"Tags": [{"Key": "Department", "Value": "Engineering"}]})` and strip `cloudFormationExecutionRoleArn` from the synthesized stack artifact, so CloudFormation must act with the deploy role's own session.
3. Run `cdk deploy --require-approval=never --ci --no-color`.
4. AWS: exits 0, stack created. Emulator: publishes the template asset and then exits 1 with the cloudformation:CreateChangeSet denial above.
5. Equivalently: sts.AssumeRole on the deploy role with Tags=[{Department: Engineering}], then cloudformation.CreateChangeSet(StackName=<stack>, ChangeSetName=<name>, TemplateURL=<published template>) with those credentials — AWS answers 200, the emulator refuses with 403 AccessDenied.
Replay: cloudformation__ecr__iam__s3__sqs__ssm__sts.cdk-bootstrap-deploy-without-execution-role-runs-as-the-session-tagged-deploy-role
