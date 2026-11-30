Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: autoscaling__ecs__elbv2.eventbridge-rule-without-target-permission-no-invocation
Issue-Key: autoscaling__ecs__elbv2.eventbridge-rule-without-target-permission-no-invocation|_poll_for_message#21|Timeout|resp = sqs.receive_message(QueueUrl=queue_url, MaxNumberOfMessages=10, WaitTimeSeconds=5)
Issue-Commit: 1e02b32a3b82104f31a203094409263b128a8e87

# autoscaling__ecs__elbv2: the EventBridge SQS-target-permission delivery differential for ECS Task State Change reaches no verdict — the check is killed at its 60 s cap

> _Note: this issue was identified against the code base at commit `1e02b32a3b82104f31a203094409263b128a8e87`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
RunTask

## Description
Cause 1 of 1: the ECS Task State Change -> EventBridge rule -> SQS target permission-boundary differential never reaches a verdict against the emulator.

AWS: a Fargate task that changes state (PROVISIONING/RUNNING -> STOPPED) causes ECS to publish an "ECS Task State Change" event on the account's default event bus, with source "aws.ecs", detail-type "ECS Task State Change" and a detail carrying clusterArn and taskArn of that task. PutTargets accepts an SQS queue target without validating target-side permissions — permission is evaluated only at delivery time — so with a queue whose resource policy grants events.amazonaws.com nothing, the matched event is NOT delivered and the queue stays empty. After SetQueueAttributes installs a policy with Effect Allow, Principal {Service: events.amazonaws.com}, Action sqs:SendMessage on the queue ARN, the NEXT task's state-change event IS delivered, and its envelope's detail.taskArn equals the taskArn returned by that RunTask. The Smithy models carry the shapes only (PutTargets/Targets, SQS Policy attribute); the publication of the native ECS event and the delivery-time permission evaluation are recorded/documented behavior.

Emulator: the check is killed with "Check timed out after 60.0s" and reports no verdict — neither the negative (no queue policy, nothing may arrive) nor the positive control (policy granted, the next event must arrive with the matching taskArn) is ever graded. Hypothesis: the emulator publishes no native "ECS Task State Change" event to the default event bus at all, so the positive control can never be satisfied and the scenario can only run out its window; the same inertness is reported for neighbouring ECS/EventBridge paths in the open issues 20261125T215426Z-autoscaling-ecs-elbv2-an-ecs-service-reaching-steady.md (no 'ECS Service Action'/SERVICE_STEADY_STATE event) and 20261111T030649Z-ecs-events-logs-sqs-an-oom-killed-ecs.md (Task State Change detail fidelity) — neither of those covers this check, and neither does 20261129T000556Z-autoscaling-ecs-elbv2-the-asg-launch-eventbridge-pattern.md, which owns the ASG-launch pattern check.

Why: a client that wires ECS task state changes to an SQS queue via EventBridge gets neither the event nor any signal that the missing queue policy was the reason. Against the emulator the permission boundary is indistinguishable from an inert bus: tooling cannot verify that an unauthorized target receives nothing, and cannot verify that granting sqs:SendMessage to events.amazonaws.com makes delivery start. Any test suite or runbook that waits for a task-state event hangs.

Fix: ECS task state transitions must publish the native "ECS Task State Change" event (source aws.ecs, detail.clusterArn/detail.taskArn) onto the default event bus, and the EventBridge SQS-target delivery path must evaluate the target queue's resource policy at delivery time — dropping the delivery when events.amazonaws.com is not granted sqs:SendMessage and delivering once it is. This belongs in the ECS task-lifecycle state transition emitter and the EventBridge target-delivery/authorization component, not in the check.

Traces: autoscaling__ecs__elbv2.eventbridge-rule-without-target-permission-no-invocation.

## Evidence
Failing check: [mismatch] autoscaling__ecs__elbv2.eventbridge-rule-without-target-permission-no-invocation
Error reported by the replay: "Check timed out after 60.0s" — no assertion verdict.

Expected (AWS):
- Phase 1 (no queue policy): ReceiveMessage on the target queue returns no envelope whose detail.clusterArn is the cluster under test, for the whole observation window.
- Phase 2 (policy granting events.amazonaws.com sqs:SendMessage installed): a subsequent RunTask + StopTask produces an envelope in that queue with "source": "aws.ecs", "detail-type": "ECS Task State Change" and detail.taskArn equal to the taskArn returned by that RunTask.

Actual (emulator): the scenario is cut off before either phase is graded; no "ECS Task State Change" envelope is observed in the queue at any point, so the positive control that distinguishes "correctly withheld for lack of permission" from "never published at all" is never reached.

## Steps to Reproduce
1. ecs.CreateCluster; ecs.RegisterTaskDefinition (FARGATE, awsvpc, cpu 256/memory 512, an execution role trusting ecs-tasks.amazonaws.com).
2. sqs.CreateQueue and read its QueueArn via GetQueueAttributes — leave the queue with NO resource policy.
3. events.PutRule(EventPattern={"source":["aws.ecs"],"detail-type":["ECS Task State Change"],"detail":{"clusterArn":[<cluster arn>]}}, State=ENABLED) and events.PutTargets(Rule=<rule>, Targets=[{Id:"1", Arn:<queue arn>}]) — PutTargets must succeed.
4. ecs.RunTask(launchType=FARGATE) then ecs.StopTask; poll sqs.ReceiveMessage: no envelope for this cluster may arrive.
5. sqs.SetQueueAttributes(Policy=Allow events.amazonaws.com sqs:SendMessage on the queue ARN); RunTask + StopTask again; poll ReceiveMessage: an "ECS Task State Change" envelope must arrive whose detail.taskArn is the second task's ARN.
Against the emulator the check is killed at the 60 s cap with neither phase graded and no ECS Task State Change envelope ever observed.
