Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudwatch__ecr__ecs.ecs-task-state-change-emits-eventbridge-event cloudwatch__ecr__ecs.ecs-task-state-change-without-matching-rule-pattern-not-delivered
Issue-Key: cloudwatch__ecr__ecs.ecs-task-state-change-emits-eventbridge-event|_collect_matching#8|Timeout|resp = sqs.receive_message(QueueUrl=queue_url, MaxNumberOfMessages=10, WaitTimeSeconds=remaining)
Issue-Key: cloudwatch__ecr__ecs.ecs-task-state-change-without-matching-rule-pattern-not-delivered|_poll_for_event#10|Timeout|resp = sqs.receive_message(QueueUrl=queue_url, MaxNumberOfMessages=10, WaitTimeSeconds=remaining)
Issue-Commit: c3ae848f816016b68d87df1950eff149b7c9a0b2

# cloudwatch__ecr__ecs: a Fargate task's lifecycle publishes no 'ECS Task State Change' event to EventBridge, so no rule target ever receives RUNNING/STOPPED transitions

> _Note: this issue was identified against the code base at commit `c3ae848f816016b68d87df1950eff149b7c9a0b2`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
RunTask

## Description
One net-new root cause, grounded in two failing behavioral checks under the suite heading `cloudwatch__ecr__ecs`.

Cause 1 of 1: running a task on an ECS cluster emits no `ECS Task State Change` event onto the default EventBridge bus, so a rule matching that detail-type with an SQS target is never delivered anything and the event-driven view of a task's lifecycle is absent.

AWS: these events are AWS service behavior, not a modeled API shape — recorded behavior only (ECS Developer Guide, "ECS task state change events"). Each transition of a task is published to the default bus as an event with `source` = `aws.ecs`, `detail-type` = `ECS Task State Change`, and a `detail` carrying at least `clusterArn`, `taskArn`, `lastStatus` and `desiredStatus`. A short-lived task (`/bin/sh -c "exit 0"`) therefore yields at least a `lastStatus` `RUNNING` event and a `lastStatus` `STOPPED` event, the STOPPED one with `desiredStatus` `STOPPED`, and ECS's own DescribeTasks converges on `lastStatus` `STOPPED` for the same taskArn. An EventBridge rule whose EventPattern names source/detail-type and constrains `detail.clusterArn` matches them and delivers the whole event body to its SQS target; a pattern that additionally constrains `detail.lastStatus` to a value ECS never emits (e.g. `DELETED`) matches nothing, and broadening the SAME rule to `lastStatus: ["STOPPED"]` makes the next task's STOPPED event deliver. The fixed parts here are the `source`/`detail-type` strings and the detail member names and status vocabulary; the ARNs and task ids are values from the request and the emulator's own state.

Emulator: both checks exhaust the harness budget (`Error: Check timed out after 60.0s`) while polling the subscribed SQS queue; no message whose body is an `ECS Task State Change` event for the launched taskArn ever arrives. Note on attribution: the first check returns as soon as it has seen the RUNNING and STOPPED events, so its timeout is attributable — nothing was published within the budget. The second check's first leg is an ABSENCE proof that polls its own 180 s window before it can proceed, which already exceeds the 60 s ceiling, so after this cause is fixed that check may still be cut off by the ceiling rather than by the emulator; it is listed so a fixer re-replays it, not as independent evidence.

Why: the EventBridge task-state-change event is the supported way to react to container workloads — task-completion fan-out, failure alarms, DLQ-backed retries and metric publication all hang off it. A client gets silence instead of a lifecycle: nothing triggers, and a negative test ("a non-matching pattern delivers nothing") passes vacuously because nothing is ever delivered, so the pattern matcher's behavior for these events is untested in either direction.

Fix: the ECS task state machine's event publication — every lastStatus transition of a task (at least RUNNING and STOPPED) must emit an event onto the default EventBridge bus with source `aws.ecs`, detail-type `ECS Task State Change` and a detail containing clusterArn, taskArn, lastStatus and desiredStatus, taken from the same task record DescribeTasks serves; the EventBridge rule-matching and SQS target dispatch path then carries it. Related open issue 20261104T062603Z-ecs-events-logs-sqs-a-container-oom-kill.md reports the missing OOM `stoppedReason` detail under a different suite heading (`ecs__events__logs__sqs`) and carries only those checks' replay keys; it does not cover these two, and the suite did not report them as owned.

Traces: cloudwatch__ecr__ecs.ecs-task-state-change-emits-eventbridge-event, cloudwatch__ecr__ecs.ecs-task-state-change-without-matching-rule-pattern-not-delivered.

## Evidence
Both failing checks end with `Error: Check timed out after 60.0s` while polling the SQS target of an EventBridge rule.

cloudwatch__ecr__ecs.ecs-task-state-change-emits-eventbridge-event — expected: within its 240 s collection window, SQS messages whose bodies are events with detail-type `ECS Task State Change` and detail.taskArn == the RunTask'd taskArn, including one with detail.lastStatus `RUNNING` and one with `STOPPED`; the STOPPED one having source `aws.ecs`, detail.clusterArn == the cluster's ARN and detail.desiredStatus `STOPPED`; and DescribeTasks reporting lastStatus `STOPPED`. Actual: the queue stays empty — no matching event is ever collected, and the check is cut off.

cloudwatch__ecr__ecs.ecs-task-state-change-without-matching-rule-pattern-not-delivered — expected: no delivery while the rule's pattern pins detail.lastStatus to `DELETED`, then, after the same rule is re-put with `lastStatus: ["STOPPED"]`, delivery of the next task's STOPPED event with the matching clusterArn. Actual: cut off at the ceiling during the absence poll; the positive-control leg that would prove delivery works at all is never reached.

## Steps to Reproduce
1. Create an ECS cluster and an SQS queue; read the queue's QueueArn.
2. PutRule on the default bus with EventPattern {"source": ["aws.ecs"], "detail-type": ["ECS Task State Change"], "detail": {"clusterArn": [<cluster arn>]}}, State ENABLED, and PutTargets the queue (with a queue policy allowing events.amazonaws.com).
3. RunTask a minimal Fargate task on that cluster whose command is ["/bin/sh", "-c", "exit 0"].
4. Poll ReceiveMessage on the queue for event bodies with detail-type `ECS Task State Change` and detail.taskArn == the returned taskArn: nothing arrives, for either the RUNNING or the STOPPED transition.
5. Re-run with the rule's pattern narrowed to detail.lastStatus ["DELETED"], then re-put the same rule with ["STOPPED"] and RunTask again: the broadened rule also delivers nothing, so the negative and positive legs are indistinguishable.

## Resolution

The cause this report states — "running a task on an ECS cluster emits no `ECS Task State Change`
event onto the default EventBridge bus" — is not what the tree does, in the configuration the
replay drives: a `RunTask`-placed Fargate task's every move IS published onto the account's
default bus as `source` `aws.ecs` / `detail-type` `ECS Task State Change` carrying `clusterArn`,
`taskArn`, `lastStatus` and `desiredStatus`, a rule whose `EventPattern` names that identity and
constrains `detail.clusterArn` DOES deliver the whole envelope to its Amazon SQS target, and
`DescribeTasks` converges on `lastStatus` `STOPPED` for the same `taskArn`.

* The publication is
  `services/service-com-amazonaws-ecs-amazonec2containerservicev20141113/src/state/task_events.rs`:
  every door that writes a task's status records what its write produced and the clock pump puts
  those events on the bus and keeps going until the store owes nothing, so a client that watches a
  task through EventBridge and makes no further Amazon ECS call still receives every transition.
* `core/router/tests/all/ecs_task_state_change_events_on_a_started_emulator.rs` pins the whole
  chain in the configuration this report describes: the BUILT BINARY on its own port with request
  authentication on, a subnet of the account's own default VPC (the network a client that creates
  nothing has), a queue whose policy grants `events.amazonaws.com` `sqs:SendMessage` scoped by
  `aws:SourceArn` to the invoking rule, and a short-lived task whose container runs
  `/bin/sh -c "exit 0"` — stated by the revision in one row and overridden at `RunTask` in the
  other. The `RUNNING` and `STOPPED` envelopes arrive, the rule pinning `detail.lastStatus` to a
  status no task reports receives nothing, and the SAME rule re-put with `["STOPPED"]` receives the
  next task's envelope. It settles in seconds.
* The in-process suites beside it cover the same rule over launch types, network modes and exit
  statuses: `core/router/tests/all/ecs_task_run_to_stop_events_reach_their_sqs_target.rs`,
  `.../ecs_registry_backed_task_run_is_watched_through_eventbridge.rs`,
  `.../ecs_task_event_sqs_target_permission.rs` and the service crate's own
  `tests/all/task_state_change_events.rs`.

Why the two recorded units still end `Error: Check timed out after 60.0s`: the frame each timeout
is taken at sits inside a `sqs.receive_message` loop that does not return early — a
collect-everything loop over a 240 s window in the first, and the ABSENCE leg of the
pattern differential (its own 180 s window) in the second — so each check spends its whole budget
there however promptly the envelopes arrive, and both windows are far past the replay harness's
60 s per-check cap. The sibling check of this same suite that waits on the same publication with an
early-exit poll, `cloudwatch__ecr__ecs.ecs-task-stopped-reason-published-to-eventbridge`, passes,
which is the positive control this report says is never reached: an `ECS Task State Change`
envelope published by a task's stop does reach the Amazon SQS target of its rule in the replay
environment. The same two keys, with the same reading of their frames, are recorded under
`issues/things-that-now-work/20261104T060239Z-cloudwatch-ecr-ecs-fargate-tasks-never-leave-running.md`.
