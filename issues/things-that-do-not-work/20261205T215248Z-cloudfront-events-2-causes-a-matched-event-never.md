Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudfront__events.cloudfront-distribution-inprogress-event-filtered-by-pattern cloudfront__events.eventbridge-rule-role-arn-wrong-trust-execution-not-started
Issue-Key: cloudfront__events.cloudfront-distribution-inprogress-event-filtered-by-pattern|_drain_queue#9|Timeout|resp = sqs.receive_message(
Issue-Key: cloudfront__events.eventbridge-rule-role-arn-wrong-trust-execution-not-started|_wait_for_execution_with_marker#29|Timeout|time.sleep(3)
Issue-Commit: 134ca497de578e99aec6a642fd7a28e0ec4b18e3

# cloudfront__events: 2 causes — a matched event never reaches an SQS target and never starts a Step Functions target execution, so both negative-delivery checks reach no verdict

> _Note: this issue was identified against the code base at commit `134ca497de578e99aec6a642fd7a28e0ec4b18e3`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutEvents

## Description
Two net-new causes in the EventBridge rule -> target delivery path exercised by the CloudFront eventing checks. Both are negative-delivery (bounded-absence) checks: each asserts that a non-matching / not-permitted event produces NO target effect, and each proves the observation channel works with a positive control that MUST produce the target effect. In the emulator the positive control never happens, so neither check can reach a verdict and both are killed at the suite's 60 s cap with no diagnosis. The already-open issue 20261024T182555Z-cloudfront-events-a-matched-eventbridge-rule-never-produces.md describes the same component for three OTHER checks (Lambda and SNS targets) and does not carry these two checks' replay keys — these two causes (an SQS target and a Step Functions target with a target RoleArn) must be closed with them.

Cause 1 of 2: a matching event is never delivered to a rule's SQS target, so the detail-pattern filtering differential is unobservable. Failing check: cloudfront__events.cloudfront-distribution-inprogress-event-filtered-by-pattern.
AWS: recorded behavior only — the EventBridge Smithy model (service com.amazonaws.eventbridge, PutRule/PutTargets/PutEvents) models the API surface, not delivery; PutTargets input is Rule (required) + Targets (TargetList, 1..100) and answers FailedEntryCount 0 / no FailedEntries on success. The recording shows: PutEvents with two entries on the default bus (source sim2real.cloudfront, detail-type "CloudFront Distribution State Change") answers FailedEntryCount 0, and the rule whose EventPattern is {"source":[...],"detail-type":[...],"detail":{"state":["Deployed"]}} delivers exactly the entry whose detail.state is "Deployed" to its SQS target — the SQS message Body is the full event envelope and contains that entry's detail — while the sibling entry with detail.state "InProgress" is delivered to no target.
Emulator: ReceiveMessage on the target queue returns no message carrying the Deployed entry for the whole polling window; the check's positive-control assertion ("the Deployed event was never delivered") is never satisfiable and the check is cut off: "Error: Check timed out after 60.0s".
Why: a client cannot tell "filtered out by the pattern" from "delivered to nothing" — both look like silence. Every CloudFront state-change fan-out to a queue (distribution Deployed/InProgress notification, downstream cache or inventory updates) silently does nothing, and a pattern regression that over-delivers would be invisible because nothing is delivered at all.
Fix: the rule-matching and target-dispatch path of the eventbridge/cloudwatchevents service (the PutEvents dispatch that evaluates each stored rule's EventPattern and invokes each stored target), plus the SQS target invoker that must SendMessage the matched event envelope to the target queue ARN.
Traces: cloudfront__events.cloudfront-distribution-inprogress-event-filtered-by-pattern.

Cause 2 of 2: a matching event never starts a Step Functions execution through a target RoleArn, so the target-role trust boundary is unobservable. Failing check: cloudfront__events.eventbridge-rule-role-arn-wrong-trust-execution-not-started.
AWS: recorded behavior only for delivery; the model does state the member — Target.RoleArn is documented as "The Amazon Resource Name (ARN) of the IAM role to be used for this target when the rule is triggered. If one rule triggers multiple targets, you can use a different IAM role for each target." The recording shows: with a target RoleArn whose trust policy allows only lambda.amazonaws.com, a matching event starts NO execution of the target state machine (EventBridge cannot assume the role and does not retry that failure); re-pointing the same target at a role that trusts events.amazonaws.com and holds states:StartExecution on that state machine makes the same event start an execution whose input carries the delivered event envelope (detail.marker equal to the marker the request put in Detail), and that execution reaches status SUCCEEDED.
Emulator: no execution with the sent marker ever appears in ListExecutions for either role, so the permitted path produces nothing and the check's positive control ("must start an execution") can never pass; the check is cut off: "Error: Check timed out after 60.0s". The refusal side is therefore vacuous — it reads as correct for the wrong reason.
Why: a client relying on an EventBridge rule to drive a Step Functions workflow gets no execution at all, and an authorization regression is undetectable: an un-trusted role and a correctly trusted role are indistinguishable because neither delivers. The trust-policy boundary (only a role trusting events.amazonaws.com may be assumed for a target) is not enforced — it is merely never reached.
Fix: the same PutEvents target-dispatch path in the eventbridge/cloudwatchevents service plus its Step Functions target invoker (StartExecution with the event envelope as input), and the AssumeRole of Target.RoleArn with trust-policy evaluation against the events.amazonaws.com service principal before invoking the target.
Traces: cloudfront__events.eventbridge-rule-role-arn-wrong-trust-execution-not-started.

## Evidence
Replay output, verbatim tails (suite report, ### cloudfront__events):
- [mismatch] cloudfront__events.cloudfront-distribution-inprogress-event-filtered-by-pattern — "Error: Check timed out after 60.0s". Check doc: "A rule pattern filtering on detail.state=Deployed does not match an InProgress state event, so no message is delivered to the target queue, while a sibling Deployed event from the same put_events call IS delivered (positive control)." The check asserts put_events returns FailedEntryCount 0 (it does), then drains the target queue and requires any body to contain the Deployed marker; no such message ever arrives.
- [mismatch] cloudfront__events.eventbridge-rule-role-arn-wrong-trust-execution-not-started — "Error: Check timed out after 60.0s". Check doc: "A matching event starts no Step Functions execution while the target RoleArn trusts only lambda.amazonaws.com; re-pointed at a role trusting events.amazonaws.com, the same rule starts an execution that reaches SUCCEEDED." The check resends fresh events (new marker each time) and polls ListExecutions/DescribeExecution for an execution whose input detail.marker equals the sent marker; none ever appears, so neither the bounded-absence assertion nor the positive control is graded.
Model citations: Smithy com.amazonaws.eventbridge PutTargets — input Rule (required, 1..64, ^[\.\-_A-Za-z0-9]+$) + Targets (TargetList 1..100, required), output FailedEntryCount/FailedEntries, errors ResourceNotFoundException/LimitExceededException/ConcurrentModificationException/ManagedRuleException/InternalException; Target.RoleArn documented as the IAM role to be used for this target when the rule is triggered. Delivery itself is not modelled, hence "recorded behavior only" above.
Note: the marker strings, distribution ids and queue/state-machine names in the checks are per-run generated values; the requirement is that the matched entry's envelope reaches the target at all, not any literal value.

## Steps to Reproduce
Cause 1:
1. PutRule with EventPattern {"source":["sim2real.cloudfront"],"detail-type":["CloudFront Distribution State Change"],"detail":{"state":["Deployed"]}}, State ENABLED.
2. CreateQueue, read its QueueArn, set a queue Policy allowing events.amazonaws.com sqs:SendMessage conditioned on the rule ARN, then PutTargets with that queue ARN.
3. PutEvents with two entries of that source/detail-type — one with detail.state "InProgress", one with detail.state "Deployed" (each detail carrying a unique marker). Observe FailedEntryCount 0.
4. ReceiveMessage on the queue: AWS delivers exactly the Deployed entry's envelope and never the InProgress one. The emulator delivers neither, so the check exhausts the 60 s cap.

Cause 2:
1. CreateRole for Step Functions (trusts states.amazonaws.com) and CreateStateMachine (STANDARD, a single Pass state).
2. CreateRole "bad" trusting only lambda.amazonaws.com, with an inline policy allowing states:StartExecution on that state machine.
3. PutRule with EventPattern {"source":["sim2real.cloudfront"],"detail-type":["CloudFront Distribution Event (Simulated)"],"detail":{"eventName":["CreateInvalidation"]}} and PutTargets with Arn = the state-machine ARN and RoleArn = the bad role.
4. PutEvents with a matching entry carrying a unique detail.marker — no execution must start (AWS: the role cannot be assumed).
5. PutTargets again for the same target Id with RoleArn = a role trusting events.amazonaws.com and holding states:StartExecution, then PutEvents another matching entry. AWS starts an execution whose input detail.marker is that marker and it reaches SUCCEEDED. In the emulator ListExecutions stays empty for both roles and the check is killed at the 60 s cap.

Or replay the two check ids in trace_ids.
