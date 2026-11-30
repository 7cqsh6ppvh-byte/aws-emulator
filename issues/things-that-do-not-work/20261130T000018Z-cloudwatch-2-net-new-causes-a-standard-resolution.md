Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudwatch.metric-data-high-resolution-period cloudwatch.high-resolution-metric-math-alarm-not-breaching-recovers-to-ok-while-a-missing-twin-goes-insufficient-data
Issue-Shape-Id: com.amazonaws.cloudwatch#GraniteServiceVersion20100801
Issue-Key: cloudwatch.metric-data-high-resolution-period|run#12|AssertionError|assert std_datapoints == [], (
Issue-Key: cloudwatch.high-resolution-metric-math-alarm-not-breaching-recovers-to-ok-while-a-missing-twin-goes-insufficient-data|_poll#13|AssertionError|raise AssertionError(f"{description} not met within {timeout_s}s; last {last!r}")
Issue-Commit: 31c984c214ceffdc5ca852ef7c8dc60c9ee5cc4c

# cloudwatch: 2 net-new causes — a standard-resolution datum is served at a sub-minute Period again (recurrence of a closed fix), and a metric-math alarm never leaves ALARM once its series goes silent

> _Note: this issue was identified against the code base at commit `31c984c214ceffdc5ca852ef7c8dc60c9ee5cc4c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetMetricStatistics

## Description
TWO net-new root causes, both grounded in failing checks the suite report lists under `### cloudwatch` that the replay marked neither "ALREADY FILED" nor "OWNED by" an open issue (the other 27 cloudwatch failures in this run are OWNED). A fixer must close BOTH before submitting; each cause names its own failing check id.

=== Cause 1 of 2: GetMetricStatistics serves a REGULAR-resolution datum for a sub-minute Period. Failing check id: cloudwatch.metric-data-high-resolution-period. ===

RECURRENCE of the closed issue 20261125T060021Z-cloudwatch-a-standard-resolution-datum-is-readable-at.md, which carried exactly this check id (Issue-Trace-Ids: cloudwatch.metric-data-high-resolution-period) and exactly this replay key (`run#12|AssertionError|assert std_datapoints == []`) and was closed as fixed; the check fails again with the identical assertion, so that fix did not hold. It is not a refusal — both calls answer HTTP 200 — so this is filed as a fresh cause rather than a reopened refusal.

AWS:      Smithy: MetricDatum$StorageResolution — "Valid values are 1 and 60. Setting this to 1 specifies this metric as a high-resolution metric, so that CloudWatch stores the metric with sub-minute resolution down to one second. Setting this to 60 specifies this metric as a regular-resolution metric, which CloudWatch stores at 1-minute resolution. ... This field is optional, if you do not specify it the default of 60 is used." Smithy: GetMetricStatisticsInput$Period — "The granularity, in seconds, of the returned data points. For metrics with regular resolution, a period can be as short as one minute (60 seconds) and must be a multiple of 60. For high-resolution metrics that are collected at intervals of less than one minute, the period can be 1, 5, 10, 20, 30, 60, or any multiple of 60. High-resolution metrics are those metrics stored by a PutMetricData call that includes a StorageResolution of 1 second." The model states the storage rule but not the read outcome, so the outcome is recorded behavior only: a datum published WITHOUT StorageResolution (default 60) is stored at 1-minute resolution and a sub-minute read of it over a window that does not contain its whole-minute bucket returns HTTP 200 with an EMPTY Datapoints list; the identical datum IS returned by a Period=60 read of a window containing its minute. A twin datum published with StorageResolution=1 at the same instant IS returned by the sub-minute read, at its own sub-minute bucket. Neither call is an error and no error code is involved; the divergence lives entirely in the Datapoints list.

Emulator: both twins behave as high resolution. The regular-resolution twin comes back from the Period=1 read, stamped on the whole minute: "got [{'Timestamp': datetime.datetime(2026, 11, 29, 23, 49, tzinfo=tzlocal()), 'Sum': 42.0, 'Unit': 'Count'}]" where Datapoints: [] is required. (The instant, the value 42.0 and the unit are this run's own request inputs, not part of the requirement; the requirement is the empty list for the regular-resolution metric and the populated one for its high-resolution twin.) The high-resolution Period=1 read and the regular-resolution Period=60 read both behave in the same run, so ingestion and storage are fine and only the per-datum resolution gate on the read is wrong.

Note for the fixer — two OPEN issues demand what looks like the opposite rule and must not be "fixed" by simply removing the gate again: 20261128T231146Z-cloudwatch-a-sub-minute-period-makes-regular-resolution.md and 20261128T174230Z-cloudwatch-logs-cloudwatch-getmetricstatistics-at-a-sub-minute-period-returns.md require that a regular-resolution datum still be REPORTED at a sub-minute Period, stamped on its whole-minute boundary. Neither carries this check's replay key, so neither covers this check, and the oscillation between the two closed fixes (20261121T172826Z and 20261125T060021Z) is the symptom of treating them as contradictory. Hypothesis (neither the model nor these recordings state it): the two rules agree if a regular-resolution datum is folded into its MINUTE bucket and emitted only when that whole-minute timestamp lies inside the requested [StartTime, EndTime) window. This check's window is T-30s..T+30s with T mid-minute, so the minute boundary falls BEFORE StartTime and AWS has nothing to return, while the other issues' windows contain the minute boundary and AWS returns the bucket. The emulator in this run returned a datapoint stamped 23:49:00 for a window starting after 23:49:00, which is wrong under either reading.

Why:      a client cannot tell a high-resolution series from a regular one, so the storage class it opted into means nothing: code that probes sub-minute readability to decide whether a metric supports 1-second dashboards or high-resolution alarms gets a false positive on every regular metric and then builds Period=1/10/30 alarms and widgets that behave completely differently (empty graphs, INSUFFICIENT_DATA) against real AWS. Conversely, a datapoint is reported at a timestamp outside the requested window, so any caller that trusts [StartTime, EndTime) — graph rendering, windowed aggregation, backfill detection — double-counts or misplaces samples.

Fix:      the shared metric-store read path of the cloudwatch service: PutMetricData ingestion must record each datum's effective StorageResolution (omitted => 60), and the window/period fold used by both the GetMetricStatistics and GetMetricData handlers must decide per datum whether the requested Period may see it, and must only emit buckets whose timestamp lies inside the requested window. The rule belongs in the common window helper shared by the two read operations, not in one handler.

Traces:   cloudwatch.metric-data-high-resolution-period (the Period=1 read of the standard-resolution twin; the high-resolution Period=1 read and the standard-resolution Period=60 read in the same check pass).

=== Cause 2 of 2: a METRIC MATH alarm is never re-evaluated once its series goes silent — it stays in ALARM instead of honouring TreatMissingData. Failing check id: cloudwatch.high-resolution-metric-math-alarm-not-breaching-recovers-to-ok-while-a-missing-twin-goes-insufficient-data. ===

AWS:      Smithy: PutMetricAlarmInput$TreatMissingData — "Sets how this alarm is to handle missing data points. If TreatMissingData is omitted, the default behavior of missing is used. ... Valid Values: breaching | notBreaching | ignore | missing". The model does not state the evaluation outcome, so that part is recorded behavior only: an alarm whose Metrics are an expression pair (a non-returning MetricStat `m1` plus a ReturnData expression `e1 = m1 * 2`) is evaluated exactly like a single-metric alarm, and each evaluation period with no datapoint in the computed series is substituted per TreatMissingData. With EvaluationPeriods=1 and DatapointsToAlarm=1 over a 10 s high-resolution period, an alarm that fired on real data therefore LEAVES ALARM within a few periods of publication stopping: the notBreaching arm goes straight ALARM -> OK (no INSUFFICIENT_DATA in between, which the check asserts from DescribeAlarmHistory), and the identical `missing` arm goes to INSUFFICIENT_DATA. Both answers are HTTP 200 DescribeAlarms reads; no error code is involved.

Emulator: neither alarm ever leaves ALARM. After publication stops, DescribeAlarms keeps reporting the last data-driven state for the whole observation window: "AssertionError: both alarms leaving ALARM once the series is silent not met within 240s; last {'notBreaching': 'ALARM', 'missing': 'ALARM'}". The preceding legs pass in the same run — both alarms store the m1/e1 expression pair with m1's 10 s Period and both reach ALARM on the published breach — so the alarm is wired and evaluated while data exists and is simply never re-evaluated for a period that has no datapoint. (240 s is the check's own ceiling and is never asserted as a latency; the requirement is that the two arms end in different states, OK and INSUFFICIENT_DATA.)

Why:      every missing-data contract breaks: a notBreaching alarm latches ALARM forever after a transient breach, so AlarmActions never see the recovery transition and anything gated on OK (auto-recovery, scale-in, ticket closure) never runs; a `missing` alarm never reports that its metric stopped arriving, which is the one signal clients use to detect a dead publisher; and the four TreatMissingData policies become indistinguishable, so no client can rely on the policy it configured. Dashboards and runbooks read a stale state with no indication the series is silent.

Fix:      the cloudwatch alarm evaluator: evaluation must be driven by the passage of evaluation periods, not by metric ingestion, so that a period whose query (including a metric-math expression over its source MetricStats) yields no datapoint is substituted according to the alarm's TreatMissingData and can move the state, write the StateReason AWS words for that treatment, and append the StateUpdate history item. The computed-series path must share the same missing-data substitution as the single-metric path rather than skipping evaluation when the expression has no input points.

Traces:   cloudwatch.high-resolution-metric-math-alarm-not-breaching-recovers-to-ok-while-a-missing-twin-goes-insufficient-data. Ungraded corroboration, deliberately NOT part of this issue's grading basis: cloudwatch.alarm-missing-data-and-m-of-n-treat-missing-data-four-way-over-one-hole ran out of the runner's time budget while waiting for the four single-metric TreatMissingData arms to move over one data hole and raised its own "the run budget ended first; not graded" TimeoutError, so it reached no verdict and is not listed in trace_ids. Related OPEN issues that describe the same evaluator behavior but are filed under other service headings and do not carry this check's replay key, so they do not cover it: 20261129T214620Z-cloudwatch-sns-sqs-an-alarm-is-never-re.md, 20261129T165741Z-cloudwatch-events-sqs-a-treatmissingdata-missing-alarm-never.md and 20261128T204407Z-cloudwatch-ecs-sns-sqs-the-ecs-alarm-sns.md — this one is the metric-math/high-resolution path under `### cloudwatch`.

## Evidence
Replay of simparity-behavioral-aws-v1 against the emulator built from this checkout: 1181/1317 passed (89.7%), bootstrap_signal false. Under `### cloudwatch`: 703/732 (96%), 29 failed; 27 are OWNED by open issues, the 2 below are not.

--- Cause 1 ---
[mismatch] cloudwatch.metric-data-high-resolution-period
  File "check_cloudwatch_metric_data_high_resolution_period.py", line 72, in run
    assert std_datapoints == [], (
  AssertionError: a standard-resolution (60s) datum must not produce a sub-minute (Period=1) datapoint the way the high-resolution twin did, got [{'Timestamp': datetime.datetime(2026, 11, 29, 23, 49, tzinfo=tzlocal()), 'Sum': 42.0, 'Unit': 'Count'}]

Request class: ONE PutMetricData into a fresh namespace carrying two datums at the same instant T and the same value — {MetricName: HighResMetric, Timestamp: T, Value: 42.0, Unit: Count, StorageResolution: 1} and {MetricName: StdResMetric, Timestamp: T, Value: 42.0, Unit: Count} (StorageResolution omitted => 60). Then three reads:
  1. GetMetricStatistics(HighResMetric, StartTime=T-30s, EndTime=T+30s, Period=1, Statistics=[Sum]) — expected one datapoint, Sum 42.0. Emulator: correct (passes).
  2. GetMetricStatistics(StdResMetric, StartTime=T-30s, EndTime=T+30s, Period=1, Statistics=[Sum]) — expected HTTP 200 with Datapoints: []. Emulator: HTTP 200 with ONE datapoint, stamped on the whole minute (before StartTime) with Sum 42.0. <- the divergence
  3. GetMetricStatistics(StdResMetric, StartTime=T-90s, EndTime=T+90s, Period=60, Statistics=[Sum]) — expected one datapoint, Sum 42.0, and must keep working. Emulator: correct.
No status or error code diverges (both reads are 200); the whole divergence is the presence of the datapoint. T, 42.0 and Count are this run's inputs; the empty list is the requirement.

--- Cause 2 ---
[mismatch] cloudwatch.high-resolution-metric-math-alarm-not-breaching-recovers-to-ok-while-a-missing-twin-goes-insufficient-data
  File "check_cloudwatch_high_resolution_metric_math_alarm_not_breaching_recovers_to_ok_while_a_missing_twin_goes_insufficient_data.py", line 82, in run
    settled = _poll(ctx, states, lambda s: "ALARM" not in s.values(), timeout_s=_ALARM_DEADLINE_S, ...)
  File "...", line 110, in _poll
    raise AssertionError(f"{description} not met within {timeout_s}s; last {last!r}")
  AssertionError: both alarms leaving ALARM once the series is silent not met within 240s; last {'notBreaching': 'ALARM', 'missing': 'ALARM'}

Request class: two PutMetricAlarm calls that differ ONLY in TreatMissingData ('notBreaching' vs 'missing'), each with Metrics=[{Id: m1, ReturnData: false, MetricStat: {Metric: {Namespace: <unique ns>, MetricName: Errors, Dimensions: [Camera_name=ALL, Operation=FrameQuartzLag]}, Period: 10, Stat: Maximum}}, {Id: e1, Expression: "m1 * 2", Label: "weighted errors", ReturnData: true}], EvaluationPeriods=1, DatapointsToAlarm=1, Threshold=100.0, ComparisonOperator=GreaterThanThreshold, ActionsEnabled=false. A breaching value (500.0, StorageResolution=1) is published until both alarms read ALARM, then publication STOPS.
Expected (AWS): DescribeAlarms settles at {'notBreaching': 'OK', 'missing': 'INSUFFICIENT_DATA'} within a few 10 s periods of the silence, and DescribeAlarmHistory(HistoryItemType=StateUpdate) for the notBreaching arm ends ...ALARM -> OK with NO INSUFFICIENT_DATA item after the ALARM.
Actual (emulator): both arms stay 'ALARM' for the whole window; no further StateUpdate is written for either. Controls that PASSED first in the same check: both alarms read back the m1/e1 pair in order with m1's Period 10, and both reached ALARM from the published breach.

## Steps to Reproduce
Cause 1 (cloudwatch.metric-data-high-resolution-period):
1. git_clone the repo, boot the emulator built from the checkout and replay simparity-behavioral-aws-v1; the check reproduces under `### cloudwatch`.
2. PutMetricData into a fresh namespace with two datums at one instant T and value 42.0: one with StorageResolution=1 (HighResMetric), one with StorageResolution omitted (StdResMetric).
3. GetMetricStatistics(HighResMetric, StartTime=T-30s, EndTime=T+30s, Period=1, Statistics=['Sum']) — one datapoint is expected and returned today.
4. GetMetricStatistics(StdResMetric, same window, Period=1, Statistics=['Sum']) — expected HTTP 200 with Datapoints: []; observed one datapoint stamped on the whole-minute boundary that precedes StartTime.
5. GetMetricStatistics(StdResMetric, StartTime=T-90s, EndTime=T+90s, Period=60, Statistics=['Sum']) — the datum must still be returned here after the fix.
6. Regression guard for the two open issues cited above: publish a regular-resolution datum, then read a sub-minute Period over a window that DOES contain its whole-minute boundary — that read must still return the minute-stamped bucket.
7. Re-replay cloudwatch.metric-data-high-resolution-period.

Cause 2 (cloudwatch.high-resolution-metric-math-alarm-not-breaching-recovers-to-ok-while-a-missing-twin-goes-insufficient-data):
1. In a fresh namespace, PutMetricAlarm twice with identical Metrics=[m1 (MetricStat Period=10, Stat=Maximum, ReturnData=false), e1 (Expression 'm1 * 2', ReturnData=true)], EvaluationPeriods=1, DatapointsToAlarm=1, Threshold=100.0, ComparisonOperator='GreaterThanThreshold', ActionsEnabled=false — one with TreatMissingData='notBreaching', the other with TreatMissingData='missing'.
2. DescribeAlarms both: Metrics must read back as the m1/e1 pair with m1 Period=10 (passes today).
3. PutMetricData 500.0 on the source metric with StorageResolution=1 every few seconds until both alarms report StateValue='ALARM' (passes today).
4. STOP publishing and poll DescribeAlarms. Expected: the notBreaching arm reaches 'OK' and the missing arm reaches 'INSUFFICIENT_DATA' within a few 10 s periods. Observed: both remain 'ALARM' indefinitely.
5. DescribeAlarmHistory(HistoryItemType='StateUpdate', ScanBy='TimestampAscending') on the notBreaching arm: expected to end ALARM -> OK with no INSUFFICIENT_DATA item after the ALARM; observed no state update at all after the ALARM.
6. Re-replay the check id in trace_ids.
