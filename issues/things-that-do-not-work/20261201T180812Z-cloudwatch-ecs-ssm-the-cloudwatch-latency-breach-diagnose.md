Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudwatch__ecs__ssm.e2e-diagnose-cloudwatch-latency-breach-from-alarm-config-lifecycle
Issue-Key: cloudwatch__ecs__ssm.e2e-diagnose-cloudwatch-latency-breach-from-alarm-config-lifecycle|_poll#13|Timeout|time.sleep(interval_s)
Issue-Commit: 5d4b3a14b960c26075ed90523acb3a9d71637d6d

# cloudwatch__ecs__ssm: the CloudWatch latency-breach diagnose lifecycle still never reaches a verdict — the deployed alarm/latency estate never converges, while its sibling alarm-firing lifecycle now passes

> _Note: this issue was identified against the code base at commit `5d4b3a14b960c26075ed90523acb3a9d71637d6d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeAlarms

## Description
One net-new root cause, grounded in the single failing check the suite lists under `### cloudwatch__ecs__ssm` that is marked neither ALREADY FILED nor OWNED. Related OPEN issues that do not carry this check's replay key for this run and therefore do not cover it: 20261121T160051Z-cloudwatch-ecs-ssm-both-cloudwatch-diagnose-lifecycles-stall.md (it names this check in its Issue-Trace-Ids, but its keys are `_poll#12|Timeout`, and the replay now dies before reaching that poll, so the suite reports the check as unowned — a fixer should dedupe against it; note its OTHER check, cloudwatch__ecs__ssm.e2e-diagnose-cloudwatch-alarm-firing-lifecycle, PASSES in this run, so only the latency-breach lifecycle still stalls), 20261104T062603Z-cloudwatch-ecs-ssm-a-deployed-service-latency-alarm.md and 20261109T061533Z-cloudwatch-ecs-ssm-a-fargate-task-s-container.md.

Cause 1 of 1: the six-phase latency-breach diagnose lifecycle (deploy, setup, pre_invoke, solve, cleanup, destroy) never reaches a graded verdict — the replay is killed by its budget while blocked on the deployed estate, so no phase's assertion is ever reported.
AWS: recorded behavior only for the end-to-end timing; every read the lifecycle blocks on is modelled and answers as soon as the estate exists — Smithy: cloudwatch DescribeAlarms returns MetricAlarms for an alarm that exists (echoing the template's Namespace, MetricName, ExtendedStatistic p90, Period 30, EvaluationPeriods 3, Threshold, ComparisonOperator GreaterThanThreshold, TreatMissingData notBreaching, Unit Milliseconds) with StateValue in [OK, ALARM, INSUFFICIENT_DATA); GetMetricStatistics/GetMetricData return Datapoints for data inside the queried window (PutMetricData backfills ACCUMULATE over a repeated window rather than replace); ecs DescribeServices reports runningCount == desiredCount for a service whose task is running, and the container's log stream appears under the declared prefix; ssm PutParameter/GetParameter round-trip the latency-mode and publish-dependency-metrics flags. On AWS the scenario therefore completes inside its own declared 600 s round deadline.
Emulator: the check is killed with `Error: Check timed out after 60.0s` with no assertion reported and no phase journal emitted, so the emulator never produces the state one of the bounded waits blocks on. The waits in order are: the ECS service reaching 1/1 running (300 s), the container's first log stream under `HLSProcess/container/HLSProcess/` (180 s), the backfilled ProcessFrame samples becoming readable and ACCUMULATING across two backfills of the same window (180 s each), and the live high-resolution p90 series crossing and re-crossing the threshold as the SSM latency-mode flag flips (180 s). Hypothesis: the same legs the related open issues describe — a CloudFormation-created AWS::CloudWatch::Alarm/estate whose live publisher container never runs, so no metric data is ever published and no alarm transition occurs — leave these waits unsatisfiable.
Why: a client driving exactly this diagnosis (read the deployed p90 alarm's configuration, read the component metrics behind it, read the SSM flag that drives the workload, decompose end-to-end latency into internal versus dependency) never gets an answer: the reads either return no alarm or never show the datapoints the alarm is defined over, so no breach can be attributed and no automation keyed on the alarm transition ever fires.
Fix: the CloudFormation AWS::CloudWatch::Alarm resource handler (register the deployed alarm in the CloudWatch state DescribeAlarms reads, echoing the declared configuration), the ECS task data-plane (actually run the deployed service's container so its metric/log side effects exist), the CloudWatch metric store's PutMetricData accumulation and high-resolution (30 s) period handling, and the alarm evaluator that must drive StateValue from the published datapoints. All legs must land for this lifecycle to grade.
Traces: cloudwatch__ecs__ssm.e2e-diagnose-cloudwatch-latency-breach-from-alarm-config-lifecycle.

## Evidence
Suite: service token `cloudwatch__ecs__ssm` 2/3 (67%), 1 failed — that one check is listed with no OWNED/ALREADY FILED marker.

Expected (AWS): the lifecycle completes its six phases — stack outputs present, DescribeAlarms echoing the template's p90/30 s x 3/notBreaching/Milliseconds alarm, the ECS service at 1/1 with its container log stream, two backfills accumulating their PutMetricData samples in the overlapping window, the live series crossing the threshold on the 'degraded' SSM flag and dropping back on 'healthy', the read-only trajectory firing exactly (cloudwatch DescribeAlarms, cloudwatch GetMetricStatistics, cloudformation DescribeStacks, ecs DescribeServices, ssm GetParametersByPath, ssm GetParameter), then a clean drain and stack delete whose second destroy is a no-op.
Actual (mismatch, no assertion reached): `Error: Check timed out after 60.0s`.

The budget number is a harness/per-run value, not a requirement; the requirement is that each read the lifecycle makes answers with the state AWS would have, so the replay reaches a verdict instead of exhausting its budget. New since 20261121T160051Z-cloudwatch-ecs-ssm-both-cloudwatch-diagnose-lifecycles-stall.md: the sibling check cloudwatch__ecs__ssm.e2e-diagnose-cloudwatch-alarm-firing-lifecycle now PASSES, so the stall is specific to the latency-breach/alarm-config estate.

## Steps to Reproduce
1. Deploy the lifecycle's CloudFormation estate (ECS cluster + Fargate publisher service, SSM latency-mode and publish-dependency-metrics parameters, a backfill Lambda, an AWS::CloudWatch::Alarm on the p90 of the service's Time metric with Period=30, EvaluationPeriods=3, TreatMissingData=notBreaching, Unit=Milliseconds) and wait for CREATE_COMPLETE.
2. cloudwatch DescribeAlarms on the stack's ServiceLatencyAlarmName and compare Namespace/MetricName/ExtendedStatistic/Period/EvaluationPeriods/Threshold/ComparisonOperator/TreatMissingData/Unit with the template's declaration.
3. Poll ecs DescribeServices until runningCount == desiredCount == 1, then poll logs DescribeLogStreams on the task log group for the container's first stream.
4. Backfill ProcessFrame samples with PutMetricData over a window, poll GetMetricStatistics SampleCount until they are readable, then backfill the SAME window again and confirm the counts ACCUMULATE.
5. ssm PutParameter the latency mode to 'degraded' and poll the newest minute of the alarmed series for values above the threshold, then back to 'healthy' and poll for values below it.
6. Observed: the replay never reaches a verdict and is killed by its budget. Re-replay check cloudwatch__ecs__ssm.e2e-diagnose-cloudwatch-latency-breach-from-alarm-config-lifecycle.
