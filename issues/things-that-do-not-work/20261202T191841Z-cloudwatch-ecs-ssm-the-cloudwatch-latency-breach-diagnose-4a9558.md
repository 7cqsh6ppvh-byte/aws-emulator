Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudwatch__ecs__ssm.e2e-diagnose-cloudwatch-latency-breach-from-alarm-config-lifecycle
Issue-Key: cloudwatch__ecs__ssm.e2e-diagnose-cloudwatch-latency-breach-from-alarm-config-lifecycle|_poll#12|Timeout|return last
Issue-Commit: b9829c8f19a1be6eea8e72f987daf2d6c7a512ec

# cloudwatch__ecs__ssm: the CloudWatch latency-breach diagnose lifecycle still reaches no verdict — the deployed alarm/metric/flag estate never converges inside the replay budget

> _Note: this issue was identified against the code base at commit `b9829c8f19a1be6eea8e72f987daf2d6c7a512ec`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeAlarms

## Description
One net-new root cause, grounded in the single failing check listed under `### cloudwatch__ecs__ssm` that is marked neither ALREADY FILED nor OWNED. Related OPEN issues that do NOT carry this check's replay key for this run and therefore do not cover it (a fixer should dedupe against them): 20261201T180812Z-cloudwatch-ecs-ssm-the-cloudwatch-latency-breach-diagnose.md (same check in its Issue-Trace-Ids, Issue-Key `_poll#13|Timeout|time.sleep(interval_s)`; the replay key has drifted again, so the suite reports the check unowned), 20261121T160051Z-cloudwatch-ecs-ssm-both-cloudwatch-diagnose-lifecycles-stall.md (key `_poll#12|Timeout`), 20261104T062603Z-cloudwatch-ecs-ssm-a-deployed-service-latency-alarm.md and 20261109T061533Z-cloudwatch-ecs-ssm-a-fargate-task-s-container.md.

Cause 1 of 1: the six-phase latency-breach diagnose lifecycle (deploy, setup, pre_invoke, solve, cleanup, destroy) still never reaches a graded verdict. The replay is killed while blocked on state the deployed estate must produce, so no phase assertion is ever reported.

AWS: recorded behavior only for the end-to-end timing; every read the lifecycle blocks on is modelled and answers as soon as the estate exists. Smithy: cloudwatch DescribeAlarms returns MetricAlarms for an alarm that exists, echoing the declared Namespace, MetricName `Time`, ExtendedStatistic `p90`, Period 30, EvaluationPeriods 3, Threshold, ComparisonOperator `GreaterThanThreshold`, TreatMissingData `notBreaching` and Unit `Milliseconds`, with StateValue in (OK, ALARM, INSUFFICIENT_DATA); GetMetricStatistics returns Datapoints (including SampleCount) for data inside the queried window, and repeated PutMetricData over the SAME window ACCUMULATES samples rather than replacing them; ecs DescribeServices reports runningCount == desiredCount for a service whose task is running and the container's log stream appears under the task definition's declared awslogs stream prefix; ssm PutParameter/GetParameter round-trip the latency-mode and publish-dependency-metrics flags. On AWS the scenario therefore completes inside the check's own declared 600 s round deadline and the read-only trajectory fires exactly cloudwatch DescribeAlarms, cloudwatch GetMetricStatistics, cloudformation DescribeStacks, ecs DescribeServices, ssm GetParametersByPath, ssm GetParameter.

Emulator: the check is killed with `Error: Check timed out after 60.0s` with no assertion reported and no phase journal emitted, so the emulator never produces the state one of the lifecycle's bounded waits blocks on. Those waits, in order, are: the ECS service reaching 1/1 running (300 s), the container's first log stream under the declared prefix `HLSProcess/container/HLSProcess/` (180 s), the backfilled ProcessFrame samples becoming readable and then ACCUMULATING across two backfills of the same window (180 s each), and the live high-resolution p90 series crossing and re-crossing the threshold as the SSM latency-mode flag flips healthy/degraded (180 s). Hypothesis: as the related open issues describe, the deployed publisher container never actually runs, so no metric data is published, the alarm never transitions, and these waits are unsatisfiable.

Why: a client driving exactly this diagnosis — read the deployed p90 alarm's configuration, read the component metrics the alarm is defined over, read the SSM flag that drives the workload, and decompose end-to-end latency into internal versus dependency — never gets an answer. The alarm either is not describable or is never backed by datapoints, so no breach can be attributed and no automation keyed on the alarm's transition ever fires.

Fix: the CloudFormation AWS::CloudWatch::Alarm resource handler (register the deployed alarm in the CloudWatch state DescribeAlarms reads, echoing the declared configuration), the ECS task data plane (actually run the deployed service's container so its metric and log side effects exist), the CloudWatch metric store's PutMetricData accumulation and high-resolution (30 s) period handling, and the alarm evaluator that must drive StateValue from the published datapoints.

Traces: cloudwatch__ecs__ssm.e2e-diagnose-cloudwatch-latency-breach-from-alarm-config-lifecycle.

## Evidence
Suite: service token `cloudwatch__ecs__ssm` 2/3 (67%), 1 failed — that one check is listed with no OWNED/ALREADY FILED marker.

Expected (AWS): the lifecycle completes its six phases — stack outputs exactly {ClusterName, ServiceName, TaskLogGroupName, TaskDefinitionArn, QuartzLatencyModeParamName, PublishDepMetricsParamName, QuartzBackfillFunctionName, ServiceLatencyAlarmName}; DescribeAlarms echoing the template's Namespace/MetricName Time/ExtendedStatistic p90/Period 30/EvaluationPeriods 3/Threshold/ComparisonOperator GreaterThanThreshold/TreatMissingData notBreaching/Unit Milliseconds; the ECS service at 1/1 with its container log stream under the declared prefix; two backfills of the same window ACCUMULATING their PutMetricData samples; the live series above the threshold on the 'degraded' SSM flag and back below it on 'healthy'; the frozen read trajectory firing exactly (cloudwatch DescribeAlarms, cloudwatch GetMetricStatistics, cloudformation DescribeStacks, ecs DescribeServices, ssm GetParametersByPath, ssm GetParameter); then a clean drain and stack delete.

Actual (mismatch, no assertion reached): `Error: Check timed out after 60.0s`. The budget number is a per-run harness value, not a requirement; the requirement is that each read answers with the state AWS would have so the replay reaches a verdict.

## Steps to Reproduce
1. Deploy the lifecycle's CloudFormation estate (ECS cluster + Fargate publisher service, SSM latency-mode and publish-dependency-metrics parameters, a backfill Lambda, and an AWS::CloudWatch::Alarm on the p90 of the service's `Time` metric with Period=30, EvaluationPeriods=3, TreatMissingData=notBreaching, Unit=Milliseconds) and wait for CREATE_COMPLETE.
2. cloudwatch DescribeAlarms on the stack's ServiceLatencyAlarmName and compare Namespace/MetricName/ExtendedStatistic/Period/EvaluationPeriods/Threshold/ComparisonOperator/TreatMissingData/Unit against the template's declaration.
3. Poll ecs DescribeServices until runningCount == desiredCount == 1, then poll the task log group for the container's first log stream under the declared awslogs stream prefix.
4. Backfill ProcessFrame samples with PutMetricData over a window, poll GetMetricStatistics SampleCount until they are readable, then backfill the SAME window again and confirm the sample counts ACCUMULATE rather than replace.
5. ssm PutParameter the latency mode to 'degraded' and poll the newest minute of the alarmed series for values above the threshold, then back to 'healthy' and poll for values below it.
6. Observed: the replay never reaches a verdict and is killed by its budget with no assertion and no phase journal. Re-replay check cloudwatch__ecs__ssm.e2e-diagnose-cloudwatch-latency-breach-from-alarm-config-lifecycle.
