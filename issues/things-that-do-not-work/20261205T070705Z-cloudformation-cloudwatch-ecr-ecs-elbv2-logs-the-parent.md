Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__cloudwatch__ecr__ecs__elbv2__logs.cfn-nested-stack-microservice-platform-alarm-echoes-declared-period cloudformation__cloudwatch__ecr__ecs__elbv2__logs.cfn-nested-stack-microservice-platform-workflow
Issue-Key: cloudformation__cloudwatch__ecr__ecs__elbv2__logs.cfn-nested-stack-microservice-platform-alarm-echoes-declared-period|_assert_child_failure_rolls_parent_back#36|AssertionError|assert reason == expected_reason, (
Issue-Key: cloudformation__cloudwatch__ecr__ecs__elbv2__logs.cfn-nested-stack-microservice-platform-workflow|_assert_child_failure_rolls_parent_back#36|AssertionError|assert reason == expected_reason, (
Issue-Commit: 8020b2ba8d903743be34a2c801e7b23550937c61

# cloudformation__cloudwatch__ecr__ecs__elbv2__logs: the parent's CREATE_FAILED reason for a failed nested stack uses the in-progress wording "was not successfully created. Currently in ROLLBACK_IN_PROGRESS with reason:" instead of AWS's terminal "was not successfully created:" sentence

> _Note: this issue was identified against the code base at commit `8020b2ba8d903743be34a2c801e7b23550937c61`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateStack

## Description
Cause 1 of 1: when a nested AWS::CloudFormation::Stack child fails and rolls the parent back, the parent now does record a CREATE_FAILED event for the nested-stack logical resource (progress over open issue 20261201T122944Z-cloudformation-cloudwatch-ecr-ecs-elbv2-logs-a-nested--r2.md, which is about that event being absent entirely), but the ResourceStatusReason it carries is worded as a mid-rollback progress report rather than AWS's terminal embedded-stack sentence, and it leaks the child's transient stack status into the parent's final reason. Failing checks: cloudformation__cloudwatch__ecr__ecs__elbv2__logs.cfn-nested-stack-microservice-platform-alarm-echoes-declared-period, cloudformation__cloudwatch__ecr__ecs__elbv2__logs.cfn-nested-stack-microservice-platform-workflow (both in their shared `_assert_child_failure_rolls_parent_back` leg).

AWS: recorded behavior only for the wording — CloudFormation's resource providers and their status reasons are not in the Smithy model; the model only carries the field (Smithy: StackEvent.ResourceStatusReason / StackResource.ResourceStatusReason, target ResourceStatusReason, doc "Success/failure message associated with the resource", read back by DescribeStackEvents / DescribeStackResources). The recording shows that for a nested child that failed to create, the parent's event for the AWS::CloudFormation::Stack logical resource carries ResourceStatus = CREATE_FAILED and ResourceStatusReason exactly:
  `Embedded stack <child stack id> was not successfully created: The following resource(s) failed to create: [<failed child logical ids>]. `
Fixed text: `Embedded stack `, ` was not successfully created: The following resource(s) failed to create: [`, `]. ` (note the trailing space and that the clause after the colon is the child's own failure summary). Variable parts taken from request/state: the child stack's id (the embedded stack ARN CloudFormation generated for the nested resource) and the comma-separated logical ids of the child resources that failed (in these checks the single logical id of the deliberately invalid child resource). The sentence is TERMINAL: it states the outcome and never names a transient status of the child.

Emulator: the same event's ResourceStatusReason is instead
  `Embedded stack <child stack id> was not successfully created. Currently in ROLLBACK_IN_PROGRESS with reason: The following resource(s) failed to create: [<failed child logical ids>]. `
The emulator replaces AWS's `: ` join with `. Currently in <child stack status> with reason: `, i.e. it interpolates the child stack's non-terminal status (ROLLBACK_IN_PROGRESS) at the moment the parent's failure was recorded. The child stack id and the failed logical id list are the same in both; only the connective text and the injected status differ, so this is purely a message-fidelity divergence of the parent's nested-stack failure reason.

Why: a client that diagnoses a failed nested deployment by reading the parent's ResourceStatusReason gets a sentence of a different shape. Tooling and CI gates (CDK, cfn deploy wrappers, log scrapers) match on `was not successfully created: The following resource(s) failed to create: [...]` to extract the failed child resource ids; against the emulator that match fails, so the failure is reported with no attributable child resource. Worse, the reason embeds a non-terminal child status (ROLLBACK_IN_PROGRESS), so the parent's FINAL, immutable failure reason describes a state the child has long left — a consumer reading the parent after it settles ROLLBACK_COMPLETE is told the child is still rolling back.

Fix: the CloudFormation nested-stack create/rollback path — the AWS::CloudFormation::Stack resource failure handler that formats the parent's CREATE_FAILED ResourceStatusReason and the stack-event recorder it writes through. It must emit the terminal embedded-stack sentence (`Embedded stack <child id> was not successfully created: ` + the child's `The following resource(s) failed to create: [<ids>]. ` summary) and must not interpolate the child stack's current/transient status into the parent's recorded reason.

Traces: cloudformation__cloudwatch__ecr__ecs__elbv2__logs.cfn-nested-stack-microservice-platform-alarm-echoes-declared-period, cloudformation__cloudwatch__ecr__ecs__elbv2__logs.cfn-nested-stack-microservice-platform-workflow. Related but NOT covering: open 20261201T122944Z-cloudformation-cloudwatch-ecr-ecs-elbv2-logs-a-nested--r2.md (parent recorded no CREATE_FAILED at all for the nested stack — these checks now get past that and fail on the reason's wording), 20261115T073242Z-cloudformation-cloudwatch-ecr-ecs-elbv2-logs-the-nested--r2.md (whole platform stack rolling back on create) and 20261124T013119Z-cloudformation-cloudwatch-ecr-ecs-elbv2-logs-a-parameter.md (parameter-only UpdateStack).

## Evidence
Suite report, ### cloudformation__cloudwatch__ecr__ecs__elbv2__logs, both checks fail in `_assert_child_failure_rolls_parent_back` on `assert reason == expected_reason`:

AssertionError: the parent's failure reason must name the child resource that failed:
  actual   'Embedded stack arn:aws:cloudformation:us-west-2:000000000000:stack/<parent>-FailingStack-<id>/<uuid> was not successfully created. Currently in ROLLBACK_IN_PROGRESS with reason: The following resource(s) failed to create: [Rejected]. '
  expected 'Embedded stack arn:aws:cloudformation:us-west-2:000000000000:stack/<parent>-FailingStack-<id>/<uuid> was not successfully created: The following resource(s) failed to create: [Rejected]. '

(The stack ARN, its generated suffix and the stack uuid are per-run values and identical on both sides; `Rejected` is the logical id of the invalid child resource, taken from the template. The only divergence is the connective text: AWS `was not successfully created: `, emulator `was not successfully created. Currently in ROLLBACK_IN_PROGRESS with reason: `.)

The second check (…-workflow) reports the identical divergence with its own per-run ARN, confirming one root cause in the shared leg.

## Steps to Reproduce
1. Replay the behavioral suite and re-run the two checks in trace_ids.
2. CreateStack a parent template with two AWS::CloudFormation::Stack children: one valid (log group + CloudWatch alarm) and one invalid whose only resource, under logical id `Rejected`, is an AWS::Logs::LogGroup with RetentionInDays=4 (outside the accepted retention set).
3. Poll DescribeStacks on the parent until it settles ROLLBACK_COMPLETE.
4. DescribeStackEvents on the parent and take the event with LogicalResourceId='FailingStack' and ResourceStatus='CREATE_FAILED'.
5. Compare its ResourceStatusReason with AWS's: AWS gives 'Embedded stack <child stack id> was not successfully created: The following resource(s) failed to create: [Rejected]. '; the emulator gives 'Embedded stack <child stack id> was not successfully created. Currently in ROLLBACK_IN_PROGRESS with reason: The following resource(s) failed to create: [Rejected]. '.
