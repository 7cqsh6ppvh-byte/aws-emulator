Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: elasticbeanstalk.deploy-application-version-via-cloudformation-then-environment-uses-it elasticbeanstalk.deploy-application-with-source-bundle-version-is-active elasticbeanstalk.deploy-cfn-application-version-behaves elasticbeanstalk.deploy-cfn-environment-behaves elasticbeanstalk.deploy-cloudformation-invalid-platform-arn-rejected elasticbeanstalk.deploy-environment-cfn-then-managed-action-applies elasticbeanstalk.deploy-environment-via-cloudformation-serves-traffic elasticbeanstalk.deploy-environment-via-cloudformation-then-active-and-reachable
Issue-Shape-Id: com.amazonaws.elasticbeanstalk#AWSElasticBeanstalkService
Issue-Key: elasticbeanstalk.deploy-application-version-via-cloudformation-then-environment-uses-it|_deploy_cfn#13|AssertionError|raise AssertionError(
Issue-Key: elasticbeanstalk.deploy-application-with-source-bundle-version-is-active|run#13|AssertionError|raise AssertionError(f"stack {stack_name} ended in {status!r}, not CREATE_COMPLETE: {reasons}")
Issue-Key: elasticbeanstalk.deploy-cfn-application-version-behaves|run#23|AssertionError|raise AssertionError(f"stack ended in {stack_status}, not CREATE_COMPLETE: {reason}")
Issue-Key: elasticbeanstalk.deploy-cfn-environment-behaves|run#13|AssertionError|assert stack_status == "CREATE_COMPLETE", (
Issue-Key: elasticbeanstalk.deploy-cloudformation-invalid-platform-arn-rejected|run#11|AssertionError|assert "Env" in failures, (
Issue-Key: elasticbeanstalk.deploy-environment-cfn-then-managed-action-applies|run#10|AssertionError|raise AssertionError(f"{e}; eb events: {_eb_failure_events(eb, env_name)}") from e
Issue-Key: elasticbeanstalk.deploy-environment-via-cloudformation-serves-traffic|run#8|AssertionError|raise AssertionError(f"status={status} reason={reason[:600]} eb_events={eb_reason[:1200]}")
Issue-Key: elasticbeanstalk.deploy-environment-via-cloudformation-then-active-and-reachable|run#9|AssertionError|raise AssertionError(f"{exc}; EB-level events for {env_name}: {_eb_events(eb, env_name)}") from exc
Issue-Commit: 531393fa30459a8cf0b72b683672ad2ef1bf97ef

# elasticbeanstalk: every CloudFormation-deployed Beanstalk estate rolls back — the IAM AWS-managed-policy catalog has no AWSElasticBeanstalkWebTier or AWSElasticBeanstalkManagedUpdatesCustomerRolePolicy, so the AWS::IAM::Role attach answers 404 NoSuchEntity

> _Note: this issue was identified against the code base at commit `531393fa30459a8cf0b72b683672ad2ef1bf97ef`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
AttachRolePolicy

## Description
One net-new root cause, grounded in eight failing checks under the suite's `### elasticbeanstalk` heading. (The failing call is served by the IAM control plane through the CloudFormation AWS::IAM::Role handler's ManagedPolicyArns attach, but the suite attributes these checks to `elasticbeanstalk`, so the issue carries that service token; the component to fix lives in the IAM crate's AWS-managed-policy catalog.)

Cause 1 of 1: an attach of the published AWS-managed policies `arn:aws:iam::aws:policy/AWSElasticBeanstalkWebTier` (EC2 instance profile role) and `arn:aws:iam::aws:policy/AWSElasticBeanstalkManagedUpdatesCustomerRolePolicy` (environment service role) is refused with HTTP 404 / `NoSuchEntity`. Both are the standard roles every Elastic Beanstalk environment requires, so the CloudFormation stacks these checks deploy fail at their InstanceRole/ServiceRole resources and roll back before any Elastic Beanstalk resource is ever attempted; no Beanstalk-via-CloudFormation scenario can reach a verdict.

AWS: Smithy (iam) `AttachRolePolicy` takes `RoleName` (required, roleNameType, @length 1-64, pattern ^[\w+=,.@-]+$) and `PolicyArn` (required, arnType, @length 20-2048) and returns an empty output with HTTP 200 when the ARN names an existing, attachable policy. Modeled errors: `InvalidInputException` (400/InvalidInput), `LimitExceededException` (409/LimitExceeded), `NoSuchEntityException` (404/NoSuchEntity), `PolicyNotAttachableException` (400/PolicyNotAttachable), `UnmodifiableEntityException` (400/UnmodifiableEntity), `ServiceFailureException` (500/ServiceFailure). The 404 `NoSuchEntity` message `Policy <PolicyArn> does not exist or is not attachable.` — fixed text `Policy ` ... ` does not exist or is not attachable.`, with the request's `PolicyArn` as its only variable part — is reserved for an ARN that resolves to NO policy. `AWSElasticBeanstalkWebTier` and `AWSElasticBeanstalkManagedUpdatesCustomerRolePolicy` ARE policies AWS publishes in the `aws` namespace at the root path (no `/service-role/` segment), so in AWS each attach answers 200 and the policy is then listed by ListAttachedRolePolicies; the AWS::IAM::Role resource reaches CREATE_COMPLETE and the stack proceeds to the Beanstalk Application/ApplicationVersion/Environment resources.

Emulator: the attach answers 404 `NoSuchEntity` with `Policy arn:aws:iam::aws:policy/AWSElasticBeanstalkWebTier does not exist or is not attachable.` (and the same sentence for AWSElasticBeanstalkManagedUpdatesCustomerRolePolicy) — the catalog of AWS-managed policies does not contain these entries and the handler treats catalog-absence as entity-absence. CloudFormation then records the role CREATE_FAILED with `Resource handler returned message: "Policy <PolicyArn> does not exist or is not attachable. (Service: Iam, Status Code: 404, Request ID: <id>) (SDK Attempt Count: <n>)" (RequestToken: <token>, HandlerErrorCode: NotFound)` and the stack ends ROLLBACK_COMPLETE (or is deleted), instead of CREATE_COMPLETE.

Why: a client cannot stand up an Elastic Beanstalk environment at all through its documented path — every AWS-authored sample template, `eb` CLI/CDK/Terraform Beanstalk module and quickstart attaches exactly these two AWS-managed ARNs. The refusal also misleads in the worst direction: a real, attachable AWS-managed ARN is reported as nonexistent, so correct template code fails with an error that reads as though the ARN were a typo. Three failure consequences are visible beyond the stack status: an environment is never created so DescribeEnvironments reports no VersionLabel/endpoint, the stack never reaches the resource under test (`deploy-cloudformation-invalid-platform-arn-rejected` expects the Env resource itself to be the failing resource and instead sees ServiceRole/InstanceRole fail first), and no Elastic Beanstalk events are emitted at all. Related open issues report the same catalog gap for other ARNs and carry none of this issue's replay keys: 20261130T114614Z-codecommit-approval-state-checks-are-blocked-iam-attachrolepolicy.md (AWSCodeCommitPowerUser), 20261130T123411Z-cloudformation-iam-2-causes-the-aws-managed-policy.md and 20261130T131047Z-cloudformation-customer-profiles-ecs-iot-iam-attachrolepolicy-answers-404-nosuchentity-for-the-published.md (AWSCloudFormationReadOnlyAccess), 20261130T123441Z-backup-kms-s3-the-cloudformation-backup-estate-rolls.md (Backup policies), 20261130T123411Z-iam-3-causes-attachuserpolicy-refuses-the-published-iamuserchangepassword.md (IAMUserChangePassword). None names the Elastic Beanstalk policies.

Fix: the IAM AWS-managed-policy catalog the attach path resolves against, and the `AttachRolePolicy`/`AttachUserPolicy`/`AttachGroupPolicy` handlers that consult it — the catalog must contain the published `aws`-namespace Elastic Beanstalk policies (AWSElasticBeanstalkWebTier, AWSElasticBeanstalkWorkerTier, AWSElasticBeanstalkMulticontainerDocker, AWSElasticBeanstalkManagedUpdatesCustomerRolePolicy, AWSElasticBeanstalkEnhancedHealth, AWSElasticBeanstalkService at their published paths), and the handlers must distinguish "the aws namespace has no such policy" (404 NoSuchEntity) from "present in the namespace but absent from the emulator's local document store", which must not be reported as NoSuchEntity.

Traces: elasticbeanstalk.deploy-application-version-via-cloudformation-then-environment-uses-it, elasticbeanstalk.deploy-application-with-source-bundle-version-is-active, elasticbeanstalk.deploy-cfn-application-version-behaves, elasticbeanstalk.deploy-cfn-environment-behaves, elasticbeanstalk.deploy-cloudformation-invalid-platform-arn-rejected, elasticbeanstalk.deploy-environment-cfn-then-managed-action-applies, elasticbeanstalk.deploy-environment-via-cloudformation-serves-traffic, elasticbeanstalk.deploy-environment-via-cloudformation-then-active-and-reachable.

## Evidence
From one replay of the behavioral suite. All eight checks fail on the same role-creation step of their CloudFormation stack; per-run stack/role names, request ids and tokens differ between checks and are not part of the requirement.

[mismatch] elasticbeanstalk.deploy-application-with-source-bundle-version-is-active
  AssertionError: stack <name> ended in 'ROLLBACK_COMPLETE', not CREATE_COMPLETE: ['InstanceRole[CREATE_FAILED]: Resource handler returned message: "Policy arn:aws:iam::aws:policy/AWSElasticBeanstalkWebTier does not exist or is not attachable. (Service: Iam, Status Code: 404, Request ID: <id>) (SDK Attempt Count: <n>)" (RequestToken: <token>, HandlerErrorCode: NotFound)', 'ServiceRole[CREATE_FAILED]: Resource handler returned message: "Policy arn:aws:iam::aws:policy/AWSElasticBeanstalkManagedUpdatesCustomerRolePolicy does not exist or is not attachable. (Service: Iam, Status Code: 404, Request ID: <id>) (SDK Attempt Count: <n>)" (RequestToken: <token>, HandlerErrorCode: NotFound)']

[mismatch] elasticbeanstalk.deploy-cfn-application-version-behaves / .deploy-cfn-environment-behaves / .deploy-environment-cfn-then-managed-action-applies
  AssertionError: stack ended in ROLLBACK_COMPLETE, not CREATE_COMPLETE: InstanceRole: ... AWSElasticBeanstalkWebTier does not exist or is not attachable ... | ServiceRole: ... AWSElasticBeanstalkManagedUpdatesCustomerRolePolicy does not exist or is not attachable ...; eb events: <no ERROR events found>

[mismatch] elasticbeanstalk.deploy-environment-via-cloudformation-serves-traffic
  AssertionError: status=ROLLBACK_COMPLETE reason=InstanceRole: ... AWSElasticBeanstalkWebTier does not exist or is not attachable ... eb_events=<no ERROR events>

[mismatch] elasticbeanstalk.deploy-application-version-via-cloudformation-then-environment-uses-it / .deploy-environment-via-cloudformation-then-active-and-reachable
  AssertionError: stack <name> entered failure status 'DELETE_IN_PROGRESS': ... ['InstanceRole: Resource handler returned message: "Policy arn:aws:iam::aws:policy/AWSElasticBeanstalkWebTier does not exist or is not attachable. ..." (HandlerErrorCode: NotFound)']; eb events: []

[mismatch] elasticbeanstalk.deploy-cloudformation-invalid-platform-arn-rejected
  AssertionError: expected the Env resource itself to be the one that fails on the bogus PlatformArn, but the stack failed before Env was ever attempted: {'<stack>': 'The following resource(s) failed to create: [ServiceRole, InstanceRole]. ', 'InstanceRole': '... AWSElasticBeanstalkWebTier does not exist or is not attachable ...', 'ServiceRole': '... AWSElasticBeanstalkManagedUpdatesCustomerRolePolicy does not exist or is not attachable ...'}

Expected (AWS): AttachRolePolicy answers HTTP 200 with an empty output for both ARNs; ListAttachedRolePolicies then lists them; the AWS::IAM::Role and AWS::IAM::InstanceProfile resources reach CREATE_COMPLETE and the stack continues to the AWS::ElasticBeanstalk::Application/ApplicationVersion/Environment resources (stack CREATE_COMPLETE, or — for the invalid-PlatformArn check — a CREATE_FAILED whose failing resource is the Environment).

Actual (emulator): HTTP 404, error code `NoSuchEntity`, message `Policy arn:aws:iam::aws:policy/AWSElasticBeanstalkWebTier does not exist or is not attachable.` / `Policy arn:aws:iam::aws:policy/AWSElasticBeanstalkManagedUpdatesCustomerRolePolicy does not exist or is not attachable.` (fixed text `Policy `/` does not exist or is not attachable.` with the request's PolicyArn interpolated — the wording matches AWS's for a genuinely absent policy, but the condition under which it is raised does not). CloudFormation rolls the stack back and no Elastic Beanstalk resource is created.

## Steps to Reproduce
1. iam.CreateRole(RoleName='<any>', AssumeRolePolicyDocument allowing ec2.amazonaws.com sts:AssumeRole) — succeeds.
2. iam.AttachRolePolicy(RoleName=<that role>, PolicyArn='arn:aws:iam::aws:policy/AWSElasticBeanstalkWebTier').
   Expected: HTTP 200, empty output; ListAttachedRolePolicies(RoleName=<that role>) lists the policy.
   Observed: HTTP 404 NoSuchEntity 'Policy arn:aws:iam::aws:policy/AWSElasticBeanstalkWebTier does not exist or is not attachable.'
3. Repeat with PolicyArn='arn:aws:iam::aws:policy/AWSElasticBeanstalkManagedUpdatesCustomerRolePolicy' (attached to a role trusting elasticbeanstalk.amazonaws.com) — same 404.
4. End to end: cloudformation.CreateStack with a template containing an AWS::IAM::Role whose ManagedPolicyArns name those ARNs, an AWS::IAM::InstanceProfile over it, an AWS::ElasticBeanstalk::Application and an AWS::ElasticBeanstalk::Environment (Capabilities=['CAPABILITY_IAM']).
   Expected: stack reaches CREATE_COMPLETE and DescribeEnvironments reports the environment Ready with the templated VersionLabel/SolutionStackName.
   Observed: InstanceRole/ServiceRole CREATE_FAILED with HandlerErrorCode NotFound and the stack ends ROLLBACK_COMPLETE (or is deleted), with no Elastic Beanstalk events.
5. Equivalently, replay the eight checks in trace_ids; each aborts at step 2/3 inside its stack create and never reaches its Elastic Beanstalk assertions.
