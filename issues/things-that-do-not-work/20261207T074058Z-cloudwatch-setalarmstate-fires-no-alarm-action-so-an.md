Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudwatch.alarm-actions-disabled-suppresses-state-triggered-action
Issue-Shape-Id: com.amazonaws.cloudwatch#GraniteServiceVersion20100801
Issue-Key: cloudwatch.alarm-actions-disabled-suppresses-state-triggered-action|_receive#27|Timeout|resp = sqs.receive_message(QueueUrl=queue_url, MaxNumberOfMessages=10, WaitTimeSeconds=2)
Issue-Commit: 639f8938de2302abaa854b58ad6f9b5b6761eafe

# cloudwatch: SetAlarmState fires no alarm action, so an ActionsEnabled=false suppression check never gets past its positive control

> _Note: this issue was identified against the code base at commit `639f8938de2302abaa854b58ad6f9b5b6761eafe`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
SetAlarmState

## Description
One cause (Cause 1 of 1). Related but NOT covering: open issue 20261024T030130Z-cloudwatch-rds-cloudwatch-metric-alarms-never-evaluate-or-fire-their.md covers alarms never transitioning on CloudWatch's OWN evaluation clock; open issues 20261126T150900Z-cloudwatch-sns-the-cfn-deployed-alarm-sns-sqs.md and 20261206T224702Z-cloudwatch-sns-the-cfn-deployed-alarm-sns-sqs-6c5939.md cover the CFN-deployed alarm estate under service cloudwatch__sns. This cause is the plain CloudWatch data-plane path: PutMetricAlarm + SetAlarmState on an alarm created directly through the CloudWatch API, with no CloudFormation and no metric-driven evaluation involved, and the ActionsEnabled gate on top of it.

Cause 1 of 1: a SetAlarmState-forced state transition executes none of the alarm's AlarmActions, so neither the delivery nor its suppression by DisableAlarmActions can be observed.
Failing check ids: cloudwatch.alarm-actions-disabled-suppresses-state-triggered-action

AWS: Smithy SetAlarmState documentation — "Temporarily sets the state of an alarm for testing purposes. When the updated state differs from the previous value, the action configured for the appropriate state is invoked. For example, if your alarm is configured to send an Amazon SNS message when an alarm is triggered, temporarily changing the alarm state to ALARM sends an SNS message." So for a metric alarm created with AlarmActions=[<sns topic arn>] and ActionsEnabled defaulting to true, SetAlarmState(AlarmName=<name>, StateValue='ALARM', StateReason=<reason>) must publish one notification to each configured action target; the published message is the standard CloudWatch alarm notification document whose AlarmName is the alarm's name, NewStateValue the state just set, and NewStateReason the StateReason from the request (all three are values taken from the request/state, not fixed text). SetAlarmState itself returns 200 with an empty body (output_shape Unit) and models only InvalidFormatFault (400) and ResourceNotFound (404). DisableAlarmActions/EnableAlarmActions (no modeled errors, 200 empty body) flip MetricAlarm.ActionsEnabled, and while it is false a transition must invoke no action at all — the notification is dropped, not queued, so re-enabling actions must not flush a withheld notification.

Emulator: no notification is ever delivered. The check's step 0 positive control — actions still enabled by default, SetAlarmState('ALARM') on an alarm whose single AlarmAction is an SNS topic with an SQS queue subscribed and a queue policy allowing sns.amazonaws.com sqs:SendMessage — polls the subscribed queue with ReceiveMessage and never receives the alarm notification, so the check never reaches its ActionsEnabled assertions and is killed by the harness: verdict 'mismatch', 'Check timed out after 60.0s'. Because no action fires at all, the suppression the check exists to verify (nothing delivered while ActionsEnabled is false, exactly one notification once it is true again) is never actually exercised: the emulator's correct-looking absence during the disabled window is produced by actions never firing, not by the ActionsEnabled gate.

Why: a client that uses SetAlarmState to test its alarm wiring — the documented way to verify an alarm -> SNS -> SQS/Lambda/email path without waiting for real metric data — waits forever for a notification that AWS sends within seconds, and every runbook, integration test and CI gate built on that pattern hangs or reports a false negative. Symmetrically, nothing in the emulator distinguishes ActionsEnabled=true from ActionsEnabled=false, so a client cannot detect that it left alarm actions disabled: the emulator is silent in both cases, where AWS is silent only in one.

Fix: the CloudWatch alarm action-execution path invoked from the SetAlarmState handler — on a state value that differs from the alarm's current state, the handler must record the transition and then dispatch each entry of AlarmActions/OKActions/InsufficientDataActions for the new state through the target service (SNS Publish for a topic ARN), gated on the alarm's ActionsEnabled flag that DisableAlarmActions/EnableAlarmActions set, with no replay of actions withheld while the flag was false.

Traces: cloudwatch.alarm-actions-disabled-suppresses-state-triggered-action (the suite's only non-owned cloudwatch failure in this sweep).

## Evidence
Failing check cloudwatch.alarm-actions-disabled-suppresses-state-triggered-action — verdict 'mismatch', detail 'Check timed out after 60.0s'.

Expected (AWS, per the SetAlarmState documentation quoted above): after PutMetricAlarm(AlarmName=<generated>, Namespace=<generated>, MetricName='Errors', Statistic='Average', Period=60, EvaluationPeriods=1, Threshold=1.0, ComparisonOperator='GreaterThanThreshold', AlarmActions=[<topic arn>], TreatMissingData='missing'), a SetAlarmState(StateValue='ALARM', StateReason='behavioral-check-baseline') publishes one notification to the topic, which the subscribed queue receives; its Message body parses to a JSON document with AlarmName == the alarm's name and NewStateValue == 'ALARM' (values from the request/state). Then DisableAlarmActions makes DescribeAlarms report ActionsEnabled false and a fresh OK->ALARM transition delivers nothing for the whole absence window with ApproximateNumberOfMessages 0; EnableAlarmActions makes ActionsEnabled true again and the next OK->ALARM transition delivers exactly one notification, whose NewStateReason is the StateReason of that last SetAlarmState call and is the only notification received since the baseline.

Actual (emulator): the baseline poll of the subscribed queue receives no message. No alarm notification is produced by the enabled-by-default transition, so the run consumes its whole budget inside the positive-control barrier and the harness reports 'Check timed out after 60.0s'. The ActionsEnabled flag itself cannot be scored: the disabled-window absence is indistinguishable from the enabled-window absence, since neither delivers anything.

## Steps to Reproduce
1. Boot the emulator from this checkout.
2. sns: CreateTopic. sqs: CreateQueue, read its QueueArn via GetQueueAttributes, and SetQueueAttributes with a Policy allowing Principal Service sns.amazonaws.com to sqs:SendMessage to that queue ARN with Condition ArnEquals aws:SourceArn = the topic ARN. sns: Subscribe(TopicArn=<topic>, Protocol='sqs', Endpoint=<queue arn>).
3. cloudwatch: PutMetricAlarm(AlarmName=<name>, Namespace=<a private namespace>, MetricName='Errors', Statistic='Average', Period=60, EvaluationPeriods=1, Threshold=1.0, ComparisonOperator='GreaterThanThreshold', AlarmActions=[<topic arn>], TreatMissingData='missing'). Do NOT call DisableAlarmActions — ActionsEnabled defaults to true.
4. cloudwatch: SetAlarmState(AlarmName=<name>, StateValue='ALARM', StateReason='behavioral-check-baseline'). It returns 200 empty, as AWS does.
5. sqs: ReceiveMessage on the queue (MaxNumberOfMessages=10, WaitTimeSeconds=2) in a loop. AWS delivers one alarm notification within seconds whose Message document reports AlarmName=<name> and NewStateValue='ALARM'; the emulator delivers nothing, and GetQueueAttributes ApproximateNumberOfMessages stays 0.
6. Then cloudwatch: DisableAlarmActions(AlarmNames=[<name>]), SetAlarmState 'OK', SetAlarmState 'ALARM' — still nothing (correct outcome, wrong reason); EnableAlarmActions(AlarmNames=[<name>]), SetAlarmState 'OK', SetAlarmState 'ALARM' — AWS delivers exactly one notification with NewStateReason equal to that call's StateReason, the emulator still delivers none.
