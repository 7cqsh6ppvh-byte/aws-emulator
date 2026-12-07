Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__ec2__ecr__iam__lambda__logs__s3__ssm.cdk-bootstrap-session-tags-unlock-lookup-deploy-and-asset-publishing
Issue-Key: cloudformation__ec2__ecr__iam__lambda__logs__s3__ssm.cdk-bootstrap-session-tags-unlock-lookup-deploy-and-asset-publishing|_run_cdk#30|AssertionError|assert result.returncode == 0, (
Issue-Commit: 3d90268d0049b87ab90e11a45a5baa798cc5ca02

# cdk deploy with session tags: the bootstrap lookup-role is denied ec2:DescribeVpcs although its attached policy grants it, so synthesis fails and nothing is deployed

> _Note: this issue was identified against the code base at commit `3d90268d0049b87ab90e11a45a5baa798cc5ca02`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeVpcs

## Description
One net-new root cause, grounded in the failing behavioral check listed under `### cloudformation__ec2__ecr__iam__lambda__logs__s3__ssm`.

Cause 1 of 1: an assumed `cdk-<qualifier>-lookup-role-<account>-<region>` session is refused ec2:DescribeVpcs even though the role carries a read-only grant for it, so a CDK app that performs a VPC context lookup cannot synthesize or deploy.

AWS: recorded behavior only for the authorization decision — no Smithy model describes IAM evaluation. Smithy (ec2) models DescribeVpcs with input Filters/VpcIds/NextToken/MaxResults/DryRun and output Vpcs/NextToken, and declares NO modeled errors, so an authorization refusal is the service-common EC2 query refusal (HTTP 403, code UnauthorizedOperation). `cdk bootstrap` creates the CDKToolkit stack whose lookup role is attached a read-only grant (arn:aws:iam::aws:policy/ReadOnlyAccess plus the template's inline statements); in this scenario the grant is additionally gated on the session tag the CLI passes, `Condition: {"StringEquals": {"aws:PrincipalTag/Department": "Engineering"}}`. On AWS the CLI assumes that role with Tags=[{Key: Department, Value: Engineering}], the condition is satisfied from the session's principal tags, ec2:DescribeVpcs is ALLOWED (HTTP 200 with the VPC set), `Vpc.from_lookup` resolves and `cdk deploy --require-approval=never` exits 0.

Emulator: the call is DENIED. The CDK CLI prints `ERROR You are not authorized to perform this operation. User: arn:aws:sts::<account>:assumed-role/cdk-<qualifier>-lookup-role-<account>-<region>/aws-cdk-mockforge is not authorized to perform: ec2:DescribeVpcs because no identity-based policy allows the ec2:DescribeVpcs action (Construct Annotations)`, raises `Rule Annotation::error-annotation` on the stack, reports `Synthesis finished with errors` and `cdk deploy --require-approval=never` exits 1 instead of 0. In that message the fixed text is `You are not authorized to perform this operation.` / `is not authorized to perform:` / `because no identity-based policy allows the <action> action`, and the variable parts (the assumed-role ARN, the qualifier, the account, the region, the action name) come from the request and the emulator's state — the wording is right, the DECISION is wrong.

Hypothesis (neither the model nor the recording states the mechanism): the role's grant is not reaching the authorizer — either because the attached AWS-managed policy (ReadOnlyAccess) carries no document in the emulator's managed-policy catalog, or because the session tags passed to AssumeRole never populate aws:PrincipalTag so the condition on the grant can never evaluate true. The open issue `20261027T130805Z-sts-5-net-new-behavioral-root-causes-temporary.md` describes that second mechanism for sts, and `20261115T003554Z-cloudformation-ec2-ecr-iam-lambda-logs-s-iam-simulateprincipalpolicy-answers-501-notimplemented-for-an-aws.md` records that AWS-managed policy documents are missing from the catalog; neither covers this check (the suite does not report it as owned, and this failure is a denied EC2 lookup during synthesis, past the SimulatePrincipalPolicy call that issue is about). The earlier fixed issue `20261106T070552Z-cloudformation-3-net-new-causes-the-cdk-bootstrap.md` fixed the same class of denial for a different role and action (file-publishing-role / s3:ListBucket) under the `cloudformation` heading; the lookup role's ec2:DescribeVpcs is still refused.

Why: every CDK app that uses context lookups (ec2.Vpc.from_lookup and friends) is unusable against the emulator — synthesis itself fails, so no stack, no asset publishing and no deployed resource is ever reached. A client that bootstraps and deploys exactly as AWS documents gets a hard failure where AWS succeeds, and an operator debugging it is told the role has no policy granting the action when it does.

Fix: the IAM authorization evaluation for an assumed-role session (resolution of attached AWS-managed policy documents and population of the aws:PrincipalTag condition context from AssumeRole session tags), and/or the lookup-role statements the CDKToolkit bootstrap template provisions.

Traces: cloudformation__ec2__ecr__iam__lambda__logs__s3__ssm.cdk-bootstrap-session-tags-unlock-lookup-deploy-and-asset-publishing.

## Evidence
Expected (AWS): `cdk deploy --require-approval=never` exits 0; the lookup role's ec2:DescribeVpcs call is authorized and answers HTTP 200 with the VPC set, so the stack synthesizes and deploys.

Actual (emulator): AssertionError: `cdk deploy --require-approval=never` exited 1, expected 0; output tail: `ERROR You are not authorized to perform this operation. User: arn:aws:sts::000000000000:assumed-role/cdk-qfed0847a7-lookup-role-000000000000-us-west-2/aws-cdk-mockforge is not authorized to perform: ec2:DescribeVpcs because no identity-based policy allows the ec2:DescribeVpcs action (Construct Annotations)` / `Rule Annotation::error-annotation` / `Synthesis finished with errors`. (The qualifier, account, region and stack name shown are per-run values; the requirement is the allow decision and a 2xx DescribeVpcs response.)

## Steps to Reproduce
1. `cdk bootstrap --qualifier <q>` against the emulator so the five `cdk-<q>-*-<account>-<region>` toolkit roles exist, the lookup role carrying a read-only grant gated on `aws:PrincipalTag/Department == Engineering`.
2. Synthesize an app whose stack uses `DefaultStackSynthesizer(lookup_role_additional_options={"Tags": [{"Key": "Department", "Value": "Engineering"}]})` and performs `ec2.Vpc.from_lookup(...)`.
3. Run `cdk deploy --require-approval=never --ci --no-color`.
4. AWS: exits 0 after the lookup resolves. Emulator: exits 1 with the ec2:DescribeVpcs denial above during synthesis.
5. Equivalently: sts.AssumeRole on the lookup role with Tags=[{Department: Engineering}], then ec2.DescribeVpcs with those credentials — AWS answers 200, the emulator refuses.
Replay: cloudformation__ec2__ecr__iam__lambda__logs__s3__ssm.cdk-bootstrap-session-tags-unlock-lookup-deploy-and-asset-publishing
