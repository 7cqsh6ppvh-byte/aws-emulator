Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__docdb__dynamodb__ecs__elbv2__firehose__lambda__rds.cdk-nine-stack-estate-deploys-serves-and-destroys
Issue-Key: cloudformation__docdb__dynamodb__ecs__elbv2__firehose__lambda__rds.cdk-nine-stack-estate-deploys-serves-and-destroys|_run_cli#14|AssertionError|assert result.returncode == 0, (
Issue-Commit: 0b9014e7f91c622cf5bee07c1a90876ef460627d

# cloudformation__docdb__dynamodb__ecs__elbv2__firehose__lambda__rds: the nine-stack CDK estate cannot deploy — IAM refuses the published AWS-managed policy arn:aws:iam::aws:policy/AmazonS3TablesReadOnlyAccess with 404 NotFound

> _Note: this issue was identified against the code base at commit `0b9014e7f91c622cf5bee07c1a90876ef460627d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
AttachRolePolicy

## Description
Cause 1 of 1: the emulator's IAM control plane does not know the AWS-managed policy `arn:aws:iam::aws:policy/AmazonS3TablesReadOnlyAccess`, so an AWS::IAM::Role that lists it in ManagedPolicyArns fails to create; the first stack of the estate (AccessRoles) fails, `cdk deploy --all` exits 1 and none of the remaining eight stacks is deployed.

AWS: AmazonS3TablesReadOnlyAccess is a published AWS-managed policy, so attaching it succeeds and the role reaches CREATE_COMPLETE. Smithy: iam AttachRolePolicy takes RoleName + PolicyArn and models NoSuchEntityException (awsQueryError NoSuchEntity, HTTP 404) and PolicyNotAttachableException (PolicyNotAttachable, HTTP 400) — those are the refusals reserved for an ARN that genuinely names no policy or a policy that may not be attached; a published AWS-managed ARN is neither, so the modeled contract here is success (no error, empty output). The message `Policy <arn> does not exist or is not attachable.` is AWS's wording for the refusal class — fixed text `Policy ` / ` does not exist or is not attachable.` around the PolicyArn from the request — but AWS does not emit it for this ARN.

Emulator: the CloudFormation AWS::IAM::Role handler reports `Resource handler returned message: "Policy arn:aws:iam::aws:policy/AmazonS3TablesReadOnlyAccess does not exist or is not attachable. (Service: Iam, Status Code: 404, Request ID: <uuid>) (SDK Attempt Count: 1)" (RequestToken: <uuid>, HandlerErrorCode: NotFound)` on logical resource ReadOnlyRole, and the `<prefix>-AccessRoles` stack fails to deploy; `cdk deploy --all` exits 1.

Why: any role that grants read-only access to S3 Tables through the managed policy cannot be created, and because it is the first stack of a multi-stack app the whole estate — DocumentDB, DynamoDB, ECS/ELBv2, Firehose, Lambda, RDS — is never provisioned, so nothing downstream is observable. A client sees a 404 for an ARN that exists in AWS.

Fix: the IAM managed-policy catalog the AttachRolePolicy / CreateRole(ManagedPolicyArns) path validates against — it must contain AmazonS3TablesReadOnlyAccess (and the other published AWS-managed policies) so the attach succeeds instead of answering NoSuchEntity.

Traces: cloudformation__docdb__dynamodb__ecs__elbv2__firehose__lambda__rds.cdk-nine-stack-estate-deploys-serves-and-destroys. Related open issues about the same catalog gap under other service tokens/policies, none of which carries this check's replay key: 20261127T173710Z-iam-five-refusals-the-control-plane-never-performs.md, 20261130T114614Z-codecommit-approval-state-checks-are-blocked-iam-attachrolepolicy.md, 20261130T131047Z-cloudformation-customer-profiles-ecs-iot-iam-attachrolepolicy-answers-404-nosuchentity-for-the-published.md. The sibling check in this service is covered by 20261115T010844Z (AWS::EC2::Instance LaunchTemplate), a different stack and cause.

## Evidence
Suite report, ### cloudformation__docdb__dynamodb__ecs__elbv2__firehose__lambda__rds:
`AssertionError: \`cdk deploy --all\` exited 1, expected 0; output tail: ... ❌ sim2real-est-<id>-AccessRoles failed to deploy ‣ DeploymentError: Resource updates failed: sim2real-est-<id>-AccessRoles/ReadOnlyRole/Resource (AWS::IAM::Role ReadOnlyRoleA3AD4127) Resource handler returned message: "Policy arn:aws:iam::aws:policy/AmazonS3TablesReadOnlyAccess does not exist or is not attachable. (Service: Iam, Status Code: 404, Request ID: <uuid>) (SDK Attempt Count: 1)" (RequestToken: <uuid>, HandlerErrorCode: NotFound)`

Expected: AttachRolePolicy(RoleName=<role>, PolicyArn='arn:aws:iam::aws:policy/AmazonS3TablesReadOnlyAccess') returns 200 with an empty body; the AWS::IAM::Role resource reaches CREATE_COMPLETE and `cdk deploy --all` exits 0 with all nine stacks CREATE_COMPLETE.
Actual: HTTP 404 / NoSuchEntity with message 'Policy arn:aws:iam::aws:policy/AmazonS3TablesReadOnlyAccess does not exist or is not attachable.' (fixed text around the PolicyArn taken from the request; the stack prefix, request id and request token are per-run values).

## Steps to Reproduce
1. Replay the behavioral suite and re-run the check in trace_ids.
2. Or directly: iam.create_role(RoleName=<any>, AssumeRolePolicyDocument=<any>) then iam.attach_role_policy(RoleName=<that role>, PolicyArn='arn:aws:iam::aws:policy/AmazonS3TablesReadOnlyAccess').
3. The emulator answers 404 NoSuchEntity 'Policy ... does not exist or is not attachable.'; AWS attaches it and returns an empty 200.
4. Equivalently, CreateStack an AWS::IAM::Role with ManagedPolicyArns: [arn:aws:iam::aws:policy/AmazonS3TablesReadOnlyAccess] — the resource records CREATE_FAILED with HandlerErrorCode NotFound and the stack fails.
