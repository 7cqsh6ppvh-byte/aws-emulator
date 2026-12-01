Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudwatch__ec2.unmonitor-instances-restores-five-minute-cpu-publication-after-monitor-instances
Issue-Key: cloudwatch__ec2.unmonitor-instances-restores-five-minute-cpu-publication-after-monitor-instances|_poll#32|Timeout|time.sleep(interval_s)
Issue-Commit: c3ae848f816016b68d87df1950eff149b7c9a0b2

# cloudwatch__ec2: enabling detailed monitoring never produces 1-minute (off-5-minute-grid) AWS/EC2 CPUUtilization datapoints, so the MonitorInstances/UnmonitorInstances cadence contrast never materialises

> _Note: this issue was identified against the code base at commit `c3ae848f816016b68d87df1950eff149b7c9a0b2`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
MonitorInstances

## Description
One net-new root cause, grounded in a failing behavioral check under the suite heading `cloudwatch__ec2`.

Cause 1 of 1: an instance whose Monitoring.State has reached `enabled` keeps publishing AWS/EC2 CPUUtilization only on the 5-minute grid; no 1-minute datapoint is ever readable, so detailed monitoring is a state string with no effect on publication cadence.

AWS: Smithy: MonitorInstances/UnmonitorInstances take a required InstanceIds list and answer InstanceMonitorings (wire name `instancesSet`) of {InstanceId, Monitoring:{State}}; neither declares a modeled error. The cadence itself is documented behavior, not modeled (AWS EC2 User Guide, "Enable or turn off detailed monitoring"): an instance launches with Monitoring.State `disabled` (basic, 5-minute publication); MonitorInstances answers `pending` and the instance settles at `enabled`, after which AWS/EC2 CPUUtilization for that InstanceId dimension is published once per MINUTE — i.e. datapoints appear with timestamps whose epoch second is NOT a multiple of 300; UnmonitorInstances answers `disabling`, the instance settles at `disabled`, and publication returns to 5-minute buckets (timestamps on the 300-second grid) while CONTINUING to publish — it does not stop.

Emulator: the check exhausts the harness's wall-clock ceiling (`Error: Check timed out after 600.0s`) without reaching the UnmonitorInstances legs. Its poll for "a 1-minute (off 5-minute grid) CPUUtilization datapoint for <instance> after MonitorInstances" (read with GetMetricStatistics at Period=60 over AWS/EC2 CPUUtilization with the InstanceId dimension) never satisfies, so no off-grid datapoint became readable after Monitoring.State reached `enabled`. Note on attribution: because the check's own polling budgets (300 s to running, 600 s for the off-grid datapoint, then a 300 s grace and a 900 s restore window) exceed the 600 s ceiling, the timeout itself bounds only the first half of the check — the attributable observation is that the detailed-monitoring cadence change had not appeared by the ceiling; the UnmonitorInstances restore legs were never graded and may hold further divergences. Other checks under this heading pass, so AWS/EC2 CPUUtilization publication as such works; only its period is insensitive to the monitoring state.

Why: detailed monitoring is what a client buys to alarm at 1-minute resolution. Against this emulator a PutMetricAlarm on AWS/EC2 CPUUtilization with Period=60 after MonitorInstances is permanently starved of data (it sits in INSUFFICIENT_DATA instead of evaluating), autoscaling and dashboards built on the 1-minute series see gaps, and the before/after contrast that proves MonitorInstances had any effect at all cannot be observed: Monitoring.State changes while publication does not.

Fix: the EC2 instance metric-emission component that publishes AWS/EC2 CPUUtilization into CloudWatch must read the instance's per-instance detailed-monitoring state and choose the publication period from it (1-minute buckets while `enabled`, 5-minute buckets while `disabled`), and the Monitoring.State machine driven by MonitorInstances/UnmonitorInstances (pending→enabled, disabling→disabled) must be the input to that choice rather than a standalone field.

Traces: cloudwatch__ec2.unmonitor-instances-restores-five-minute-cpu-publication-after-monitor-instances.

## Evidence
Failing check: cloudwatch__ec2.unmonitor-instances-restores-five-minute-cpu-publication-after-monitor-instances — `Error: Check timed out after 600.0s`.

Expected (AWS): after MonitorInstances(InstanceIds=[i]) answers Monitoring.State `pending` and DescribeInstances settles on `enabled`, GetMetricStatistics(Namespace=AWS/EC2, MetricName=CPUUtilization, Dimensions=[{InstanceId: i}], Period=60) returns at least one datapoint whose timestamp is not on the 300-second grid; then UnmonitorInstances answers `disabling`, settles at `disabled`, and subsequent datapoints are on the 300-second grid only — still non-empty.

Actual: the off-grid poll never satisfies within its budget and the check is cut off at the 600 s ceiling, having produced no 1-minute datapoint; the restore half of the check is never reached.

## Steps to Reproduce
1. Create a VPC and subnet, RunInstances one t3.micro and wait for state `running`; DescribeInstances reports Monitoring.State `disabled`.
2. Call MonitorInstances(InstanceIds=[<id>]): it should answer Monitoring.State `pending`, and DescribeInstances should settle on `enabled`.
3. Poll GetMetricStatistics(Namespace="AWS/EC2", MetricName="CPUUtilization", Dimensions=[{Name:"InstanceId", Value:<id>}], Period=60, Statistics=["Average"]) over the last 40 minutes and look for a datapoint whose timestamp's epoch second is not a multiple of 300 — none appears; only on-grid (5-minute) datapoints are returned.
4. Call UnmonitorInstances(InstanceIds=[<id>]) and repeat the read: AWS returns to on-grid-only publication without stopping, which cannot be distinguished here because step 3 never produced the off-grid contrast.
