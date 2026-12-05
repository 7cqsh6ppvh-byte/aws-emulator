Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudwatch.alarm-missing-data-and-m-of-n-treat-missing-data-four-way-over-one-hole
Issue-Shape-Id: com.amazonaws.cloudwatch#GraniteServiceVersion20100801
Issue-Key: cloudwatch.alarm-missing-data-and-m-of-n-treat-missing-data-four-way-over-one-hole|run#23|TimeoutError|raise TimeoutError(
Issue-Commit: 39097bd98d70c068eb67be50eb957cfd497e3809

# cloudwatch: the four TreatMissingData policies never diverge over a data hole — high-resolution alarms are not evaluated for periods with no datapoints, so breaching/notBreaching/missing arms never leave their last data-driven state

> _Note: this issue was identified against the code base at commit `39097bd98d70c068eb67be50eb957cfd497e3809`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutMetricAlarm

## Description
Cause 1 of 1: CloudWatch alarm evaluation in the emulator is driven only by arriving datapoints. Once publication stops, no further evaluation happens for the empty periods, so `TreatMissingData` is never consulted and every arm of the four-way decision table (breaching / notBreaching / ignore / missing) stays in the state its last datapoint produced. The check that exercises all four policies over ONE hole on a 10 s (high-resolution) period therefore never reaches a verdict at all: the arms that must move never move, the poll runs until the run budget is exhausted, and the post-hole decision table, the StateReason wording and the StateUpdate history can never be graded.
  AWS: Smithy (CloudWatch, PutMetricAlarm.TreatMissingData): "Sets how this alarm is to handle missing data points. If TreatMissingData is omitted, the default behavior of missing is used. ... Valid Values: breaching | notBreaching | ignore | missing" (and, per the same member's docs, only AWS/DynamoDB metrics always `ignore`). AWS evaluates each alarm on its period schedule regardless of whether data arrived, so over a single empty period on a Period=10, EvaluationPeriods=1, DatapointsToAlarm=1 alarm the four policies reach three distinct states: `breaching` -> ALARM, `notBreaching` -> OK, `missing` -> INSUFFICIENT_DATA, `ignore` -> retains its prior evaluated state (OK after an OK baseline, ALARM after an ALARM baseline). The movers' StateReason is AWS's fixed text for the missing-data treatment, with the period count and datapoint count taken from the alarm's configuration and the hole: "Threshold Crossed: no datapoints were received for <N> period and <N> missing datapoint was treated as [Breaching].", the same sentence with "[NonBreaching]" for notBreaching, and "Insufficient Data: <N> datapoint was unknown." for `missing` (N is a value from the request/hole, not part of the fixed text). DescribeAlarmHistory records one StateUpdate per mover whose oldState is the evaluated baseline (OK or ALARM, not INSUFFICIENT_DATA), and the `ignore` arms get NO new StateUpdate and an unchanged StateUpdatedTimestamp.
  Emulator: the eight alarms are created and do reach their data-driven baselines, but after publication stops none of the four moving arms (clear/breaching -> ALARM, breach/notBreaching -> OK, clear/missing and breach/missing -> INSUFFICIENT_DATA) ever changes state; DescribeAlarms keeps reporting the last datapoint-derived StateValue and StateReason ("Threshold Crossed: 1 out of the last 1 datapoints [...]"), so the poll for the movers exhausts the whole remaining run budget and the replay ends in TimeoutError ("every moving arm to move during the hole: the run budget ended first"). No missing-data StateReason and no missing-data StateUpdate is ever produced; the decision table, the verbatim reason strings and the history assertions are never reached.
  Why: a client that relies on TreatMissingData to detect a stalled publisher gets nothing — a dead metric is indistinguishable from a healthy one, `breaching` never alarms, `missing` never reports INSUFFICIENT_DATA, and `ignore` is indistinguishable from the other three, so the whole documented missing-data semantics (and the InsufficientDataActions wired to it) are inert. High-resolution alarms are affected as well as standard ones, so even a 10 s period gives no transition.
  Fix: the CloudWatch alarm evaluator / alarm state machine (period-scheduled evaluation independent of metric ingestion), plus the StateReason/StateReasonData rendering and the DescribeAlarmHistory StateUpdate emission for missing-data transitions. Related open issues describe the same evaluator gap under OTHER service headings and do not carry this check id: 20261129T214620Z-cloudwatch-sns-sqs-an-alarm-is-never-re.md, 20261129T165741Z-cloudwatch-events-sqs-a-treatmissingdata-missing-alarm-never.md and 20261128T204407Z-cloudwatch-ecs-sns-sqs-the-ecs-alarm-sns.md; this check adds the four-way policy table, the high-resolution (Period=10) path and the StateReason/history requirements.
  Traces: cloudwatch.alarm-missing-data-and-m-of-n-treat-missing-data-four-way-over-one-hole.

## Evidence
Check cloudwatch.alarm-missing-data-and-m-of-n-treat-missing-data-four-way-over-one-hole — verdict [error]:
  File "check_cloudwatch_alarm_missing_data_and_m_of_n_treat_missing_data_four_way_over_one_hole.py", line 165, in run
    raise TimeoutError(
  TimeoutError: every moving arm to move during the hole: the run budget ended first; not graded

Expected (AWS), over one empty period after publication stops, for eight alarms identical but for TreatMissingData and metric (Namespace unique per run, Statistic=Maximum, Period=10, EvaluationPeriods=1, DatapointsToAlarm=1, Threshold=10, ComparisonOperator=GreaterThanThreshold):
  ('clear','breaching') -> ALARM, StateReason "Threshold Crossed: no datapoints were received for 1 period and 1 missing datapoint was treated as [Breaching]."
  ('breach','notBreaching') -> OK, StateReason "Threshold Crossed: no datapoints were received for 1 period and 1 missing datapoint was treated as [NonBreaching]."
  ('clear','missing') and ('breach','missing') -> INSUFFICIENT_DATA, StateReason "Insufficient Data: 1 datapoint was unknown."
  ('clear','ignore') -> OK and ('breach','ignore') -> ALARM, with NO new StateUpdate and an unchanged StateUpdatedTimestamp.
  (The leading "Threshold Crossed:"/"Insufficient Data:" sentences are AWS's fixed text; the period count and datapoint count come from the alarm's configuration and the hole.)

Actual (emulator): every alarm keeps its baseline StateValue and its datapoint-derived StateReason of the form "Threshold Crossed: 1 out of the last 1 datapoints [<value>] was greater than the threshold ..." for the entire poll window; none of the four moving arms transitions, so the check cannot reach the decision-table, StateReason or DescribeAlarmHistory assertions before the run budget ends.

## Steps to Reproduce
1. PutMetricData two custom high-resolution metrics (StorageResolution=1) in a run-unique namespace: a clear one (value 1) and a breaching one (value 99), stamped on the last minute's 10 s grid.
2. PutMetricAlarm eight alarms on those two metrics, one per TreatMissingData value ('breaching','notBreaching','ignore','missing'), all with Statistic=Maximum, Period=10, EvaluationPeriods=1, DatapointsToAlarm=1, Threshold=10, ComparisonOperator=GreaterThanThreshold, ActionsEnabled=False.
3. Keep publishing until DescribeAlarms shows every clear-metric alarm OK and every breach-metric alarm ALARM with an evaluated StateReason ("Threshold Crossed: 1 out of the last 1 datapoints ..."). This succeeds today.
4. STOP publishing and poll DescribeAlarms. Within a few 10 s periods the breaching arm on the clear metric must become ALARM, the notBreaching arm on the breaching metric must become OK, both 'missing' arms must become INSUFFICIENT_DATA, and the two 'ignore' arms must hold their baseline state with an unchanged StateUpdatedTimestamp.
5. Observe that no arm ever changes state: DescribeAlarms keeps the pre-hole StateValue/StateReason and DescribeAlarmHistory records no missing-data StateUpdate, so the poll runs until the run budget is exhausted.
