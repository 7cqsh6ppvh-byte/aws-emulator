Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__elasticbeanstalk.deploy-elasticbeanstalk-environment-invalid-solution-stack-rejected-and-rolled-back
Issue-Key: cloudformation__elasticbeanstalk.deploy-elasticbeanstalk-environment-invalid-solution-stack-rejected-and-rolled-back|failed_reason#12|AssertionError|assert len(rows) == 1, f"expected one {status} row for {logical_id}, got {rows!r}"
Issue-Commit: 531393fa30459a8cf0b72b683672ad2ef1bf97ef

# cloudformation__elasticbeanstalk: the invalid-SolutionStackName rejection can never be observed — the stack's AWS::IAM::Role fails first because arn:aws:iam::aws:policy/AWSElasticBeanstalkWebTier is refused with 404 NoSuchEntity

> _Note: this issue was identified against the code base at commit `531393fa30459a8cf0b72b683672ad2ef1bf97ef`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
AttachRolePolicy

## Description
One net-new root cause, grounded in one failing check under the suite's `### cloudformation__elasticbeanstalk` heading. (The failing call is served by the IAM control plane through the CloudFormation AWS::IAM::Role handler's ManagedPolicyArns attach; the suite attributes the check to `cloudformation__elasticbeanstalk`, so the issue carries that token, while the component to fix lives in the IAM crate's AWS-managed-policy catalog.)

Cause 1 of 1: the AWS::IAM::Role in the check's template names the published AWS-managed policy `arn:aws:iam::aws:policy/AWSElasticBeanstalkWebTier` in ManagedPolicyArns (via Fn::Sub on AWS::Partition). The attach is refused with HTTP 404 / `NoSuchEntity`, so the role resource ends CREATE_FAILED and the stack rolls back BEFORE the AWS::ElasticBeanstalk::Environment resource is attempted. The stack does reach ROLLBACK_COMPLETE, which masks the defect, but the Environment resource has no CREATE_FAILED event at all, so the Elastic Beanstalk refusal the check is about (an unknown SolutionStackName) is never produced — and the positive control stack in the same check can never reach CREATE_COMPLETE either.

AWS: Smithy (iam) `AttachRolePolicy` takes `RoleName` (required, roleNameType, @length 1-64, pattern ^[\w+=,.@-]+$) and `PolicyArn` (required, arnType, @length 20-2048) and answers an empty output with HTTP 200 when the ARN names an existing, attachable policy; modeled errors are `InvalidInputException` (400), `LimitExceededException` (409), `NoSuchEntityException` (404/NoSuchEntity), `PolicyNotAttachableException` (400), `UnmodifiableEntityException` (400) and `ServiceFailureException` (500). The 404 `NoSuchEntity` message `Policy <PolicyArn> does not exist or is not attachable.` (fixed text `Policy ` ... ` does not exist or is not attachable.`, the request's PolicyArn its only variable part) is reserved for an ARN resolving to NO policy. `AWSElasticBeanstalkWebTier` IS published by AWS in the `aws` namespace at the root path, so in AWS the role is created, the stack proceeds to the Environment resource, and the Environment is the single CREATE_FAILED resource — with the Elastic Beanstalk refusal relayed as `Resource handler returned message: "No Solution Stack named '<name>' found. (Service: ElasticBeanstalk, Status Code: 400, Request ID: <id>) (SDK Attempt Count: <n>)" (RequestToken: <token>, HandlerErrorCode: InvalidRequest)`.

Emulator: the attach answers 404 `NoSuchEntity` — `Policy arn:aws:iam::aws:policy/AWSElasticBeanstalkWebTier does not exist or is not attachable.` — because the AWS-managed-policy catalog has no such entry and the handler treats catalog-absence as entity-absence. The stack's resource events then contain zero CREATE_FAILED rows for `Environment` (the check asserts exactly one and observes `[]`), and the rollback status is reached for the wrong reason.

Why: a client gets a stack rollback blaming a nonexistent IAM policy instead of the real template error, so the whole class of Beanstalk-through-CloudFormation diagnosis is wrong: the failing resource, the HandlerErrorCode (NotFound instead of InvalidRequest) and the ResourceStatusReason all name IAM rather than the Elastic Beanstalk property at fault. Related open issue 20261111T002255Z-cloudformation-elasticbeanstalk-the-create-failed-reason-for-an.md concerns the WORDING of the Environment CREATE_FAILED reason and does not cover the role failing first (it carries none of this issue's replay keys); the same catalog gap is reported for other ARNs by 20261130T114614Z-codecommit-approval-state-checks-are-blocked-iam-attachrolepolicy.md and 20261130T123411Z-cloudformation-iam-2-causes-the-aws-managed-policy.md, neither of which names the Elastic Beanstalk policies.

Fix: the IAM AWS-managed-policy catalog the attach path resolves against, and the `AttachRolePolicy` handler that consults it — the published `aws`-namespace Elastic Beanstalk policies (AWSElasticBeanstalkWebTier and its siblings) must resolve and attach with 200, and catalog-absence of a published ARN must not be reported as NoSuchEntity.

Traces: cloudformation__elasticbeanstalk.deploy-elasticbeanstalk-environment-invalid-solution-stack-rejected-and-rolled-back.

## Evidence
From one replay of the behavioral suite. Per-run stack/app/env names, request ids and tokens are not part of the requirement.

[mismatch] cloudformation__elasticbeanstalk.deploy-elasticbeanstalk-environment-invalid-solution-stack-rejected-and-rolled-back
  File "check_...invalid_solution_stack_rejected_and_rolled_back.py", line 284, in run
    got = handler_reason(failed_reason(stack_events(cfn, bad_id), "Environment"), ...)
  AssertionError: expected one CREATE_FAILED row for Environment, got []

The stack's template (same file, _template) declares InstanceRole as AWS::IAM::Role with ManagedPolicyArns [Fn::Sub 'arn:${AWS::Partition}:iam::aws:policy/AWSElasticBeanstalkWebTier'] and the Environment resource depends on the instance profile built over it; the role's attach is what fails, so the stack rolls back with no Environment event.

Expected (AWS): AttachRolePolicy -> HTTP 200 empty output; InstanceRole/InstanceProfile CREATE_COMPLETE; exactly one CREATE_FAILED event for the logical id `Environment`, whose ResourceStatusReason is `Resource handler returned message: "No Solution Stack named '<requested stack name>' found. (Service: ElasticBeanstalk, Status Code: 400, Request ID: <id>) (SDK Attempt Count: <n>)" (RequestToken: <token>, HandlerErrorCode: InvalidRequest)` — fixed text `No Solution Stack named '` / `' found.` with the request's SolutionStackName interpolated; and the control stack with a real solution stack reaches CREATE_COMPLETE with the environment Ready.

Actual (emulator): HTTP 404, error code `NoSuchEntity`, message `Policy arn:aws:iam::aws:policy/AWSElasticBeanstalkWebTier does not exist or is not attachable.` (fixed text `Policy `/` does not exist or is not attachable.` with the request's PolicyArn interpolated). CloudFormation records InstanceRole CREATE_FAILED with HandlerErrorCode `NotFound`, the stack ends ROLLBACK_COMPLETE, and the Environment resource has no CREATE_FAILED row.

## Steps to Reproduce
1. cloudformation.CreateStack(Capabilities=['CAPABILITY_IAM']) with a template containing: an AWS::IAM::Role 'InstanceRole' trusting ec2.amazonaws.com with ManagedPolicyArns [{'Fn::Sub': 'arn:${AWS::Partition}:iam::aws:policy/AWSElasticBeanstalkWebTier'}], an AWS::IAM::InstanceProfile over it, an AWS::ElasticBeanstalk::Application, and an AWS::ElasticBeanstalk::Environment whose SolutionStackName is a name no solution stack has.
2. Wait for the stack to settle; call DescribeStackEvents.
   Expected: InstanceRole CREATE_COMPLETE; exactly one CREATE_FAILED event for logical id 'Environment' carrying the relayed Elastic Beanstalk reason "No Solution Stack named '<name>' found. ..." with HandlerErrorCode InvalidRequest; stack ROLLBACK_COMPLETE; describe_applications/describe_environments show the rolled-back names absent.
   Observed: InstanceRole CREATE_FAILED with 'Resource handler returned message: "Policy arn:aws:iam::aws:policy/AWSElasticBeanstalkWebTier does not exist or is not attachable. (Service: Iam, Status Code: 404, ...)" (HandlerErrorCode: NotFound)'; NO CREATE_FAILED event for 'Environment'.
3. Minimal form: iam.CreateRole then iam.AttachRolePolicy(PolicyArn='arn:aws:iam::aws:policy/AWSElasticBeanstalkWebTier') -> 404 NoSuchEntity instead of 200.
4. Equivalently, replay cloudformation__elasticbeanstalk.deploy-elasticbeanstalk-environment-invalid-solution-stack-rejected-and-rolled-back.
