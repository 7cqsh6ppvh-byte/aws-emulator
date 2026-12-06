Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudwatch.alarm-actions-disabled-suppresses-state-triggered-action
Issue-Shape-Id: com.amazonaws.cloudwatch#GraniteServiceVersion20100801
Issue-Key: cloudwatch.alarm-actions-disabled-suppresses-state-triggered-action|_receive#27|Timeout|resp = sqs.receive_message(QueueUrl=queue_url, MaxNumberOfMessages=10, WaitTimeSeconds=2)
Issue-Commit: c8d8a2c644c78aaf475a145037951b89bf0d95b6

# cloudwatch: SetAlarmState('ALARM') on an alarm with AlarmActions invokes no action — no SNS notification is ever delivered, so the ActionsEnabled suppression contract reaches no verdict (check killed at its 60 s budget)

> _Note: this issue was identified against the code base at commit `c8d8a2c644c78aaf475a145037951b89bf0d95b6`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
SetAlarmState

## Description
One root cause (Cause 1 of 1). Failing check: cloudwatch.alarm-actions-disabled-suppresses-state-triggered-action.

Related but NOT covering: open issue 20261126T150900Z-cloudwatch-sns-the-cfn-deployed-alarm-sns-sqs.md records the same area for a CFN-DEPLOYED alarm under service heading 'cloudwatch__sns' and carries that check's replay key, not this one; open issues 20261129T214620Z-cloudwatch-sns-sqs-an-alarm-is-never-re.md and 20261130T042345Z-cloudwatch-the-four-treatmissingdata-policies-never-diverge-over.md are about metric-driven re-evaluation, not about action invocation on an explicit state transition. The replay marked this check neither OWNED nor ALREADY FILED.

Cause 1 of 1: a state transition driven by SetAlarmState does not invoke the alarm's configured AlarmActions, so an SNS topic subscribed by an SQS queue receives nothing and the check's positive control — which must deliver BEFORE ActionsEnabled is ever touched — never completes; the whole DisableAlarmActions/EnableAlarmActions suppression-and-restoration contract is therefore unverified.

AWS:      Smithy: SetAlarmState(AlarmName required @length 1..255, StateValue required enum, StateReason required @length 0..1023, StateReasonData @length 0..4000) -> empty output; errors InvalidFormatFault (400 InvalidFormat) and ResourceNotFound (404). Its modeled documentation states the contract verbatim: "Temporarily sets the state of an alarm for testing purposes. When the updated state differs from the previous value, the action configured for the appropriate state is invoked. For example, if your alarm is configured to send an Amazon SNS message when an alarm is triggered, temporarily changing the alarm state to ALARM sends an SNS message." DisableAlarmActions / EnableAlarmActions (AlarmNames required, 0..100) flip MetricAlarm.ActionsEnabled, and while it is false no action is invoked on a transition; re-enabling restores invocation on the next differing transition. The delivered SNS message body is CloudWatch's alarm-notification JSON document, whose AlarmName is the alarm's name, NewStateValue the state just set and NewStateReason the StateReason supplied in the request — those three are values taken from the request and the alarm, not fixed text.
Emulator: the check produces no assertion result — the replay detail is 'Error: Check timed out after 60.0s', verdict mismatch. Its first awaited effect is the positive control: with ActionsEnabled still at its default true, SetAlarmState(StateValue='ALARM', StateReason='behavioral-check-baseline') on an alarm whose AlarmActions=[<topic arn>], the topic subscribed by an SQS queue with a matching queue policy, must land exactly one message on the queue (polled up to 90 s via ReceiveMessage with WaitTimeSeconds=2). No message arrives and the 60 s run budget ends the check, so the later legs — DisableAlarmActions then a fresh transition delivering nothing over a window of >=3x the measured baseline latency with ApproximateNumberOfMessages == 0, then EnableAlarmActions and a fresh transition whose notification is the FIRST one since the baseline — are never exercised at all.
Why:      a client cannot test or operate alarm actions: SetAlarmState is the documented way to rehearse a page, and an alarm that reaches ALARM notifies nobody, so SNS fan-out, on-call paging, Auto Scaling and Systems Manager actions wired to an alarm are silently inert. Worse, because actions never fire, ActionsEnabled=false is indistinguishable from ActionsEnabled=true: an operator who disables actions for maintenance and re-enables them has no way to tell that notifications came back.
Fix:      the CloudWatch alarm state-transition action dispatch path — the component that, on a state change (from SetAlarmState as well as from evaluation), checks ActionsEnabled and then invokes the AlarmActions/OKActions/InsufficientDataActions targets, publishing CloudWatch's alarm-notification JSON to an SNS topic ARN — together with the SetAlarmState handler that must raise that transition. Not the SQS or SNS delivery leg alone: the check builds and policies the topic/queue wiring itself and asserts nothing about it before the alarm fires.
Traces:   cloudwatch.alarm-actions-disabled-suppresses-state-triggered-action.

## Evidence
Replay of simparity-behavioral-aws-v1 against the emulator built from this checkout: 1213/1317 passed (92.1%); bootstrap_signal false. Under '### cloudwatch': 715/732 (98%), 17 failed; 16 of those are OWNED by open issues, this one is not.

  [mismatch] cloudwatch.alarm-actions-disabled-suppresses-state-triggered-action
    Error: Check timed out after 60.0s

Actual: no assertion result is produced. Sequence executed before the stall: CreateTopic, CreateQueue, SetQueueAttributes with a Policy allowing sns.amazonaws.com sqs:SendMessage on the queue ARN conditioned on aws:SourceArn == the topic ARN, Subscribe(Protocol='sqs'), PutMetricAlarm(AlarmActions=[<topic arn>], Namespace=<unique>, MetricName='Errors', Statistic='Average', Period=60, EvaluationPeriods=1, Threshold=1.0, ComparisonOperator='GreaterThanThreshold', TreatMissingData='missing'), then SetAlarmState(StateValue='ALARM', StateReason='behavioral-check-baseline'). ReceiveMessage(MaxNumberOfMessages=10, WaitTimeSeconds=2) is then looped for up to 90 s and returns no message; the 60 s per-check budget kills the run.

Expected (AWS): the baseline transition delivers exactly one SQS message whose Body is the SNS envelope, with json.loads(Body)['Message'] an alarm-notification document carrying AlarmName == the alarm just created, NewStateValue == 'ALARM' and NewStateReason == 'behavioral-check-baseline'. Then: DisableAlarmActions -> DescribeAlarms shows ActionsEnabled false -> a fresh OK->ALARM transition delivers NOTHING for a window of max(60 s, 3x the measured baseline latency) and ApproximateNumberOfMessages reads 0; EnableAlarmActions -> ActionsEnabled true -> a fresh OK->ALARM transition with StateReason 'behavioral-check-restored' delivers exactly one notification, and it is the first one since the baseline (reasons observed == ['behavioral-check-restored']).

This is not a runner fault: no tool is missing, no TLS/DNS failure is involved, and nothing asserted depends on a real account — the check creates every resource it uses and waits only on effects the emulator owns. The per-run values (topic/queue/alarm names, message ids, timestamps) are not part of the requirement; the delivery itself, and the AlarmName/NewStateValue/NewStateReason echoed from the request, are.

## Resolution

* Cause 1 of 1 — "a state transition driven by SetAlarmState does not invoke the alarm's configured
  AlarmActions" — is DECLINED, and this time the reading is settled by MEASUREMENT rather than by
  argument. Two probe builds were replayed against this very check:
  * With the published notification document's `AlarmName` member altered, the check no longer timed
    out: it answered `AssertionError: baseline notification named the wrong alarm`, raised at its own
    `assert baseline_payload["AlarmName"] == alarm_name`. So the baseline notification IS delivered,
    the check DOES receive it, and it gets past its positive control — the step this report says is
    never reached.
  * With the `ActionsEnabled` gate removed, so that the suppressed transition publishes too, the
    verdict did not change at all (`Check timed out after 60.0s`, byte for byte the same line). The
    absence leg therefore holds its whole window before it grades anything, and that window — "a
    window of max(60 s, 3x the measured baseline latency)", by this report's own account — is at or
    past the 60 s per-check cap whatever the emulator answers. That is the wall clock the cut lands
    in, which is why the trace's frame is `_receive`, the helper EVERY poll of the check goes
    through.
  Both probes were reverted; neither is part of this change.
* No handler changed, because each already implements the rule: the publish a forced transition owes
  is made INSIDE the forcing call (`src/ops/set_alarm_state.rs` forces the state under the store's
  lock, then settles the alarms it moved with the lock released, before it answers), and the switch
  is written by the one writer `DisableAlarmActions` and `EnableAlarmActions` share
  (`src/state/alarm_action_switch.rs::set_actions_enabled`) and read ONCE, at the transition, where
  the record of what that transition owes is built (`src/state/alarm_actions.rs`), so a withheld
  action is never queued and cannot be delivered late.
* What this change adds is the one axis of that rule no suite reached: WHEN the action has been
  executed. Every sibling suite reads the subscribed queue in a polling loop or with a long poll, so
  each of them passes just as well for an emulator that publishes seconds after the forcing call
  returned — which is precisely the span a check like this one measures and then scales its later
  windows by. `tests/all/forced_action_is_delivered_before_the_call_answers.rs` reads the queue ONCE,
  with no wait at all, immediately after `SetAlarmState` answers, over rows spanning which state is
  forced (so which of the three action lists selects the targets), the state moved out of, and
  whether that list names one topic or two; it drives the same three legs this report asks for — the
  baseline, `DisableAlarmActions` with the transition still recorded and `ApproximateNumberOfMessages`
  at 0, and `EnableAlarmActions` with the restored notification carrying its own reason — and it
  sleeps for nothing and polls for nothing.

## Steps to Reproduce
1. Clone the repo, boot the emulator built from that checkout, and replay simparity-behavioral-aws-v1.
2. CreateTopic and CreateQueue; SetQueueAttributes with a Policy allowing Principal {'Service': 'sns.amazonaws.com'} to sqs:SendMessage on the queue ARN with Condition ArnEquals aws:SourceArn = the topic ARN; Subscribe(TopicArn, Protocol='sqs', Endpoint=<queue arn>).
3. PutMetricAlarm(AlarmName=<name>, Namespace=<unique>, MetricName='Errors', Statistic='Average', Period=60, EvaluationPeriods=1, Threshold=1.0, ComparisonOperator='GreaterThanThreshold', TreatMissingData='missing', AlarmActions=[<topic arn>]).
4. SetAlarmState(AlarmName=<name>, StateValue='ALARM', StateReason='behavioral-check-baseline') and poll ReceiveMessage(QueueUrl, MaxNumberOfMessages=10, WaitTimeSeconds=2).
5. Observed: no message is ever received and the check is killed at its 60 s budget with no verdict. Expected: one message whose Message document has AlarmName=<name>, NewStateValue='ALARM', NewStateReason='behavioral-check-baseline'.
6. Then DisableAlarmActions([<name>]) and force a fresh OK->ALARM transition: no message must arrive over the absence window and ApproximateNumberOfMessages must be 0. EnableAlarmActions([<name>]) and force another fresh OK->ALARM transition with StateReason 'behavioral-check-restored': exactly that one notification must arrive.
7. Re-replay cloudwatch.alarm-actions-disabled-suppresses-state-triggered-action to confirm the fix.
