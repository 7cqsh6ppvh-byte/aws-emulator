Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: events__sqs__stepfunctions.step-functions-execution-status-change-reaches-the-default-bus
Issue-Key: events__sqs__stepfunctions.step-functions-execution-status-change-reaches-the-default-bus|_drain#37|Timeout|resp = sqs.receive_message(QueueUrl=queue_url, MaxNumberOfMessages=10, WaitTimeSeconds=wait)
Issue-Commit: 267739cde098f2e32a9884b7830de1850dc87929

# events__sqs__stepfunctions: a Step Functions execution status change never reaches the default event bus, so no aws.states status-change event is ever delivered to a matching rule

> _Note: this issue was identified against the code base at commit `267739cde098f2e32a9884b7830de1850dc87929`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Resolution

One real dependency on the publication path this report names is removed; the recorded check's
TIMEOUT is unchanged and is still not reproducible. Both halves are stated here so the next
reader is not misled — as they were in
`issues/things-that-now-work/20261126T124030Z-events-sqs-stepfunctions-a-succeeded-execution-publishes-no.md`,
whose advice this resolution follows.

What is fixed: the delivery of an execution's terminal status change to the consumer waiting for
it depended on ONE in-process task of Step Functions' own. The transition falls due after the
call that started the execution has answered, and the hand-over that publishes it onto the
default bus was reachable only from this service's own operations and from the background clock
those operations start — while a client that reacts to a workflow through EventBridge calls
Amazon SQS and nothing else, by design. Nothing else in the emulator could materialise the
transition or hand over the queued change, so a clock that does not run leaves the consumer
waiting for ever with nothing to show for it. The hand-over is now recorded in the engine's
register of the deliveries one service owes another service's queue
(`services/common/src/due_queue_deliveries.rs`), and `ReceiveMessage` asks that register before
it decides what there is to deliver, exactly as a metric read asks
`services/common/src/due_metric_publishers.rs` for the datapoints a resource's own cadence owes.
Whatever materialises the transition — a call to Step Functions, its clock, or the consumer's own
read of the queue a rule targets — now takes the SAME batch out of the one queue in one critical
section, so the transition still publishes exactly one event.

What is NOT fixed: `events__sqs__stepfunctions.step-functions-execution-status-change-reaches-the-default-bus`
still ends `Check timed out after 60.0s`, unchanged by this fix as it was by the three before it.
The report's stronger claim — that an execution reaching a terminal status publishes nothing onto
the default bus — is contradicted by
`core/router/tests/all/sfn_status_change_without_a_further_step_functions_call.rs`, which drives
the recorded steps on the emulator a client STARTS and makes NO Step Functions call after the
start: the envelope reaches the queue of the rule naming that state machine and that status in
about half a second, in three Regions, with the default bus named and with both requests left to
fall back to it, with the queue's grant scoped by the ARN the rule has not been created with
yet, and with the twin rule on the status the run never entered staying empty. A fixer picking
the check up again should start from what that suite does NOT cover — the harness's own wire
(its SDK's protocol choice for Amazon SQS, its long-poll span, the members its `PutTargets` and
`PutRule` carry) and the possibility that the check needs more wall clock than the 60 s cap
allows, its own liveness budget being 150 s — and not from "nothing is published".

## Operation
StartExecution

## Description
One net-new root cause under the service heading events__sqs__stepfunctions. Cause 1 of 1: a Step Functions execution that reaches a terminal status publishes no "Step Functions Execution Status Change" event onto the default event bus, so a rule filtered on that source/detail-type/stateMachineArn/status never matches and the check is cut off at the harness cap with nothing delivered.

AWS: when a Standard state-machine execution changes to a terminal status, Step Functions publishes a status-change event to the account's DEFAULT event bus on a best-effort basis (EventBridge events-ref for aws.states). The envelope carries source "aws.states", detail-type "Step Functions Execution Status Change", the executing account, the execution's Region, and the execution ARN inside `resources`. Its `detail` carries executionArn (the ARN StartExecution returned), stateMachineArn (the ARN CreateStateMachine returned), name (the execution name the caller chose), status (here SUCCEEDED), startDate and stopDate as integer epoch MILLISECONDS with startDate <= stopDate inside the execution's real window, output (the JSON-encoded result of the terminal state — for a single Pass state, that state's Result) and outputDetails.included = true when the output is small enough to be inlined. A PutRule on the default bus whose EventPattern is {"source":["aws.states"],"detail-type":["Step Functions Execution Status Change"],"detail":{"stateMachineArn":[<arn>],"status":["SUCCEEDED"]}} with an SQS target therefore receives that envelope, and an otherwise identical rule filtered on "status":["FAILED"] receives nothing. These are AWS service-event semantics, not Smithy-modelled shapes — Smithy (com-amazonaws-eventbridge-awsevents / com-amazonaws-sfn-awsstepfunctions) models PutRule/PutTargets/StartExecution but not the emitted aws.states event, so the envelope and detail requirements above are recorded behavior and AWS documentation only. (Any single run's ARNs, execution name and timestamps fill those fields; they are not part of the requirement.)

Emulator: no status-change event is observed. The check is terminated with `Error: Check timed out after 60.0s` inside its liveness loop, which starts a FRESH execution per attempt (precisely because AWS delivery is best-effort) and long-polls the SUCCEEDED-rule queue for 15s after each one, for up to 150s, matching the arriving envelope to its own execution by detail.executionArn. Nothing matching ever arrives, so the emulator either does not publish aws.states execution status-change events to the default bus at all, or publishes an envelope the modelled pattern cannot match. Every downstream requirement is unverified by consequence: the envelope's source/detail-type/account/region/resources, detail.executionArn/stateMachineArn/name/status, the millisecond unit and ordering of startDate/stopDate, detail.output and outputDetails.included, and the negative control that the FAILED-filtered twin rule stays empty.

Why: a client that observes workflow completion through EventBridge — the documented, polling-free way to chain a state machine to downstream work or to alert on failures — receives nothing. Every such consumer appears permanently idle: no completion fan-out, no failure alarm, no audit record, and no way to distinguish "the execution has not finished" from "the event was never published". Because the sibling negative control is also unobservable, an implementation that later publishes the event but ignores the `detail.status` filter would additionally deliver failures to success-only consumers undetected.

Fix: the Step Functions execution lifecycle must emit a status-change event into the EventBridge default-bus ingestion path on every terminal transition, with the envelope and detail fields above (notably integer-millisecond startDate/stopDate, the execution ARN in `resources`, and output/outputDetails); and the events rule-matching path must evaluate the nested detail.stateMachineArn/detail.status pattern against it so the SUCCEEDED rule matches and the FAILED rule does not. The SQS-target delivery leg itself is exercised successfully by other checks in this heading (19/20 passing), so the gap is the emission and its matching, not SendMessage.

Traces: events__sqs__stepfunctions.step-functions-execution-status-change-reaches-the-default-bus.

## Evidence
Replay verdict: [mismatch] events__sqs__stepfunctions.step-functions-execution-status-change-reaches-the-default-bus — `Error: Check timed out after 60.0s`.

Expected (AWS): after StartExecution on a Pass-only Standard state machine, the SUCCEEDED-filtered rule's queue receives one message whose parsed body satisfies source == "aws.states", detail-type == "Step Functions Execution Status Change", account == the caller's account, region == the request Region, the execution ARN present in resources[], and detail == {executionArn: <the ARN StartExecution returned>, stateMachineArn: <the ARN CreateStateMachine returned>, name: <the chosen execution name>, status: "SUCCEEDED", startDate/stopDate: integer epoch milliseconds with startDate <= stopDate inside the measured window, output: the Pass state's Result as JSON, outputDetails: {included: true}}. The FAILED-filtered twin rule's queue drains empty and reports ApproximateNumberOfMessages "0", with both rules still carrying their SQS target.

Actual (emulator): the check is cut off at the 60s harness cap inside its own 150s liveness loop (a fresh execution started per attempt, each followed by a 15s long-poll drain of the SUCCEEDED queue, matched by detail.executionArn). No envelope with a matching detail.executionArn ever arrives; the check's own failure text for that loop is 'no "Step Functions Execution Status Change" event for state machine <arn> reached <queue url> after N executions over 150.0s. Either Step Functions is not publishing to the default bus at all, or the rule never matched.' DescribeExecution is never consulted, so not one of the envelope, detail, timestamp-unit, output or negative-control assertions is reported.

Context: this heading reports 19/20 passing, i.e. PutRule/PutTargets and EventBridge->SQS delivery work here; the absent observable is the aws.states service event itself.

## Steps to Reproduce
1. iam.CreateRole with a trust policy allowing Principal {"Service":"states.amazonaws.com"} sts:AssumeRole.
2. stepfunctions.CreateStateMachine(name=<name>, type="STANDARD", roleArn=<role arn>, definition={"StartAt":"Passthrough","States":{"Passthrough":{"Type":"Pass","Result":{"ok":true,"n":7},"End":true}}}).
3. Create two SQS queues; on each set a policy allowing Principal {"Service":"events.amazonaws.com"} sqs:SendMessage on that queue's ARN conditioned ArnEquals aws:SourceArn = the rule ARN created next.
4. events.PutRule on the DEFAULT bus with EventPattern {"source":["aws.states"],"detail-type":["Step Functions Execution Status Change"],"detail":{"stateMachineArn":[<sm arn>],"status":["SUCCEEDED"]}} and events.PutTargets with the first queue; repeat with an identical rule whose only difference is "status":["FAILED"], targeting the second queue.
5. stepfunctions.StartExecution(stateMachineArn=<sm arn>, name=<unique>, input={"attempt":1}); then ReceiveMessage (MaxNumberOfMessages=10, WaitTimeSeconds=5) on the SUCCEEDED queue for ~15s and look for a body whose detail.executionArn equals the ARN StartExecution returned. Repeat with a fresh execution name until observed.
   Expected: such a message arrives. Observed: none arrives, for any attempt.
6. On the envelope that arrives, assert the source/detail-type/account/region/resources and detail fields listed in the evidence; then drain the FAILED queue over a bounded window and assert it is empty and ApproximateNumberOfMessages == "0", with ListTargetsByRule still non-empty for both rules.
