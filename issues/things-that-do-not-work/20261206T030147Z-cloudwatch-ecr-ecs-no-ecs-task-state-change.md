Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudwatch__ecr__ecs.ecs-task-state-change-emits-eventbridge-event cloudwatch__ecr__ecs.ecs-task-state-change-without-matching-rule-pattern-not-delivered
Issue-Key: cloudwatch__ecr__ecs.ecs-task-state-change-emits-eventbridge-event|_collect_matching#8|Timeout|resp = sqs.receive_message(QueueUrl=queue_url, MaxNumberOfMessages=10, WaitTimeSeconds=remaining)
Issue-Key: cloudwatch__ecr__ecs.ecs-task-state-change-without-matching-rule-pattern-not-delivered|_poll_for_event#10|Timeout|resp = sqs.receive_message(QueueUrl=queue_url, MaxNumberOfMessages=10, WaitTimeSeconds=remaining)
Issue-Commit: c800ab7c5239861a02dbf264414a9c433c9f8b92

# cloudwatch__ecr__ecs: no 'ECS Task State Change' event ever reaches an EventBridge rule's SQS target, so both task-state eventing checks hang to their budget (1 cause)

> _Note: this issue was identified against the code base at commit `c800ab7c5239861a02dbf264414a9c433c9f8b92`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
RunTask

## Description
Cause 1 of 1: an ECS task's lifecycle transitions publish no `ECS Task State Change` event onto the default EventBridge bus (or, if published, the event never reaches a matching rule's SQS target), so every scenario that observes a task transition through EventBridge stalls and reaches no verdict.

Failing check ids for this cause: cloudwatch__ecr__ecs.ecs-task-state-change-emits-eventbridge-event, cloudwatch__ecr__ecs.ecs-task-state-change-without-matching-rule-pattern-not-delivered.

AWS: recorded behavior only — the ECS Smithy model does not model eventing (RunTask/DescribeTasks carry the task's `lastStatus`; nothing in the model describes event publication), so the requirement comes from the recordings and from documented ECS behavior: every change of a task's `lastStatus` (PROVISIONING -> PENDING -> RUNNING -> DEPROVISIONING -> STOPPED) is published to the account's DEFAULT EventBridge bus as one event with `source` = "aws.ecs", `detail-type` = "ECS Task State Change", and a `detail` object carrying at least `taskArn`, `clusterArn`, `lastStatus` and `desiredStatus` — `taskArn`/`clusterArn` being the ARNs of the task and cluster from the request/state, `lastStatus` the status just entered. An ENABLED rule whose pattern matches (here `source`+`detail-type`+`detail.clusterArn`, and in the second check additionally `detail.lastStatus`) delivers the whole event envelope to its SQS target as the message body within seconds of the transition; a rule whose `detail.lastStatus` filter names a value ECS never emits ("DELETED") delivers nothing, and broadening that same rule to `lastStatus: ["STOPPED"]` then delivers the STOPPED event for a subsequent task. Both the positive and the negative half of that differential are AWS-observable.

Emulator: neither half is observable. The positive check wires the rule to an SQS queue, runs a minimal Fargate task that exits 0, and then polls the queue for any `ECS Task State Change` event carrying the task's taskArn; nothing matching ever arrives and the check is killed at its 60.0s budget ('Error: Check timed out after 60.0s') before it can assert that RUNNING and STOPPED were both seen or that `source`/`detail.clusterArn` are correct. The negative/differential check behaves the same way: it never gets past waiting on the task-state events, so its deliberate `lastStatus: ["DELETED"]` non-delivery and its positive control (same rule broadened to `lastStatus: ["STOPPED"]` must then deliver) are both ungraded — the emulator produces no verdict at all, not a wrong one.

Why: a client that reacts to task lifecycle through EventBridge — deployment watchers, task-failure alarms, SQS/Lambda consumers of `ECS Task State Change`, anything keying off `detail.lastStatus` — sees an ECS that starts and stops tasks silently. Event-driven code that is correct against AWS simply never fires here, and because the negative half is also unobservable the emulator cannot be used to prove that an event-pattern filter is correctly scoped either (a mis-scoped pattern and a never-published event look identical).

Fix: the ECS task lifecycle state machine — the component that advances a task's `lastStatus` must publish an aws.ecs `ECS Task State Change` event onto the default EventBridge bus on each transition, with the task/cluster ARNs and status fields in `detail`; and the default-bus rule-matching plus SQS target-delivery path must accept and deliver aws.ecs events (pattern matching on `detail.clusterArn`/`detail.lastStatus` included). Note the similar open issues 20261130T023848Z-autoscaling-ecs-elbv2-the-eventbridge-sqs-target-permission.md (ECS Task State Change SQS-target permission differential, filed under autoscaling__ecs__elbv2) and 20261111T030649Z-ecs-events-logs-sqs-an-oom-killed-ecs.md / 20261104T062603Z-ecs-events-logs-sqs-a-container-oom-kill.md (OOM detail fields) — neither carries these two checks' replay keys, and they describe the detail CONTENT of an event rather than the absence of any task-state event on this path.

Traces: cloudwatch__ecr__ecs.ecs-task-state-change-emits-eventbridge-event (positive emission, RUNNING+STOPPED), cloudwatch__ecr__ecs.ecs-task-state-change-without-matching-rule-pattern-not-delivered (negative-then-broadened differential).

## Evidence
Expected (AWS): after RunTask on a Fargate cluster with an ENABLED rule {"source":["aws.ecs"],"detail-type":["ECS Task State Change"],"detail":{"clusterArn":[<cluster arn>]}} targeting an SQS queue, the queue receives events whose body has source="aws.ecs", detail-type="ECS Task State Change", detail.taskArn = the RunTask task ARN, detail.clusterArn = the cluster ARN, and detail.lastStatus taking the values RUNNING and then STOPPED. With the pattern narrowed to detail.lastStatus=["DELETED"] nothing is delivered while DescribeTasks still reports lastStatus="STOPPED"; re-PutRule'ing the same rule to detail.lastStatus=["STOPPED"] then delivers the STOPPED event for the next task.

Actual (emulator): no message matching detail-type="ECS Task State Change" with the task's taskArn is ever received. Both checks are terminated by the harness: 'Error: Check timed out after 60.0s' — cloudwatch__ecr__ecs.ecs-task-state-change-emits-eventbridge-event never reaches its `assert "RUNNING" in statuses` / `assert "STOPPED" in statuses`, and cloudwatch__ecr__ecs.ecs-task-state-change-without-matching-rule-pattern-not-delivered never reaches its `assert delivered is not None, "no event delivered after broadening the rule pattern to match lastStatus"` positive control. (The task ARNs, cluster ARNs, queue URLs and rule names in any single run are per-run values, not part of the requirement; the fixed parts are source="aws.ecs", detail-type="ECS Task State Change" and the detail members taskArn/clusterArn/lastStatus.)

## Steps to Reproduce
1. Create an ECS cluster and an SQS queue; set a queue policy allowing events.amazonaws.com to sqs:SendMessage to the queue ARN.
2. events.PutRule(Name=<r>, State="ENABLED", EventPattern={"source":["aws.ecs"],"detail-type":["ECS Task State Change"],"detail":{"clusterArn":[<cluster arn>]}}) and events.PutTargets(Rule=<r>, Targets=[{Id:"t1", Arn:<queue arn>}]).
3. RegisterTaskDefinition for a Fargate task whose command is ["/bin/sh","-c","exit 0"] and RunTask it on the cluster with an execution role.
4. Poll sqs.ReceiveMessage on the queue for bodies with detail-type=="ECS Task State Change" and detail.taskArn == the RunTask task ARN. Observe that none arrive, while ecs.DescribeTasks shows the task reaching lastStatus="STOPPED".
5. Repeat with the rule pattern narrowed to detail.lastStatus=["DELETED"] (expect no delivery), then PutRule the SAME rule with detail.lastStatus=["STOPPED"] and RunTask again: observe that the broadened rule still delivers nothing.
