Issue-Source: trace-sweep-divergence
Issue-Trace: cloudwatch-alarm-firing-describe-filter-mistakes
Issue-Step: task#4
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: cloudwatch-alarm-firing-describe-filter-mistakes cloudwatch-albos-alarm-lookup-and-state-mistakes cloudwatch-sftp-traj-add-alarm-actions cloudwatch-sftp-traj-alarm-reference-reads cloudwatch-latency-alarm-history-query-mistakes cloudwatch-rshealth-operator-fix-mistakes
Issue-Shape-Id: com.amazonaws.cloudwatch#GraniteServiceVersion20100801
Issue-Key: monitoring|DescribeAlarms|2xx->2xx|$.MetricAlarms[*].StateReasonData
Issue-Key: monitoring|DescribeAlarmHistory|2xx->2xx|$.AlarmHistoryItems[*].HistoryData
Issue-Key: monitoring|DescribeAlarmsForMetric|2xx->2xx|$.MetricAlarms[*].StateReasonData
Issue-Key: monitoring|DescribeAlarmHistory|2xx->2xx|$.AlarmHistoryItems[*]
Issue-Key: monitoring|DescribeAlarmHistory|2xx->2xx|$.AlarmHistoryItems[*].HistorySummary
Issue-Commit: ce4e647af9d024a580139dbf910245ec861daa74

# monitoring: alarm StateReasonData and HistoryData JSON documents diverge from AWS

> _Note: this issue was identified against the code base at commit `ce4e647af9d024a580139dbf910245ec861daa74`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeAlarms, DescribeAlarmsForMetric, DescribeAlarmHistory

## Description
FOUR causes, all in the JSON documents this service embeds inside string members of an alarm read — MetricAlarm$StateReasonData and AlarmHistoryItem$HistoryData. Every alarm read that serves one of those documents diverges from the recorded AWS document, either in the document's structure (causes 1-3) or in what an update's delta record states and how many history items the write leaves behind (cause 4). All four are reads that answer 200, so a client is told a wrong story about WHY an alarm is in the state it reports. 4 causes must be closed before this issue is submitted.

=== Cause 1 of 4: MetricAlarm.StateReasonData reports a measurement-free document for an alarm that transitioned (DescribeAlarms) ===
Fixture cloudwatch-alarm-firing-describe-filter-mistakes, step task#4.
AWS: MetricAlarm$StateReasonData is "An explanation for the alarm state, in JSON format." (Smithy: MetricAlarm.StateReasonData, com-amazonaws-cloudwatch-graniteserviceversion20100801). Beyond that the model states no layout, so: recorded behavior only — the fixture asserts the document's SHAPE (the recorded value is redacted as '<shaped-not-asserted>'), i.e. the member set and per-member structure AWS wrote for this alarm, not one run's numbers. In the recorded form, the document reports what the evaluation actually graded: the per-period values it had under recentDatapoints, and one evaluatedDatapoints entry per period the verdict rests on, each entry carrying that period's timestamp plus, for a period a datapoint was measured over, the sampleCount and value measured over it. The requirement is that structure; the instants, values, period, statistic and threshold are variable parts taken from the alarm's configuration and the series it grades.
Emulator: serves a document whose structure is the "nothing was measured" one instead: recentDatapoints is EMPTY and every evaluatedDatapoints entry carries only `timestamp` — no `sampleCount`, no `value` — e.g. {"version":"1.0","queryDate":...,"startDate":...,"unit":null,"statistic":"p90","period":60,"recentDatapoints":[],"threshold":15000.0,"evaluatedDatapoints":[{"timestamp":...},{"timestamp":...},{"timestamp":...}]}. The companion history document (cause 2) shows the same alarm explaining itself with "Threshold Crossed: no datapoints were received for 3 periods and 3 missing datapoints were treated as [Breaching]."
Hypothesis: the evaluation grades none of the datapoints the trajectory published for the alarm (dimension-set / period / unit selection, or the evaluation range), so it reaches ALARM by missing-data substitution and renders the substituted-slot layout; and/or a periodic evaluation overwrites a StateReasonData a SetAlarmState call supplied (the settle path rewrites state_reason and state_reason_data on every evaluation).
Why: a client reads recentDatapoints/evaluatedDatapoints to learn which measurements tripped the alarm. Against the emulator it finds no measurement at all and concludes the alarm fired on absent data, so an operator view, a runbook or an auto-remediation keyed on the breaching values has nothing to key on, and a consumer that validates the document's shape rejects it.
Fix: the alarm evaluation's state-reason-data builder and the datapoint selection that fills its slots (state::alarm_evaluation — state_reason_data and the graded-window construction behind it), not the DescribeAlarms serializer, which only re-serves the stored member.
Traces: cloudwatch-alarm-firing-describe-filter-mistakes#task#4 (cluster of 7 steps: also #task#5, cloudwatch-albos-alarm-lookup-and-state-mistakes#task#4 and #task#6, cloudwatch-sftp-traj-add-alarm-actions#task#5 and #task#7, cloudwatch-sftp-traj-alarm-reference-reads#task#2).

=== Cause 2 of 4: AlarmHistoryItem.HistoryData for a state transition carries the same measurement-free record (DescribeAlarmHistory) ===
Fixture cloudwatch-alarm-firing-describe-filter-mistakes, step task#6.
AWS: AlarmHistoryItem$HistoryData is "Data about the alarm, in JSON format." (Smithy: AlarmHistoryItem.HistoryData, @length 1..4095). Recorded behavior only for the layout: a state-transition item records {"version":"1.0","oldState":{stateValue,stateReason},"newState":{stateValue,stateReason,stateReasonData}}, and newState mirrors the alarm's own state members — so a transition decided over measured datapoints records the datapoint-citing stateReason sentence (fixed text "Threshold Crossed: " ... "datapoints ... were greater than the threshold ...", with the counts, cited values, timestamps and threshold taken from the evaluation) and a stateReasonData holding those datapoints. The fixture asserts this document's shape, not its values.
Emulator: newState.stateReason is the missing-data sentence "Threshold Crossed: no datapoints were received for 3 periods and 3 missing datapoints were treated as [Breaching]." and newState.stateReasonData is the same measurement-free document as cause 1 (recentDatapoints [], timestamp-only evaluatedDatapoints), so the recorded shape does not hold.
Why: alarm history is the audit trail of why an alarm moved. A consumer replaying history sees every firing attributed to absent data rather than to the values that breached, so post-incident analysis and alarm-tuning built on HistoryData draw the wrong conclusion.
Fix: the same evaluation that decides the transition, plus the transition record builder in state::alarm_history_documents that embeds the alarm's state snapshot.
Traces: cloudwatch-alarm-firing-describe-filter-mistakes#task#6 (cluster of 4 steps: also cloudwatch-albos-alarm-lookup-and-state-mistakes#task#8, cloudwatch-latency-alarm-history-query-mistakes#task#6, cloudwatch-sftp-traj-alarm-reference-reads#task#5).

=== Cause 3 of 4: DescribeAlarmsForMetric serves the same divergent StateReasonData ===
Fixture cloudwatch-alarm-firing-describe-filter-mistakes, step task#9.
AWS: DescribeAlarmsForMetric returns MetricAlarms, the same MetricAlarm shape with the same StateReasonData document as DescribeAlarms (Smithy: DescribeAlarmsForMetric output MetricAlarms -> MetricAlarm). Recorded behavior only for the document layout; see cause 1.
Emulator: the per-metric reader returns the measurement-free document described in cause 1 ($.MetricAlarms[0].StateReasonData fails the recorded shape), so the divergence is visible on this operation too and a fix confined to DescribeAlarms would leave it.
Why: a client that looks an alarm up by metric rather than by name gets the same wrong explanation, so the defect cannot be worked around by choosing the other reader.
Fix: shared with cause 1 — the stored StateReasonData the evaluation writes; verify through this operation's handler as well.
Traces: cloudwatch-alarm-firing-describe-filter-mistakes#task#9 (cluster of 2 steps: also cloudwatch-sftp-traj-alarm-reference-reads#task#8).

=== Cause 4 of 4: a ConfigurationUpdate history item's originalUpdatedFields omits the member the write changed, and the overwrite records one item too many (DescribeAlarmHistory) ===
Fixture cloudwatch-rshealth-operator-fix-mistakes, step task#8.
AWS: recorded behavior only. A PutMetricAlarm that OVERWRITES an existing alarm records exactly one ConfigurationUpdate item, whose HistoryData is {"version":"1.0","type":"Update","updatedAlarm":{<the whole stored alarm>},"originalUpdatedFields":{<every member the write changed, with the value it had before>}}. In the recording the write flipped ComparisonOperator from GreaterThanThreshold to LessThanThreshold, and the item's originalUpdatedFields names BOTH changed members: {"alarmConfigurationUpdatedTimestamp":<previous instant>,"comparisonOperator":"GreaterThanThreshold"}. The member names and the delta rule are the requirement; the instants, the alarm name and the ARN are variable parts from the request and the store.
Emulator: the newest item's originalUpdatedFields is {"alarmConfigurationUpdatedTimestamp":<instant>} ALONE — comparisonOperator, the member the overwrite actually changed, is missing — and the page does not line up with the recording either: $.AlarmHistoryItems[1].HistoryData and $.AlarmHistoryItems[1].HistorySummary both differ and $.AlarmHistoryItems[2] is extra (expected None), so the emulator leaves one history item more than the overwrite should produce and the whole page is shifted by it. Hypothesis: a re-store of the alarm that only re-stamps AlarmConfigurationUpdatedTimestamp (e.g. the evaluation settling the alarm) records a second ConfigurationUpdate item, which is both the extra item and the reason the newest delta names the timestamp alone.
Why: alarm configuration history is read as a diff — which member changed and what it was. A client is told the only thing that changed was a timestamp, sees an update event that corresponds to no caller write, and finds the real change (the comparison operator) only by diffing full snapshots itself; drift detection and change audit over DescribeAlarmHistory therefore both report wrongly.
Fix: the configuration-update history recording — state::alarm_history_documents (configuration_history_data / original_updated_fields) and the write path that records an item when it re-stamps an alarm without a caller-visible configuration change.
Traces: cloudwatch-rshealth-operator-fix-mistakes#task#8.

Not covered by anything already open: the open monitoring issues concern alarm-write validation wording (20261029T203422Z), ValidationException message text (20261102T112036Z), page-walk termination (20261202T144014Z), DashboardEntry.Size (20261204T134413Z) and AnomalyDetectorId formatting (20261205T013252Z). None of them touches the content of StateReasonData/HistoryData or the configuration-update delta.

## Evidence
Replay of simparity-wire-aws-v1 (154 fixtures, 882 steps, 840 passed, score 95.2%).

Cause 1 — DescribeAlarms, expected 200 / actual 200, $.MetricAlarms[0].StateReasonData: value_mismatch (expected '<shaped-not-asserted>', got '{"version":"1.0","queryDate":"...","startDate":"...","unit":null,"statistic":"p90","period":60,"recentDatapoints":[],"threshold":15000.0,"evaluatedDatapoints":[{"timestamp":"..."},{"timestamp":"..."},{"timestamp":"..."}]}') — recentDatapoints empty and evaluatedDatapoints entries carrying only `timestamp`, no `sampleCount`/`value`. 7 affected steps.

Cause 2 — DescribeAlarmHistory, expected 200 / actual 200, $.AlarmHistoryItems[0].HistoryData: value_mismatch (expected '<shaped-not-asserted>', got '{"version":"1.0","oldState":{"stateValue":"INSUFFICIENT_DATA","stateReason":"Unchecked: Initial alarm creation"},"newState":{"stateValue":"ALARM","stateReason":"Threshold Crossed: no datapoints were received for 3 periods and 3 missing datapoints were treated as [Breaching].","stateReasonData":{..."recentDatapoints":[],..."evaluatedDatapoints":[{"timestamp":...},...]}}}'). 4 affected steps.

Cause 3 — DescribeAlarmsForMetric, expected 200 / actual 200, $.MetricAlarms[0].StateReasonData: same measurement-free document. 2 affected steps.

Cause 4 — DescribeAlarmHistory, expected 200 / actual 200, diverging keys $.AlarmHistoryItems[0].HistoryData, $.AlarmHistoryItems[1].HistoryData, $.AlarmHistoryItems[1].HistorySummary, $.AlarmHistoryItems[2].
  expected [0].HistoryData ... "originalUpdatedFields":{"alarmConfigurationUpdatedTimestamp":"2026-10-09T13:33:55.834+0000","comparisonOperator":"GreaterThanThreshold"}
  got      [0].HistoryData ... "originalUpdatedFields":{"alarmConfigurationUpdatedTimestamp":"2026-12-06T08:36:28.721+0000"}
  and $.AlarmHistoryItems[2]: extra (expected None, got an item) — one history item more than the recording holds. (The instants and the generated alarm ARN above differ per run and are not themselves the finding; the missing `comparisonOperator` entry and the extra item are.)

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the simparity-wire-aws-v1 wire corpus.
2. Cause 1: replay fixture cloudwatch-alarm-firing-describe-filter-mistakes to step task#4 — create a metric alarm, publish the datapoints the trajectory publishes for it, let it transition, then call DescribeAlarms and parse MetricAlarms[0].StateReasonData: recentDatapoints is [] and each evaluatedDatapoints entry has only `timestamp`.
3. Cause 2: same fixture, step task#6 — call DescribeAlarmHistory for that alarm and parse AlarmHistoryItems[0].HistoryData: newState.stateReason is the "no datapoints were received" sentence and newState.stateReasonData is the measurement-free document.
4. Cause 3: same fixture, step task#9 — call DescribeAlarmsForMetric with the alarm's metric and dimensions; MetricAlarms[0].StateReasonData shows the same document.
5. Cause 4: replay fixture cloudwatch-rshealth-operator-fix-mistakes to step task#8 — PutMetricAlarm an alarm, then PutMetricAlarm again with ComparisonOperator changed from GreaterThanThreshold to LessThanThreshold, then DescribeAlarmHistory with HistoryItemType ConfigurationUpdate: the newest item's originalUpdatedFields names only alarmConfigurationUpdatedTimestamp (no comparisonOperator) and the page carries one item more than AWS recorded.
