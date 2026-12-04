Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudwatch__events__sqs.xsvc-cloudwatch-1-alarm-state-change-chain-delivered-to-sqs
Issue-Key: cloudwatch__events__sqs.xsvc-cloudwatch-1-alarm-state-change-chain-delivered-to-sqs|_drive_until#31|AssertionError|raise AssertionError(
Issue-Commit: 7daa1952af02a52d37a8f5d3548632d01db36f56

# cloudwatch__events__sqs: a TreatMissingData='missing' alarm never transitions to INSUFFICIENT_DATA after publishing stops — it stays in its last data-driven state forever (1 cause)

> _Note: this issue was identified against the code base at commit `7daa1952af02a52d37a8f5d3548632d01db36f56`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutMetricAlarm

## Description
Cause 1 of 1: a metric alarm is never re-evaluated once its metric stops receiving data, so it never reaches INSUFFICIENT_DATA and the OK -> INSUFFICIENT_DATA transition is never published.

AWS: Smithy (com.amazonaws.cloudwatch) PutMetricAlarm.TreatMissingData — "Sets how this alarm is to handle missing data points. If TreatMissingData is omitted, the default behavior of missing is used... Valid Values: breaching | notBreaching | ignore | missing". With TreatMissingData='missing' the evaluator runs on the clock, one evaluation per Period, independently of whether anything was published: once the alarm's evaluation range (here Period=10 with StorageResolution=1, EvaluationPeriods=1, DatapointsToAlarm=1) holds no datapoint, the alarm leaves its current state for StateValue='INSUFFICIENT_DATA'. DescribeAlarms then reports that state with a non-empty StateReason — AWS words this class of reason as "Insufficient Data: <n> datapoint(s) was unknown.", where <n> is the alarm's evaluated-datapoint count, the only variable part — and a StateReasonData document whose recentDatapoints is [] and whose evaluatedDatapoints is one value-less bucket carrying only a timestamp strictly later than the last published bucket. The transition is also an EventBridge event on source 'aws.cloudwatch', detail-type 'CloudWatch Alarm State Change', resources [<alarm arn>], whose detail.previousState is byte-for-byte the prior OK state, so a default-bus rule with an SQS target sees the full chain ALARM -> OK -> INSUFFICIENT_DATA.

Emulator: the data-driven half works — the alarm is created in INSUFFICIENT_DATA, breaching data (90.0 > threshold 50.0) drives it to ALARM and in-range data (10.0) drives it back to OK, and those states are reported. But after publishing STOPS, the alarm never leaves 'OK' for the whole 240 s poll budget the check allows: DescribeAlarms keeps answering StateValue 'OK' with a StateReason that still names the last published datapoint ("Threshold Crossed: 1 out of the last 1 datapoints [...] was not greater than the threshold (50.0) (minimum 1 datapoint for ALARM -> OK transition)."), and no third state-change event is delivered. Hypothesis: alarm evaluation is driven only by metric ingestion (PutMetricData), so empty periods are never evaluated and TreatMissingData is never applied. Related open issue 20261128T204407Z-cloudwatch-ecs-sns-sqs-the-ecs-alarm-sns.md records an alarm under TreatMissingData='breaching' that never settles in ALARM at all under the heading cloudwatch__ecs__sns__sqs; it does not carry this check, and here evaluation on published data demonstrably works — only the missing-data (clock-driven) path is absent.

Why: a client that uses INSUFFICIENT_DATA to detect a publisher that has gone silent (a stopped agent, a deleted resource), or that wires InsufficientDataActions, or that builds a composite alarm on that state, is told the alarm is still 'OK' indefinitely — an outage is reported as healthy. Anything that consumes the alarm's state-change event stream also never sees the transition, so the delivered chain is short by one event and DescribeAlarms' StateReason/StateReasonData never describe an unknown bucket.

Fix: the cloudwatch alarm evaluation component — a clock-driven evaluator that evaluates every alarm's window each Period whether or not data arrived and applies TreatMissingData (missing | breaching | notBreaching | ignore) to periods with no datapoint — together with the state-transition path that writes StateReason/StateReasonData for the resulting state and publishes the 'CloudWatch Alarm State Change' event whose previousState is the prior state.

Traces: cloudwatch__events__sqs.xsvc-cloudwatch-1-alarm-state-change-chain-delivered-to-sqs, as an example.

## Evidence
Expected (AWS): after the alarm has been driven ALARM then OK by real published data and publishing stops, DescribeAlarms(AlarmNames=[<alarm>]).MetricAlarms[0].StateValue becomes 'INSUFFICIENT_DATA' within a few evaluation periods, with a non-empty StateReason of the "Insufficient Data: <n> datapoint(s) was unknown." form and StateReasonData {recentDatapoints: [], evaluatedDatapoints: [{timestamp: <a bucket after the last published one>}]}; the SQS queue behind a default-bus rule on source 'aws.cloudwatch' holds exactly the three transitions ['ALARM', 'OK', 'INSUFFICIENT_DATA'], each event's detail.previousState equal to the prior event's detail.state.

Actual (emulator): the replay reports, under '### cloudwatch__events__sqs': '[mismatch] xsvc-cloudwatch-1-alarm-state-change-chain-delivered-to-sqs — AssertionError: missing data (no further publishes) driving INSUFFICIENT_DATA never happened; last state 'OK' reason 'Threshold Crossed: 1 out of the last 1 datapoints [10.0 (29/11/26 16:24:40)] was not greater than the threshold (50.0) (minimum 1 datapoint for ALARM -> OK transition).'' The state stays 'OK' for the whole 240 s poll, and the StateReason still describes the last published datapoint, so no evaluation of the empty periods took place (the datapoint value and timestamp quoted here are this run's values; the requirement is only that the state move to INSUFFICIENT_DATA and the reason describe the unknown bucket).

## Steps to Reproduce
1. cloudwatch.PutMetricAlarm(AlarmName=<a>, Namespace=<ns>, MetricName='Load', Statistic='Maximum', Period=10, EvaluationPeriods=1, DatapointsToAlarm=1, Threshold=50.0, ComparisonOperator='GreaterThanThreshold', TreatMissingData='missing', ActionsEnabled=False).
2. cloudwatch.DescribeAlarms(AlarmNames=[<a>]) — the new alarm reads INSUFFICIENT_DATA (this holds).
3. events.PutRule on {"source":["aws.cloudwatch"],"detail-type":["CloudWatch Alarm State Change"]} with an SQS target whose queue policy grants events.amazonaws.com sqs:SendMessage.
4. cloudwatch.PutMetricData(Namespace=<ns>, MetricData=[{MetricName:'Load', Timestamp:<current 10 s bucket>, Value:90.0, StorageResolution:1}]) until DescribeAlarms reports ALARM.
5. PutMetricData the same series with Value=10.0 in later buckets until DescribeAlarms reports OK.
6. STOP publishing and poll cloudwatch.DescribeAlarms(AlarmNames=[<a>]). Observed: StateValue stays 'OK' indefinitely (240 s), StateReason unchanged; expected a move to 'INSUFFICIENT_DATA'.
7. Long-poll the SQS queue: only the ALARM and OK state-change events ever arrive; the INSUFFICIENT_DATA one never does.
