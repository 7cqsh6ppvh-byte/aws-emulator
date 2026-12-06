Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudfront__events.cloudfront-distribution-inprogress-event-filtered-by-pattern cloudfront__events.eventbridge-rule-role-arn-wrong-trust-execution-not-started
Issue-Key: cloudfront__events.cloudfront-distribution-inprogress-event-filtered-by-pattern|_drain_queue#9|Timeout|resp = sqs.receive_message(
Issue-Key: cloudfront__events.eventbridge-rule-role-arn-wrong-trust-execution-not-started|_wait_for_execution_with_marker#29|Timeout|time.sleep(3)
Issue-Commit: c1d6f750c4dc793339c9fc0621bf0c4345f4c3f8

# cloudfront__events: 2 net-new causes — a pattern-matched event never reaches its SQS target, and a Step Functions target with a correctly-trusted RoleArn starts no execution

> _Note: this issue was identified against the code base at commit `c1d6f750c4dc793339c9fc0621bf0c4345f4c3f8`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutEvents

## Description
TWO net-new root causes in this service; both of this service's remaining failing checks consume their whole 60 s per-check budget without reaching a verdict. Neither check id is carried by any open issue's replay keys. The long-standing open issue 20261024T182555Z-cloudfront-events-a-matched-eventbridge-rule-never-produces.md describes the same component (EventBridge rule matching -> target delivery) for three OTHER, now-passing check ids, and 20261112T180518Z-cloudfront-events-3-net-new-causes-createinvalidation-performs.md covers CreateInvalidation authorization; neither covers the two causes below — close them with these ids.

Cause 1 of 2: an event that matches an enabled rule's event pattern is not delivered to the rule's SQS queue target.
AWS: recorded behavior only (the EventBridge model describes PutRule/PutTargets/PutEvents, not delivery). PutEvents with two entries on the default bus, against an ENABLED rule whose pattern is {"source":[...],"detail-type":["CloudFront Distribution State Change"],"detail":{"state":["Deployed"]}} and a single SQS target whose queue policy allows events.amazonaws.com sqs:SendMessage with aws:SourceArn equal to the rule ARN, answers FailedEntryCount 0 and then delivers EXACTLY the entry whose detail.state is "Deployed" to the queue, as a full EventBridge envelope body; the entry whose detail.state is "InProgress" is never delivered. The discriminating assertion is the positive control: the matching event must appear.
Emulator: the check never reaches either assertion. It polls the target queue with ReceiveMessage(WaitTimeSeconds=5) and is killed by the suite's 60 s cap ("Error: Check timed out after 60.0s"), i.e. the matching event's message is not observable in the target queue while the check runs. Because the run ends in silence, the emulator's behavior is indistinguishable from "matched but never delivered", which is the same symptom the cited open issue recorded for the earlier CloudFront eventing checks.
Why: a client that purges caches, notifies, or audits off a filtered CloudFront state-change rule sees nothing at all. Worse, silence is the expected outcome of the NEGATIVE half of this contract (the InProgress entry), so a consumer cannot tell a correctly-filtered-out event from a dropped matching one, and no retry or dead-letter signal is produced either.
Fix: the PutEvents dispatch path of the eventbridge/cloudwatchevents service — rule pattern evaluation for a nested `detail` matcher and the SQS target invoker that sends the envelope to the queue (including honoring the queue policy that permits events.amazonaws.com for the rule ARN).
Traces: cloudfront__events.cloudfront-distribution-inprogress-event-filtered-by-pattern.

Cause 2 of 2: a rule target that names a Step Functions state machine with a RoleArn whose trust policy DOES allow events.amazonaws.com still starts no execution.
AWS: recorded behavior only for the delivery; Smithy: PutTargets Target.RoleArn is documented as "The Amazon Resource Name (ARN) of the IAM role to be used for this target when the rule is triggered." EventBridge assumes that role to call states:StartExecution. With a role whose trust policy names lambda.amazonaws.com (and an identity policy allowing states:StartExecution on the state machine ARN), the AssumeRole fails and NO execution is ever created — ListExecutions/DescribeExecution never show an execution whose input carries the event's detail.marker. After PutTargets re-points the same target at a role trusting events.amazonaws.com, the next matching PutEvents DOES create an execution whose input contains the event (detail.marker) and that execution reaches status SUCCEEDED for a single Pass state machine.
Emulator: the check is killed by the suite's 60 s cap ("Error: Check timed out after 60.0s") and reaches no verdict. The two halves it must separate — no execution under the untrusted role, an execution that reaches SUCCEEDED under the correctly-trusted role — are never distinguished, so the emulator demonstrates no role-trust-dependent behavior on the Step Functions target path at all.
Why: the whole permission boundary of an EventBridge rule is unobservable. A client that mis-scopes a target role gets the same outcome (nothing) as one that scopes it correctly, so IAM misconfiguration is undetectable and correct configurations deliver nothing.
Fix: the target-invocation path of the eventbridge/cloudwatchevents service for a Step Functions target — assume the target's RoleArn (evaluating the role's trust policy for the events.amazonaws.com service principal), then call StartExecution with the event as input, and re-read the target's RoleArn after a PutTargets that overwrites the same target Id.
Traces: cloudfront__events.eventbridge-rule-role-arn-wrong-trust-execution-not-started.

## Evidence
Replay output, verbatim tails (suite: simparity-behavioral-aws-v1; cloudfront__events 62/64, both remaining failures below):
- [mismatch] cloudfront__events.cloudfront-distribution-inprogress-event-filtered-by-pattern — "Error: Check timed out after 60.0s". Check doc: "A rule pattern filtering on detail.state=Deployed does not match an InProgress state event, so no message is delivered to the target queue, while a sibling Deployed event from the same put_events call IS delivered (positive control)." The check asserts put_events returns FailedEntryCount == 0, then drains the queue and asserts `any(deployed_marker in b for b in bodies)` ("positive control failed: the Deployed event was never delivered") before asserting `not any(inprogress_marker in b ...)`. It is killed inside the ReceiveMessage(MaxNumberOfMessages=10, WaitTimeSeconds=5) drain loop, so neither assertion is reached.
- [mismatch] cloudfront__events.eventbridge-rule-role-arn-wrong-trust-execution-not-started — "Error: Check timed out after 60.0s". Check doc: "A matching event starts no Step Functions execution while the target RoleArn trusts only lambda.amazonaws.com; re-pointed at a role trusting events.amazonaws.com, the same rule starts an execution that reaches SUCCEEDED." The check creates a STANDARD state machine with a single Pass state, puts a rule on {"source":["sim2real.cloudfront"],"detail-type":["CloudFront Distribution Event (Simulated)"],"detail":{"eventName":["CreateInvalidation"]}}, puts the state machine as a target with the lambda-trusting RoleArn, asserts no execution appears whose input detail.marker matches, then re-puts the target with the events-trusting RoleArn and asserts an execution appears and `_wait_for_terminal_status(...) == "SUCCEEDED"`.
Note on wording of the diverging values: there is no HTTP status or error code to quote here — both causes are silent-delivery divergences on the PutEvents dispatch path; the recorded contract is the presence of the delivered SQS message body (an EventBridge envelope containing the event detail) and of a Step Functions execution whose `input` carries the event, not any particular marker, ARN, queue name or timestamp from one run (those are per-run values only).

## Steps to Reproduce
Cause 1:
1. PutRule (State=ENABLED) with EventPattern {"source":["<src>"],"detail-type":["CloudFront Distribution State Change"],"detail":{"state":["Deployed"]}}.
2. CreateQueue; SetQueueAttributes with a policy allowing Principal {"Service":"events.amazonaws.com"} Action sqs:SendMessage on the queue ARN, Condition ArnEquals aws:SourceArn = the rule ARN. PutTargets that queue ARN on the rule.
3. PutEvents with two entries on the default bus, one with detail.state "InProgress" and one with detail.state "Deployed" (each carrying a distinct marker in the detail).
4. ReceiveMessage from the queue: the "Deployed" entry's envelope never arrives (the emulator stays silent until the 60 s check cap), and the "InProgress" entry's absence therefore proves nothing.

Cause 2:
1. CreateRole trusting states.amazonaws.com; CreateStateMachine (STANDARD) with {"StartAt":"Echo","States":{"Echo":{"Type":"Pass","End":true}}} using it.
2. CreateRole trusting ONLY lambda.amazonaws.com and PutRolePolicy allowing states:StartExecution on that state machine ARN.
3. PutRule on detail.eventName=["CreateInvalidation"]; PutTargets with Id "sfn-target", Arn = the state machine ARN, RoleArn = the lambda-trusting role.
4. PutEvents a matching event carrying a marker in its detail; ListExecutions/DescribeExecution — no execution must exist (correct).
5. CreateRole trusting events.amazonaws.com with the same states:StartExecution policy; PutTargets the SAME target Id with that RoleArn; PutEvents a fresh matching event. Expected: an execution whose input contains the event (detail.marker) appears and reaches SUCCEEDED. Observed: no execution ever appears, and the check is killed at the 60 s cap.

Or replay the two check ids in trace_ids.
