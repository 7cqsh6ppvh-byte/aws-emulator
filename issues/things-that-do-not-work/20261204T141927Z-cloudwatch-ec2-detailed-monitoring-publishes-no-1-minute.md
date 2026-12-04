Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudwatch__ec2.unmonitor-instances-restores-five-minute-cpu-publication-after-monitor-instances
Issue-Key: cloudwatch__ec2.unmonitor-instances-restores-five-minute-cpu-publication-after-monitor-instances|_poll#32|Timeout|time.sleep(interval_s)
Issue-Commit: 68354a84578f139fb0000db85be535d8e353e263

# cloudwatch/ec2: detailed monitoring publishes no 1-minute CPUUtilization datapoint after MonitorInstances, so the monitoring-cadence flow never completes

> _Note: this issue was identified against the code base at commit `68354a84578f139fb0000db85be535d8e353e263`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
MonitorInstances

## Description
AWS: recorded behavior only (AWS doc: 'manage-detailed-monitoring'). A basic-monitoring instance launches with Monitoring.State 'disabled'; MonitorInstances moves it to 'pending' and then 'enabled', and while it is enabled CloudWatch publishes AWS/EC2 CPUUtilization for that InstanceId dimension at 1-minute granularity — i.e. datapoints whose Timestamp is NOT on a 300-second boundary become readable through GetMetricStatistics(Period=60). UnmonitorInstances then walks the state to 'disabling'/'disabled' and the series returns to 5-minute boundaries while still being published.
Emulator: the flow never gets past the first metric observation. After MonitorInstances reached Monitoring.State 'enabled', the check polled GetMetricStatistics(Namespace=AWS/EC2, MetricName=CPUUtilization, Dimensions=[InstanceId], Period=60, Statistics=[Average]) for any off-grid (timestamp % 300 != 0) datapoint for its whole 600 s budget and never saw one, so the check ended on its deadline ('Check timed out after 600.0s') before UnmonitorInstances was ever exercised. Hypothesis: the emulator's AWS/EC2 CPUUtilization publication ignores the per-instance detailed-monitoring toggle and only ever writes 5-minute buckets (or writes nothing for a freshly launched instance).
Why: a client that enables detailed monitoring and then alarms or autoscales on 1-minute CPUUtilization gets no data at that resolution — alarms stay in INSUFFICIENT_DATA and any code that waits for the finer series hangs rather than failing. The before/after contrast that distinguishes detailed from basic monitoring is unobservable, so Monitoring.State is a string with no effect on what CloudWatch serves.
Fix: the metric-emission path that publishes AWS/EC2 CPUUtilization for an instance and its coupling to the instance's Monitoring state (the EC2 MonitorInstances/UnmonitorInstances handlers set the state; the publisher must change cadence with it).
Traces: cloudwatch__ec2.unmonitor-instances-restores-five-minute-cpu-publication-after-monitor-instances.

## Evidence
Report entry (### cloudwatch__ec2): '[mismatch] cloudwatch__ec2.unmonitor-instances-restores-five-minute-cpu-publication-after-monitor-instances — Error: Check timed out after 600.0s'. 600 s is exactly the check's _DETAILED_BUDGET_S, the budget of the poll for 'a 1-minute (off 5-minute grid) CPUUtilization datapoint for <instance> after MonitorInstances'; the earlier asserts (instance reaching 'running', Monitoring.State 'disabled' at launch, MonitorInstances answering 'pending' then settling at 'enabled') had already passed, and the asserts after this poll (UnmonitorInstances reporting 'disabling', state settling at 'disabled', a restored on-grid bucket, no late 1-minute datapoints) were never reached. The expected observation is a datapoint whose epoch second is not a multiple of 300; the concrete instance ids and timestamps of the run are per-run values and not part of the requirement.

## Steps to Reproduce
1) Create a VPC/subnet and RunInstances a t3.micro from the current al2023 AMI; wait for 'running' and confirm DescribeInstances reports Monitoring.State 'disabled'.
2) MonitorInstances(InstanceIds=[<id>]) — it reports 'pending' — and poll DescribeInstances until Monitoring.State is 'enabled'.
3) Poll cloudwatch GetMetricStatistics(Namespace='AWS/EC2', MetricName='CPUUtilization', Dimensions=[{InstanceId: <id>}], Period=60, Statistics=['Average'], StartTime=now-40m, EndTime=now+1m) for a datapoint whose Timestamp epoch second is not a multiple of 300. Against AWS one appears within ~400 s of the state reaching 'enabled'; against the emulator none ever appears.
4) (Blocked by step 3) UnmonitorInstances and verify the series returns to 5-minute boundaries while still publishing.
