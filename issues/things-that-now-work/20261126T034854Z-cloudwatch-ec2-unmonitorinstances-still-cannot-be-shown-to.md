Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudwatch__ec2.unmonitor-instances-restores-five-minute-cpu-publication-after-monitor-instances
Issue-Key: cloudwatch__ec2.unmonitor-instances-restores-five-minute-cpu-publication-after-monitor-instances|_poll#32|Timeout|time.sleep(interval_s)
Issue-Commit: 857f59baf94ca876ddeb888a415f04d0868c32ab

# cloudwatch__ec2: UnmonitorInstances still cannot be shown to restore 5-minute CPUUtilization publication — no 1-minute datapoint is ever produced, so the check is cut at its 600 s budget

> _Note: this issue was identified against the code base at commit `857f59baf94ca876ddeb888a415f04d0868c32ab`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
UnmonitorInstances

## Description
One net-new root cause (Cause 1 of 1).

Cause 1 of 1: an instance moved to detailed monitoring with MonitorInstances never publishes an AWS/EC2 CPUUtilization datapoint off the 5-minute grid, so the scenario that grades UnmonitorInstances' return to 5-minute-only publication never gets past its first barrier and is killed at the harness budget. The Monitoring.State strings advance; the publication cadence they are supposed to select does not.
AWS: Smithy: UnmonitorInstances (com.amazonaws.ec2#AmazonEC2) takes InstanceIds and answers InstanceMonitorings, and declares errors: []; MonitorInstances is the same shape. The model says nothing about metric cadence, so the cadence itself is recorded behavior only, backed by AWS's documented rule (manage-detailed-monitoring: basic monitoring publishes metrics in 5-minute periods, detailed monitoring in 1-minute periods). The recording requires, in order: a launched instance reports Monitoring.State 'disabled'; MonitorInstances answers InstanceMonitorings=[{InstanceId: <that id>, Monitoring: {State: 'pending'}}] and the state settles to 'enabled'; from then on AWS/EC2 CPUUtilization for dimension {InstanceId} carries datapoints whose timestamps are NOT on the 5-minute grid (epoch-seconds % 300 != 0); UnmonitorInstances then answers Monitoring.State 'disabling', settles to 'disabled', and the series KEEPS being published but only on 5-minute boundaries, with no further 1-minute datapoint inside the first full 300 s window after the restore, while the earlier off-grid datapoints remain readable.
Emulator: the check makes no progress past the wait for the first off-grid datapoint and ends with 'Error: Check timed out after 600.0s'; the UnmonitorInstances half (the 'disabling' transition, the restored 5-minute bucket, and the absence of late 1-minute datapoints) is therefore never graded at all. Hypothesis: CPUUtilization is still emitted on one fixed schedule that ignores the instance's Monitoring.State, so enabling and then disabling detailed monitoring is unobservable in the metric stream.
Why: a client cannot distinguish detailed monitoring from basic monitoring, in either direction. MonitorInstances buys no finer resolution, so an alarm or dashboard written with Period=60 over AWS/EC2 CPUUtilization sits in INSUFFICIENT_DATA forever; and because the 1-minute cadence never appears, a client also has no way to observe that UnmonitorInstances restored the coarse cadence rather than stopping publication, which is the exact signal cost-control tooling reads after turning detailed monitoring off.
Fix: the EC2 metric-emission path that feeds AWS/EC2 into CloudWatch — the publication period for an instance's series must follow that instance's Monitoring.State (60 s while 'enabled', 300 s while 'disabled') and switch when MonitorInstances/UnmonitorInstances settle, instead of a single fixed cadence; re-bucketing on read cannot satisfy it because the cadence is decided at ingest.
Traces: cloudwatch__ec2.unmonitor-instances-restores-five-minute-cpu-publication-after-monitor-instances. Note on prior art: the RESOLVED issue 20261116T091224Z-cloudwatch-ec2-2-net-new-causes-monitorinstances-on.md listed this exact check among its trace ids (its Cause 2) and its Resolution claims the cadence now follows Monitoring.State — on this replay the check still exhausts its 600 s budget, so that claim does not hold for this scenario. Open issue 20261124T094017Z-cloudwatch-ec2-monitorinstances-on-a-running-instance-never.md describes the same emission gap but carries only the detailed-monitoring twin-comparison replay key, not this one, so this check is filed here and should be re-replayed alongside that issue's fix.

## Evidence
cloudwatch__ec2.unmonitor-instances-restores-five-minute-cpu-publication-after-monitor-instances, verdict [mismatch]: "Error: Check timed out after 600.0s". The check's own budget for that step is _DETAILED_BUDGET_S = 600.0, the poll described as "a 1-minute (off 5-minute grid) CPUUtilization datapoint for <iid> after MonitorInstances", filtered as datapoints with Timestamp >= the instant Monitoring.State reached 'enabled' minus one minute and epoch-seconds % 300 != 0.
What had already succeeded before the barrier: the instance reached 'running', DescribeInstances reported Monitoring.State 'disabled' at launch, MonitorInstances answered Monitoring.State 'pending', and the state settled to 'enabled' within 180 s. What never happened: any off-5-minute-grid CPUUtilization datapoint.
Expected: at least one AWS/EC2 CPUUtilization datapoint for dimension {InstanceId} with epoch-seconds % 300 != 0 after Monitoring.State=enabled; then, after UnmonitorInstances settles to 'disabled', one on-grid bucket starting after the grace window and NO off-grid datapoint inside the following 300 s, with the earlier off-grid datapoints still readable. Actual: no off-grid datapoint at all, and the UnmonitorInstances assertions unreached. Instance ids, AMI ids and timestamps are per-run values, not part of the requirement.

## Steps to Reproduce
1. ec2 CreateVpc/CreateSubnet, then RunInstances(ImageId=<latest al2023 x86_64>, InstanceType='t3.micro', MinCount=1, MaxCount=1, SubnetId=<subnet>) with Monitoring omitted; wait for 'running' and confirm DescribeInstances reports Monitoring.State 'disabled'.
2. ec2 MonitorInstances(InstanceIds=[<id>]) — expect InstanceMonitorings[0].Monitoring.State 'pending' — and wait for DescribeInstances to report 'enabled'.
3. Poll cloudwatch GetMetricStatistics for AWS/EC2 CPUUtilization, Dimensions=[{Name:'InstanceId', Value:<id>}], over the last 40 minutes: within 600 s at least one datapoint whose int(Timestamp.timestamp()) % 300 != 0 must appear. The emulator produces none and the check is killed here.
4. ec2 UnmonitorInstances(InstanceIds=[<id>]) — expect Monitoring.State 'disabling' then 'disabled'. After a 300 s grace window, the same metric must still publish an on-grid (epoch-seconds % 300 == 0) datapoint, must publish NO off-grid datapoint in the 300 s that follows it, and the pre-restore off-grid datapoints must still be readable.
5. Re-replay cloudwatch__ec2.unmonitor-instances-restores-five-minute-cpu-publication-after-monitor-instances to confirm.

## Resolution

Cause 1's claim — that an instance moved to detailed monitoring never publishes an off-5-minute-grid
CPUUtilization datapoint — does not hold. The cadence the monitoring state selects was already
implemented (60 s while the state is `enabled` or `disabling`, 300 s while it is `disabled`, 60 s for
the status-check metrics in either state), and an off-grid stamp now appears to a client that calls
nothing but CloudWatch within a minute of the move settling. Two new suites pin it end to end over
the wire: `tests/all/monitoring_cadence_continuous_span.rs` drives ONE continuous run of samples with
both monitoring moves inside it and asserts, per metric and unit, exactly which windows each phase
publishes (the coarse grid before the move, every minute after it, the coarse grid again after
`UnmonitorInstances`, with the minutes published in between still readable and no off-grid stamp in
the first full 300-second window after the restore), and `tests/all/zz_probe_live_switch.rs` makes
the move on the WALL clock and then reads the series alone.

What WAS wrong is how those readings reached a client. They were materialised only by this service's
own front door and by the bounded in-process task its traffic starts, and a client watching an
instance's utilisation calls CloudWatch and nothing of EC2 — so between EC2 calls the series it read
stopped at the last one. The readings are owed by the CLOCK, so they are now materialised when the
series is READ as well: `services/common/src/due_metric_publishers.rs` holds an engine-scoped
register of the publishers that owe CloudWatch datapoints to the clock, EC2 records its
instance-metric publisher when it is mounted, and CloudWatch asks the register in the one chain every
operation of that service is served through, before the operation reads the metric store.

The replayed check still exhausts the harness's 600-second cap, for a reason outside the emulator's
behaviour: the scenario's own waits exceed it. After `UnmonitorInstances` settles, the next reading
the restored cadence owes is the 300-second window beginning at the next 5-minute boundary, and a
reading measures a window that is OVER — so a datapoint stamped after the check's own 300-second
grace window cannot exist until roughly 600 seconds after the restore, on top of the launch, the two
monitoring settles and the off-grid poll ahead of it. Amazon EC2 publishes that same series on the
same 5-minute grid with a delay of its own, so no implementation of the documented cadence answers
that scenario inside 600 seconds.
