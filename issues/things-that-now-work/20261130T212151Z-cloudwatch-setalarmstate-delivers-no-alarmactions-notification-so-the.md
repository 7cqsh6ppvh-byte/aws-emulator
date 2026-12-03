Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudwatch.alarm-actions-disabled-suppresses-state-triggered-action
Issue-Shape-Id: com.amazonaws.cloudwatch#GraniteServiceVersion20100801
Issue-Key: cloudwatch.alarm-actions-disabled-suppresses-state-triggered-action|_receive#27|Timeout|resp = sqs.receive_message(QueueUrl=queue_url, MaxNumberOfMessages=10, WaitTimeSeconds=2)
Issue-Commit: bf730ecfbaed185d61babc8ef8ce1a14da01528f

# cloudwatch: SetAlarmState delivers no AlarmActions notification, so the ActionsEnabled suppression check never gets past its positive control and times out

> _Note: this issue was identified against the code base at commit `bf730ecfbaed185d61babc8ef8ce1a14da01528f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
SetAlarmState

## Description
One net-new cause (Cause 1 of 1). Failing check: cloudwatch.alarm-actions-disabled-suppresses-state-triggered-action.

This is a net-new failure: the suite marks it neither ALREADY FILED nor OWNED, so no filed issue carries its replay key. Two open issues describe neighbouring symptoms but do not cover this check: 20261024T030130Z-cloudwatch-rds-cloudwatch-metric-alarms-never-evaluate-or-fire-their.md (alarms never *evaluate* from published datapoints, hence fire nothing) and 20261126T150900Z-cloudwatch-sns-the-cfn-deployed-alarm-sns-sqs.md (the same no-delivery symptom reached through a CloudFormation-deployed alarm). The cause reported here is the directly-driven path: a hand-created PutMetricAlarm alarm whose state is forced with SetAlarmState, with no evaluation and no CloudFormation involved, plus the ActionsEnabled gate that is supposed to modulate it.

Cause 1 of 1 — a state transition forced by SetAlarmState invokes no configured AlarmAction, so neither delivery nor its suppression by DisableAlarmActions can be observed.

AWS: Smithy: operation SetAlarmState (input AlarmName required @length 1-255, StateValue required enum, StateReason required @length 0-1023, StateReasonData @length 0-4000; errors InvalidFormatFault / InvalidFormat 400, ResourceNotFound 404). Its modelled documentation states the contract exactly: "Temporarily sets the state of an alarm for testing purposes. When the updated state differs from the previous value, the action configured for the appropriate state is invoked. For example, if your alarm is configured to send an Amazon SNS message when an alarm is triggered, temporarily changing the alarm state to ALARM sends an SNS message." So for a metric alarm created with AlarmActions=[<topic ARN>] and ActionsEnabled defaulting to true, a SetAlarmState call that moves the alarm from OK to ALARM must publish one notification to that SNS topic, whose Message is the alarm JSON document carrying AlarmName (the alarm named in the request), NewStateValue=ALARM and NewStateReason (the StateReason from the request). Smithy: DisableAlarmActions / EnableAlarmActions (input AlarmNames required, list @length 0-100, no modelled errors) flip that alarm's ActionsEnabled to false/true, and while it is false AWS performs the transition but invokes no action; DescribeAlarms must report ActionsEnabled accordingly.

Emulator: the check never reaches a verdict. Its first step is a positive control — create topic + queue + SQS policy allowing sns.amazonaws.com, subscribe the queue, PutMetricAlarm with AlarmActions=[topic], then SetAlarmState(StateValue=ALARM) and poll the queue for the notification — and it is still polling when the harness kills the check: "Error: Check timed out after 60.0s". No notification is observed on the subscribed queue for the forced OK->ALARM transition. Hypothesis (neither the model nor the recording states where the chain breaks): the emulator treats SetAlarmState as a pure state write and never invokes the alarm's AlarmActions, so nothing is ever published to SNS and the poll can only end in the harness deadline. Because the positive control never completes, the two behaviours the check exists to pin — that the transition is withheld while ActionsEnabled is false after DisableAlarmActions, and that the first notification after EnableAlarmActions is the restored one (NewStateReason equal to the StateReason of the re-enabled transition) — are not exercised at all, and the ActionsEnabled suppression path is entirely unverified.

Why: a client gets wrong everything that depends on an alarm actually notifying. SetAlarmState is the documented way to test alarm wiring, so a user validating an alarm -> SNS -> SQS/Lambda/Auto Scaling path sees a successful SetAlarmState and then silence, and cannot distinguish a broken subscription or topic policy from an emulator that never notifies. Worse, the suppression semantics are indistinguishable from the broken ones: with no delivery in either state, DisableAlarmActions appears to "work" and EnableAlarmActions appears to do nothing, so runbooks, maintenance-window tooling and tests that assert "no page while actions are disabled, page again once re-enabled" pass vacuously here and fail against AWS. Any test built on the documented SetAlarmState-invokes-the-action contract hangs until its own timeout rather than failing fast.

Fix: the SetAlarmState handler and the alarm state-transition path it shares with alarm evaluation — on a state change it must consult the alarm's ActionsEnabled flag and, when true, invoke the actions configured for the new state (AlarmActions / OKActions / InsufficientDataActions), publishing the alarm notification document to each SNS target; the ActionsEnabled flag written by the DisableAlarmActions/EnableAlarmActions handlers must be the gate that path reads, and the alarm's state record must keep it so DescribeAlarms reports it.

Traces: cloudwatch.alarm-actions-disabled-suppresses-state-triggered-action (mismatch, "Check timed out after 60.0s").

## Evidence
Failing check: cloudwatch.alarm-actions-disabled-suppresses-state-triggered-action — verdict [mismatch], detail "Error: Check timed out after 60.0s".

Expected (AWS, per the SetAlarmState modelled documentation): after PutMetricAlarm(AlarmName=<name>, Namespace=<ns>, MetricName=Errors, Statistic=Average, Period=60, EvaluationPeriods=1, Threshold=1.0, ComparisonOperator=GreaterThanThreshold, AlarmActions=[<topic ARN>], TreatMissingData=missing) and SetAlarmState(AlarmName=<name>, StateValue=ALARM, StateReason=<reason>), exactly one SNS notification arrives on the queue subscribed to that topic; its Message JSON has AlarmName=<the alarm named in the request>, NewStateValue=ALARM and NewStateReason=<the StateReason from the request>. Then: DisableAlarmActions([<name>]) -> DescribeAlarms reports ActionsEnabled=false, and a fresh OK->ALARM SetAlarmState delivers nothing (queue stays empty and ApproximateNumberOfMessages stays 0) for the whole absence window; EnableAlarmActions([<name>]) -> ActionsEnabled=true, and the next OK->ALARM transition delivers exactly one notification whose NewStateReason is that transition's StateReason.

Actual (emulator): the positive control never completes. No message is ever received on the subscribed queue for the forced OK->ALARM transition, so the check is still polling when the harness deadline fires and it is killed at 60s. The suppressed and restored phases are never reached, so DisableAlarmActions/EnableAlarmActions suppression is unobservable.

Note on per-run values: the alarm name, namespace, topic ARN, queue URL/ARN and the StateReason strings are generated per run and are not part of the requirement — the requirement is that a differing-state SetAlarmState publishes one notification naming the alarm from the request with NewStateValue/NewStateReason taken from that request, gated on ActionsEnabled.

## Resolution

* Cause 1 of 1 — "a state transition forced by SetAlarmState invokes no configured AlarmAction" — is
  DECLINED: the transition does invoke it, and this report's reading of WHERE the check stopped is
  what does not hold. A forced transition's publish is made INSIDE the forcing call
  (`src/ops/set_alarm_state.rs` forces the state under the store's lock and then settles the alarms
  it moved with the lock released, before it answers), so the notification is on the subscribed
  queue by the time `SetAlarmState` replies. The switch is written for every kind of alarm by the
  one writer both `DisableAlarmActions` and `EnableAlarmActions` share
  (`src/state/alarm_action_switch.rs::set_actions_enabled`) and read ONCE, at the transition, where
  the record of what that transition owes is built (`src/state/alarm_actions.rs`), so a withheld
  action is never queued and cannot be delivered late.
  `core/router/tests/all/cloudwatch_client_forced_alarm_action_on_a_started_emulator.rs` already
  drives this report's whole sequence against the BUILT BINARY with request authentication on and
  passes in ~9 s including starting the process. The replay key's line sits in `_receive`, the
  helper EVERY poll of the check goes through — the baseline poll, the absence hold and the
  restored poll alike — so the trace does not say which poll was cut, and the check's own mandatory
  waits (a baseline poll window and an absence window held for a wall-clock span) are what the
  60 s per-check cap is spent on. The same reason is recorded for this trace id in
  `issues/things-that-now-work/20261125T151059Z-cloudwatch-the-disablealarmactions-suppression-scenario-reaches-no-verdict.md`
  and `issues/things-that-now-work/20261116T220552Z-cloudwatch-a-metric-alarm-forced-into-alarm-by.md`.
* No handler changed, because each already implements the rule.
* What this change adds is the one axis of that rule no suite reached: the LATE half of the
  suppression contrast. Every sibling suite turns the switch off, reads the queue once, turns it
  back on and forces the next transition immediately, so a notification the emulator remembered and
  handed over a moment later — or one the alarm clock delivered on a re-evaluation after the switch
  came back — is a failure none of them can see.
  `core/router/tests/all/cloudwatch_suppressed_transition_is_never_delivered_late.rs` WATCHES the
  subscribed queue across both: the suppressed state is held while the alarm's own evaluation falls
  due over it again and again, and the restored switch is then left standing with nothing forced,
  before the next transition is made at all. Its rows span which action list the firing transition
  executes (`AlarmActions` on a move into `ALARM`, `OKActions` on a move into `OK`), the Region the
  wiring lives in and how the subscribed queue's policy scopes its grant to SNS.

## Steps to Reproduce
1. Create an SNS topic and an SQS queue; set a queue policy allowing Principal Service sns.amazonaws.com to sqs:SendMessage on the queue ARN with Condition ArnEquals aws:SourceArn = the topic ARN; subscribe the queue to the topic (Protocol=sqs, Endpoint=<queue ARN>).
2. cloudwatch PutMetricAlarm: AlarmName=<name>, Namespace=<ns>, MetricName=Errors, Statistic=Average, Period=60, EvaluationPeriods=1, Threshold=1.0, ComparisonOperator=GreaterThanThreshold, AlarmActions=[<topic ARN>], TreatMissingData=missing.
3. cloudwatch SetAlarmState: AlarmName=<name>, StateValue=ALARM, StateReason=baseline. Poll ReceiveMessage on the queue.
   Expected: one notification whose Message JSON has AlarmName=<name>, NewStateValue=ALARM, NewStateReason=baseline.
   Observed: no message arrives; the poll runs until the check's 60s deadline and the check is killed.
4. (Blocked by step 3, and the behaviour the check exists to pin) SetAlarmState StateValue=OK; DisableAlarmActions(AlarmNames=[<name>]) and confirm DescribeAlarms reports ActionsEnabled=false; SetAlarmState StateValue=ALARM again and confirm nothing is delivered and ApproximateNumberOfMessages is 0; then EnableAlarmActions(AlarmNames=[<name>]), confirm ActionsEnabled=true, drive OK then ALARM, and confirm exactly one notification arrives whose NewStateReason is that last transition's StateReason.
5. Re-replay check cloudwatch.alarm-actions-disabled-suppresses-state-triggered-action to confirm the fix.
