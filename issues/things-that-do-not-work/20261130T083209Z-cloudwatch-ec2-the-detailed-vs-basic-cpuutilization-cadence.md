Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudwatch__ec2.detailed-monitoring-shortens-the-cpu-metric-period-and-basic-does-not
Issue-Key: cloudwatch__ec2.detailed-monitoring-shortens-the-cpu-metric-period-and-basic-does-not|_poll_until#25|Timeout|time.sleep(interval_s)
Issue-Commit: baf3c717f21f87d16e7eb4a530315d6247505769

# cloudwatch__ec2: the detailed-vs-basic CPUUtilization cadence scenario now reaches NO verdict — the check is killed at its 600 s budget, so MonitorInstances is never shown to shorten the publication period

> _Note: this issue was identified against the code base at commit `baf3c717f21f87d16e7eb4a530315d6247505769`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
MonitorInstances

## Description
Cause 1 of 1: after MonitorInstances switches one instance to detailed monitoring, the emulator never publishes an AWS/EC2 CPUUtilization datapoint on a minute that is NOT a 5-minute wall-clock boundary, so the scenario's discriminating poll (420 s budget) cannot converge and the whole check is killed at the harness's 600 s budget with no verdict at all. Failing check: cloudwatch__ec2.detailed-monitoring-shortens-the-cpu-metric-period-and-basic-does-not (verdict: mismatch, 'Check timed out after 600.0s').

NOTE: this is NOT the failure already filed as 20261125T150300Z-cloudwatch-ec2-a-basic-monitoring-instance-publishes-cpuutilization.md. That open issue is keyed to the final assertion `assert len(basic_in_span) <= 1` (the basic twin publishing per-minute), i.e. the check RAN to its cadence comparison and disagreed on the basic leg. The emulator now stalls long before that assertion is reached, so no cadence comparison happens on either leg and that issue's replay key no longer fires. Closing this one requires the run to produce a verdict; it is adjacent to 20261126T034854Z-cloudwatch-ec2-unmonitorinstances-still-cannot-be-shown-to.md ('no 1-minute datapoint is ever produced'), which reports the same missing per-minute publication from the restore direction.

AWS: publication cadence is documented, not modelled. Smithy (services/service-com-amazonaws-ec2-amazonec2/smithy-model/com-amazonaws-ec2-amazonec2.json): MonitorInstances takes InstanceIds (required, xmlName InstanceId) and returns InstanceMonitorings with no modelled errors and no statement about metric periods; the CloudWatch model (service-com-amazonaws-cloudwatch-graniteserviceversion20100801) models GetMetricStatistics with no statement about publication period either — so recorded/documented behavior only. AWS documents (EC2 User Guide, manage-detailed-monitoring: "Basic monitoring | Status check metrics are available in 1-minute periods. All other metrics are available in 5-minute periods." / "Detailed monitoring | You can get metrics in 1-minute periods") that an instance under basic monitoring publishes CPUUtilization once per 5-minute wall-clock bucket (epoch second % 300 == 0), and that after MonitorInstances reports Monitoring.State 'pending'/'enabled' the same instance publishes one datapoint per minute, i.e. datapoints land on minutes that are not multiples of 5, within roughly two publication intervals. Unit is Percent and the per-instance dimension set is exactly {InstanceId}.

Emulator: the run makes no progress to a verdict. The check launches two t3.micro twins in ONE RunInstances call, waits for `running`, confirms both report Monitoring.State='disabled', reads a baseline with GetMetricStatistics(Namespace=AWS/EC2, MetricName=CPUUtilization, Dimensions=[{InstanceId}], Period=60), calls MonitorInstances on exactly one twin, and then polls up to 420 s for a single post-switch datapoint whose epoch second % 300 != 0. No such off-grid datapoint appears, so that poll runs to its deadline and the harness kills the check at 600 s; the replay reports only 'Error: Check timed out after 600.0s' with no assertion reached. Hypothesis: the AWS/EC2 instance-metric emitter publishes on one fixed grid regardless of the instance's monitoring state, so flipping monitoring to 'enabled' changes nothing a reader can observe and the per-minute series the check waits for never exists.

Why: a client cannot distinguish basic from detailed monitoring, and MonitorInstances is effectively a no-op for metric data. Code that sizes an alarm Period, a dashboard period or a cost estimate off the published cadence gets it wrong in both directions: it sees no new per-minute series after enabling detailed monitoring, and any 60 s-period alarm built on the assumption of detailed monitoring never evaluates on real datapoints. Worse, the scenario yields no verdict at all, so this whole area of fidelity is unmeasured.

Fix: the EC2 instance-metric emitter that publishes AWS/EC2 datapoints into the CloudWatch metric store, together with the per-instance monitoring state that MonitorInstances/UnmonitorInstances mutates — the emitter must read that state at INGEST and bucket non-status-check metrics on 300 s boundaries while the state is 'disabled' and on 60 s boundaries once it is 'enabled' (re-bucketing on the read Period cannot satisfy it, because the check reads both twins at Period=60 over the same span).

Traces: cloudwatch__ec2.detailed-monitoring-shortens-the-cpu-metric-period-and-basic-does-not.

## Evidence
Expected: within ~2 publication intervals of MonitorInstances returning Monitoring.State 'pending'/'enabled' for the switched twin, GetMetricStatistics(Namespace="AWS/EC2", MetricName="CPUUtilization", Dimensions=[{"Name":"InstanceId","Value":<switched id>}], Period=60, Statistics=[Average,SampleCount]) returns at least one datapoint whose timestamp is NOT on a 5-minute boundary (epoch second % 300 != 0), Unit=Percent; over one 300 s span after the switch the detailed twin yields >= 3 datapoints while the twin left on basic yields <= 1. The check then completes and renders a verdict.

Actual: no off-grid (per-minute) CPUUtilization datapoint is ever returned for the switched instance. The 420 s poll described as "instance <id> publishing a CPUUtilization datapoint on a minute that is NOT a 5-minute boundary after MonitorInstances — the single observation that separates 1-minute from 5-minute publication" never satisfies its predicate, and the replay ends with: "Error: Check timed out after 600.0s". Verdict: mismatch, no assertion reached, so neither the detailed leg (>= 3 datapoints) nor the basic leg (<= 1 datapoint) is ever evaluated. Instance ids and timestamps in the check's messages are per-run values; the requirement is the grid (300 s buckets while 'disabled', 60 s buckets while 'enabled').

## Steps to Reproduce
1. Resolve the public SSM parameter /aws/service/ami-amazon-linux-latest/al2023-ami-kernel-default-x86_64 and launch TWO t3.micro instances with one RunInstances call into a subnet of the run's shared VPC, leaving Monitoring unset (API default = basic).
2. Poll DescribeInstances until both reach State.Name='running' and both report Monitoring.State='disabled'.
3. Poll GetMetricStatistics(Namespace="AWS/EC2", MetricName="CPUUtilization", Dimensions=[{InstanceId}], Period=60, Statistics=["Average","SampleCount"]) over the last 30 minutes until each instance has at least one datapoint; note every timestamp is on a 5-minute boundary.
4. Call MonitorInstances(InstanceIds=[<first instance>]) and poll DescribeInstances until it reports Monitoring.State='enabled'.
5. Poll the same GetMetricStatistics read for the switched instance for up to 420 s looking for a datapoint with int(Timestamp.timestamp()) % 300 != 0.
6. Observe no such datapoint ever appears; the check consumes its whole budget and is killed at 600 s without reaching the cadence comparison.
