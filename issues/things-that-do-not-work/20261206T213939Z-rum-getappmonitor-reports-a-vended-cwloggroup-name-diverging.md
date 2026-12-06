Issue-Source: trace-sweep-divergence
Issue-Trace: rum-app-monitor-full-configuration
Issue-Step: task#2
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: rum-app-monitor-full-configuration rum-basic-app-monitor-lifecycle
Issue-Shape-Id: com.amazonaws.rum#RUM
Issue-Key: rum|GetAppMonitor|2xx->2xx|$.AppMonitor.DataStorage.CwLog.CwLogGroup
Issue-Commit: 2c54b7df630d00fe9b4ffaa9e0b9f3cf9c73d4ec

# rum GetAppMonitor reports a vended CwLogGroup name diverging from the trace's vended log group

> _Note: this issue was identified against the code base at commit `2c54b7df630d00fe9b4ffaa9e0b9f3cf9c73d4ec`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetAppMonitor

## Description
Cause 1 of 1: the vended CloudWatch Logs group name GetAppMonitor advertises for an app monitor with log delivery on is not the name the recorded trace holds for that monitor's vended group.

AWS: GetAppMonitor (Smithy: GET /appmonitor/{Name}, 200, output AppMonitor) reports AppMonitor.DataStorage.CwLog.CwLogGroup, documented as "The name of the log group where the copies are stored" (Smithy: CwLog$CwLogGroup, target String — the model places NO @pattern and NO @length on it, and documents no text for the name). So for the name itself this is recorded behavior only: the recording carries the monitor's vended group name as ONE trace-bound value (the fixture's `cw_log_group` binding), i.e. the single name that identifies this monitor's vended group everywhere the trace refers to it — RUM vends it under the vended-logs prefix /aws/vendedlogs/RUMService_ and the account can then address that very group in CloudWatch Logs. The name is a property of the monitor, not of the read: every read of the monitor reports the same name, and that name is the group that actually exists.

Emulator: the read answers 200, and the body's AppMonitor.DataStorage.CwLog.CwLogGroup carries a name this emulator mints for itself — the prefix, the AppMonitorName, and twelve lowercase hex characters drawn from the service's own id counter, appended with no separator (observed on this corpus as a `/aws/vendedlogs/RUMService_<AppMonitorName><12 hex>` value). Replay reports $.AppMonitor.DataStorage.CwLog.CwLogGroup value_mismatch at this step: the expected value is the trace's bound vended-group name and the actual is the emulator's minted one, so the advertised name satisfies no binding the trace holds for that monitor. The same read diverges the same way in the second fixture of the cluster (rum-basic-app-monitor-lifecycle#task#4), so it is not specific to one monitor's configuration. Hypothesis: the suffix form is this emulator's own invention — the crate's state module itself records that the 12-hex WIDTH is "this emulator's own" and that the suffix's literal text "is not documented anywhere" — so nothing relates the name RUM advertises here to the name that identifies the same monitor's vended group elsewhere in the trace.

Why: a client reads CwLogGroup precisely in order to address that group by name — tail it (logs:DescribeLogStreams / logs:GetLogEvents / logs:FilterLogEvents), set retention on it, read its resource policy, or match it against the group name it learned from another source (a logs:DescribeLogGroups listing under the /aws/vendedlogs/RUMService_ prefix, a template, a delivery policy). When the name the read advertises is not the name that otherwise identifies the monitor's vended group, every such client addresses a group other than the one holding the telemetry, and the two halves of the same fact (what RUM says the group is called, and what the group is called) disagree.

Fix: the vended log-group naming in this service's state — the mint a create/update runs when CwLogEnabled is turned on, and the record field the read projection reports — so that the name GetAppMonitor (and ListAppMonitors) advertises is the name the trace binds for that monitor and is the name the group is provisioned under in CloudWatch Logs. No status or error code is involved: the read is a 200 whose one field is wrong.

Traces: rum-app-monitor-full-configuration#task#2 (representative) and rum-basic-app-monitor-lifecycle#task#4. Code read while diagnosing: services/service-com-amazonaws-rum-rum/src/state.rs lines 142-162 (CW_LOG_GROUP_PREFIX and the self-chosen CW_LOG_GROUP_SUFFIX_LEN), lines 1468-1476 (mint_cw_log_group), line 2852 (cw_log_group_name), lines 997-1000 and 1055-1059 (the record field GetAppMonitor projects into DataStorage.CwLog.CwLogGroup); services/service-com-amazonaws-rum-rum/src/state/cw_log_delivery.rs lines 202-235 (the group provisioned under that same minted name).

## Evidence
Replay step rum-app-monitor-full-configuration#task#2, operation GetAppMonitor, verdict mismatch, expected_status 200 / actual_status 200.
Divergent key: $.AppMonitor.DataStorage.CwLog.CwLogGroup — value_mismatch.
  expected: the trace-bound vended log group for this monitor (fixture binding '{{cw_log_group}}', unsatisfied by the response)
  actual:   '/aws/vendedlogs/RUMService_<AppMonitorName><12 lowercase hex chars>' as minted by this emulator (one recorded run showed '/aws/vendedlogs/RUMService_sim2real-probe-rum-rum-fullcfg-d17644085f06fd2a7a55'; the monitor name and the hex suffix are per-run values, the FORM is what diverges)
Cluster member showing the same divergence: rum-basic-app-monitor-lifecycle#task#4 (affected_count 2).
Everything else in both responses matched, including CwLogEnabled, so the divergence is the advertised group NAME alone.

## Steps to Reproduce
1. Replay fixture rum-app-monitor-full-configuration against the emulator and stop at step task#2 (same shape at rum-basic-app-monitor-lifecycle#task#4).
2. The fixture creates an app monitor with CwLogEnabled true (CreateAppMonitor), then reads it back: GET /appmonitor/<Name> (GetAppMonitor).
3. Compare AppMonitor.DataStorage.CwLog.CwLogGroup in the 200 body against the vended log group name the trace binds for that monitor.
4. Cross-check against CloudWatch Logs: logs:DescribeLogGroups with logGroupNamePrefix '/aws/vendedlogs/RUMService_' — the advertised name must be exactly the group that exists and the one the trace refers to; the emulator instead reports its own minted '<prefix><name><12 hex>' name.
