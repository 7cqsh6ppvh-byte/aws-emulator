Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudfront__events.cloudfront-distribution-inprogress-event-filtered-by-pattern cloudfront__events.eventbridge-rule-role-arn-wrong-trust-execution-not-started
Issue-Key: cloudfront__events.cloudfront-distribution-inprogress-event-filtered-by-pattern|_drain_queue#9|Timeout|resp = sqs.receive_message(
Issue-Key: cloudfront__events.eventbridge-rule-role-arn-wrong-trust-execution-not-started|_wait_for_execution_with_marker#29|Timeout|time.sleep(3)
Issue-Commit: b62be638b4c53dfa96eb24ee2bd0bc15fb9ea30f

# cloudfront__events: 2 causes — the CloudFront-sourced negative-delivery checks (pattern-filtered state change, wrong-trust target RoleArn) both reach no verdict and are killed at the suite's 60 s cap

> _Note: this issue was identified against the code base at commit `b62be638b4c53dfa96eb24ee2bd0bc15fb9ea30f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutEvents

## Description
TWO net-new root causes in this service's EventBridge delivery/observation path. Both surviving failures of cloudfront__events are negative-delivery checks that never reach a verdict: the suite kills each one at its 60 s cap with the verbatim tail `Error: Check timed out after 60.0s`. 62 of this service's 64 checks now pass, so plain matched delivery works; what is unreachable is the pair of checks that must observe a *differential* (one matched event delivered, one unmatched event not delivered) and the pair's observation phases are exactly where the budget is consumed. The open issue 20261024T182555Z-cloudfront-events-a-matched-eventbridge-rule-never-produces.md describes the same component but carries three different, now-passing check ids and none of the two replay keys below, so it does not cover these; 20261129T231503Z-autoscaling-ec2-events-sqs-the-autoscalinggroupname-filtered-launch.md, 20261128T230008Z-ec2-events-sqs-the-ebs-volume-notification-attach.md and 20261130T211353Z-events-sqs-the-empty-string-prefix-suffix-wildcard.md are the same SHAPE of finding in other services, not this one.

Cause 1 of 2: a detail-filtered CloudFront state-change differential reaches no verdict — the matched/unmatched pair is never observable inside the budget.
AWS: recorded behavior only (EventBridge's Smithy model describes the API, not matching or delivery). A rule whose EventPattern is {"source":["sim2real.cloudfront"],"detail-type":["CloudFront Distribution State Change"],"detail":{"state":["Deployed"]}} matches ONLY the entry whose detail.state equals "Deployed"; a single PutEvents carrying one InProgress entry and one Deployed entry answers FailedEntryCount 0, and the SQS target receives exactly one message — the Deployed one — within a few seconds, so the first ReceiveMessage (WaitTimeSeconds=5, MaxNumberOfMessages=10) of the drain returns it and no later poll ever yields the InProgress marker.
Emulator: the check never gets to either assertion. It is killed at 60.0 s while in its drain phase, so neither the positive control ("the Deployed event was never delivered") nor the negative assertion ("InProgress event was delivered despite the detail.state=Deployed pattern filter") is ever evaluated; the run produces silence, which is indistinguishable from a correct single delivery.
Why: a client cannot establish that detail-level pattern filtering discriminates at all. The two outcomes a filter exists to separate — matched event delivered, unmatched event suppressed — are both reported as the same non-answer, so a rule that over-delivers (every state reaching the queue) and a rule that under-delivers (nothing reaching the queue) look identical to anyone depending on the filter.
Hypothesis: the cost is wall-clock in the drain, not a wrong body — the drain exits early only on 10 collected messages, so the per-poll latency of SQS ReceiveMessage against this emulator (honoring WaitTimeSeconds as a long poll that returns as soon as a message is visible, and returning promptly when the queue is empty) and the PutEvents→target dispatch latency are what must fit the budget. A fixer should time put_events→first visible message and one empty ReceiveMessage before changing matcher logic.
Fix: the EventBridge PutEvents dispatch path and its SQS target invoker (the matched-event delivery component), plus SQS ReceiveMessage long-poll latency in the same run; no serializer or validation change is implied.
Traces: cloudfront__events.cloudfront-distribution-inprogress-event-filtered-by-pattern.

Cause 2 of 2: the target-RoleArn trust boundary for a Step Functions target reaches no verdict — the bounded-absence phase outlives the budget.
AWS: Smithy: Target.RoleArn — "The Amazon Resource Name (ARN) of the IAM role to be used for this target when the rule is triggered." EventBridge assumes that role to invoke the target, so a RoleArn whose AssumeRolePolicyDocument trusts only lambda.amazonaws.com cannot be assumed by events.amazonaws.com: the matching event starts NO Step Functions execution (ListExecutions stays empty of that marker, and AWS does not retry the AssumeRole failure), while the same rule re-pointed at a role trusting events.amazonaws.com starts an execution whose input carries detail.marker and which reaches status SUCCEEDED. Recorded behavior only for the delivery timing itself.
Emulator: the check is killed at 60.0 s. It never reaches the absence assertion ("execution must not start when the target RoleArn's trust policy omits events.amazonaws.com"), never installs the correctly-trusted role, and never reaches the positive control ("positive control with a correctly-trusted role must start an execution") or the SUCCEEDED status assertion. Because it died in the first phase, the run cannot say whether the emulator honors the trust boundary or ignores RoleArn entirely and starts the execution anyway.
Why: a client gets no signal that an EventBridge target's RoleArn is authorization-bearing. If RoleArn is ignored, every rule target silently runs with more privilege than its role grants — the exact boundary this check exists to prove — and the failure is reported as a timeout rather than as the privilege escalation it would be.
Hypothesis: the budget is consumed before the absence window closes; the setup it must clear first (iam:CreateRole, a retried sfn:CreateStateMachine, PutRule, PutTargets) and the repeated sfn:ListExecutions/DescribeExecution polling are the candidate consumers. A fixer should time the setup calls and the list/describe poll loop against this emulator.
Fix: EventBridge's target-invocation path where Target.RoleArn is assumed (the authorization step of the Step Functions target invoker), and the latency of the Step Functions ListExecutions/DescribeExecution observation path it is graded through.
Traces: cloudfront__events.eventbridge-rule-role-arn-wrong-trust-execution-not-started.

## Evidence
Replay output, verbatim tails (both under the suite heading `### cloudfront__events`; neither is marked ALREADY FILED nor OWNED):

- [mismatch] cloudfront__events.cloudfront-distribution-inprogress-event-filtered-by-pattern
  Error: Check timed out after 60.0s
  Check doc: "A rule pattern filtering on detail.state=Deployed does not match an InProgress state event, so no message is delivered to the target queue, while a sibling Deployed event from the same put_events call IS delivered (positive control)."
  Expected: put_events answers FailedEntryCount 0; the drained target queue contains a body carrying the Deployed marker and no body carrying the InProgress marker; the check completes and reports pass/fail.
  Actual: no verdict — the process is killed at the 60 s cap inside `_drain_queue(ctx, queue['url'], timeout_s=90.0)`, which calls sqs.receive_message(QueueUrl=..., MaxNumberOfMessages=10, WaitTimeSeconds=5). Neither `assert any(deployed_marker in b ...)` nor `assert not any(inprogress_marker in b ...)` is ever evaluated.

- [mismatch] cloudfront__events.eventbridge-rule-role-arn-wrong-trust-execution-not-started
  Error: Check timed out after 60.0s
  Check doc: "A matching event starts no Step Functions execution while the target RoleArn trusts only lambda.amazonaws.com; re-pointed at a role trusting events.amazonaws.com, the same rule starts an execution that reaches SUCCEEDED."
  Expected: `_wait_for_execution_with_marker(sfn, sm_arn, marker_bad, timeout_s=75)` returns None (no execution for the untrusted role), then the re-pointed target starts an execution whose input carries detail.marker and whose status becomes SUCCEEDED.
  Actual: no verdict — the process is killed at the 60 s cap during the first phase, before `assert found is None`. The positive control and the `expected execution ... to reach SUCCEEDED` assertion are never reached.

Note on both: the fixed text of this finding is the non-answer (`Check timed out after 60.0s`) and the two assertion messages quoted above as the checks word them; the markers (`dist-deployed-*`, `dist-inprogress-*`, `marker-bad-*`, `marker-good-*`), queue URLs, rule/role/state-machine names and execution ARNs are per-run values generated by ctx.unique_name and are not part of the requirement. No HTTP status or error code diverged, because no response was ever graded.

## Steps to Reproduce
Cause 1:
1. events:PutRule with EventPattern {"source":["sim2real.cloudfront"],"detail-type":["CloudFront Distribution State Change"],"detail":{"state":["Deployed"]}}, State=ENABLED.
2. sqs:CreateQueue, read its QueueArn, and set a queue Policy allowing sqs:SendMessage to Principal Service events.amazonaws.com with Condition ArnEquals aws:SourceArn = the rule ARN; events:PutTargets that queue as the rule's only target.
3. One events:PutEvents with two entries of that source/detail-type: the first Detail with state "InProgress", the second with state "Deployed", each carrying a distinct marker in the detail.
4. Drain the queue with sqs:ReceiveMessage(MaxNumberOfMessages=10, WaitTimeSeconds=5), deleting each message, and time it: the Deployed marker must be visible on the first poll after dispatch and the InProgress marker must never appear. Observe the check reach no verdict and be killed at the 60 s cap.

Cause 2:
1. iam:CreateRole a role trusting states.amazonaws.com; sfn:CreateStateMachine a STANDARD machine with a single Pass state using it.
2. iam:CreateRole a second role whose trust policy names ONLY lambda.amazonaws.com, and iam:PutRolePolicy it with states:StartExecution on that state-machine ARN.
3. events:PutRule on detail.eventName = ["CreateInvalidation"] for detail-type "CloudFront Distribution Event (Simulated)"; events:PutTargets the state machine with RoleArn = the lambda-trusting role.
4. events:PutEvents a matching event carrying a marker in its detail, then poll sfn:ListExecutions/DescribeExecution for an execution whose input detail.marker equals it: none must ever appear.
5. Re-point the same target at a role trusting events.amazonaws.com with the same StartExecution policy, resend, and confirm an execution starts and reaches SUCCEEDED. Observe the check never reach step 4's assertion — it is killed at the 60 s cap.

Or replay the two check ids in trace_ids.
