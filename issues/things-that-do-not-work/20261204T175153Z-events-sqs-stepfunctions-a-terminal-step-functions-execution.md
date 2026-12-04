Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: events__sqs__stepfunctions.step-functions-execution-status-change-reaches-the-default-bus
Issue-Key: events__sqs__stepfunctions.step-functions-execution-status-change-reaches-the-default-bus|_drain#37|Timeout|resp = sqs.receive_message(QueueUrl=queue_url, MaxNumberOfMessages=10, WaitTimeSeconds=wait)
Issue-Commit: 41a37a33275e51a59c8990b41953ba07fd79f05e

# events__sqs__stepfunctions: a terminal Step Functions execution publishes no 'Step Functions Execution Status Change' event to the default EventBridge bus, so an SQS-targeted rule never receives it

> _Note: this issue was identified against the code base at commit `41a37a33275e51a59c8990b41953ba07fd79f05e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StartExecution

## Description
Cause 1 of 1: an execution that reaches a terminal status emits nothing on the DEFAULT event bus, so an EventBridge rule filtered on that state machine's ARN and status with an SQS target is never delivered to, and the check exhausts its budget. Failing check: events__sqs__stepfunctions.step-functions-execution-status-change-reaches-the-default-bus.

AWS: Step Functions publishes execution status changes to the DEFAULT event bus with `source` = `aws.states` and `detail-type` = `Step Functions Execution Status Change` (https://docs.aws.amazon.com/eventbridge/latest/ref/events-ref-states.html). The envelope's `resources` carries the execution ARN; `detail` carries executionArn, stateMachineArn, name, status (one of the modeled sfn ExecutionStatus values RUNNING/SUCCEEDED/FAILED/TIMED_OUT/ABORTED), startDate, stopDate, input and output, with startDate/stopDate as epoch MILLISECONDS. Delivery is best effort but observable well inside an ordinary poll window; the exact detail body beyond those members is recorded behavior only.

Emulator: two rules are created on the default bus, identical except for the status they admit (SUCCEEDED and FAILED), each with an SQS target; a Pass-only state machine is started repeatedly and reaches SUCCEEDED per DescribeExecution, yet nothing is ever delivered to either queue. The replay ends with `Error: Check timed out after 60.0s` while polling the SUCCEEDED queue, so the positive delivery is never observed. Because the positive control never arrives, the check's twin calibrated negative — that the otherwise-identical FAILED rule must NOT match, since a Pass-only machine cannot reach FAILED — is also ungradable: an absence proves nothing when no event is ever published. The downstream assertions on the detail body (the executionArn/stateMachineArn/name identity and the startDate/stopDate millisecond bracket) are therefore unverified too.

Why: any consumer that reacts to a workflow reaching a terminal status — an SQS queue, a Lambda, a pipe — never fires, and a client cannot distinguish "the workflow did not run" from "the status event was never published". Event-driven orchestration built on aws.states status changes silently stalls with no error anywhere.

Fix: the Step Functions execution status-transition path must publish the Execution Status Change envelope to the default EventBridge bus on every transition (including the terminal one), so the events rule-matching and SQS target-delivery path can carry it.

Related filing: open issue 20261107T042814Z-events-stepfunctions-an-execution-reaching-a-terminal-status.md (and 20261029T182228Z-events-sfn-step-functions-publishes-no-execution-status-change-event.md) describe the same missing publication grounded in the sibling check events__stepfunctions.execution-status-change-event-reaches-the-default-bus; this run did not report that issue as owning this check's replay key, so it is clustered and filed here. A fixer should treat them as one defect and re-replay this check id as well.

Traces: events__sqs__stepfunctions.step-functions-execution-status-change-reaches-the-default-bus.

## Evidence
Expected (AWS): the SQS target of a default-bus rule matching {"source":["aws.states"],"detail-type":["Step Functions Execution Status Change"],"detail":{"stateMachineArn":[<arn>],"status":["SUCCEEDED"]}} receives at least one message whose detail.executionArn is the started execution and whose detail.status is SUCCEEDED, within the check's delivery budget; the identical rule filtered on status FAILED receives nothing.
Actual (emulator): `Error: Check timed out after 60.0s` — DescribeExecution reports the execution SUCCEEDED, but neither SQS queue is ever written to, so no envelope is published at all and the calibrated FAILED-absence window cannot be established.

## Steps to Reproduce
1. CreateStateMachine with a single Pass state ({"StartAt":"Passthrough","States":{"Passthrough":{"Type":"Pass","Result":{"ok":true,"n":7},"End":true}}}) under a states.amazonaws.com role.
2. CreateQueue twice (one for SUCCEEDED, one for FAILED) with a queue policy admitting events.amazonaws.com.
3. PutRule on the DEFAULT bus with pattern {"source":["aws.states"],"detail-type":["Step Functions Execution Status Change"],"detail":{"stateMachineArn":[<arn>],"status":["SUCCEEDED"]}} + PutTargets to the first queue; repeat with status FAILED + the second queue.
4. StartExecution; poll DescribeExecution until SUCCEEDED.
5. ReceiveMessage on the SUCCEEDED queue: nothing ever arrives.
6. Re-replay the check in trace_ids to confirm.
