Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudwatch__ecs__logs.container-insights-publishes-cluster-metrics-and-performance-logs
Issue-Key: cloudwatch__ecs__logs.container-insights-publishes-cluster-metrics-and-performance-logs|run#14|AssertionError|assert baseline == [], f"metrics already exist for a brand-new cluster: {baseline}"
Issue-Commit: f3684add7d6e03828fe43c1a604779fba5b6d12a

# cloudwatch: ListMetrics reports a full ECS/ContainerInsights metric set for a brand-new cluster that has published no telemetry

> _Note: this issue was identified against the code base at commit `f3684add7d6e03828fe43c1a604779fba5b6d12a`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListMetrics

## Description
1 net-new root cause, grounded in the one surviving failing check of this service group (2/3, 67% this run). The check is marked neither ALREADY FILED nor OWNED.

Cause 1 of 1: CloudWatch ListMetrics answers with a pre-seeded ECS/ContainerInsights metric list for an ECS cluster that was just created and has never run a task, so there is no way to distinguish "Container Insights is on but nothing has reported yet" from "Container Insights has published telemetry".
Failing check ids for this cause: cloudwatch__ecs__logs.container-insights-publishes-cluster-metrics-and-performance-logs.

AWS: Smithy (com.amazonaws.monitoring) ListMetrics — input Namespace, Dimensions (DimensionFilter list), output Metrics (list of Metric{Namespace, MetricName, Dimensions}); no modelled error for this case, the call is a 200. AWS documents ListMetrics as listing "the specified metrics" and that it "returns up to 500 results" of metrics for which data points have actually been published (CloudWatch retains and lists a metric only once a datum for it exists, and drops it after two weeks without new data). Container Insights for ECS is a publisher: the ECS telemetry agent emits ECS/ContainerInsights metrics only once there is something to sample — cluster-level TaskCount/ServiceCount/ContainerInstanceCount from the ClusterTelemetry stream and the per-task metrics (CpuUtilized, CpuReserved, MemoryUtilized, MemoryReserved, EphemeralStorageUtilized, EphemeralStorageReserved, NetworkRxBytes, NetworkTxBytes, StorageReadBytes, StorageWriteBytes) under ClusterName and ClusterName+TaskDefinitionFamily. Immediately after CreateCluster with the setting containerInsights=enabled, and before any RunTask, ListMetrics(Namespace="ECS/ContainerInsights", Dimensions=[{Name:"ClusterName",Value:<cluster>}]) therefore answers 200 with Metrics = [] — the cluster has published nothing. Recorded behavior confirms this: the check asserts the baseline list is empty at that point and only then starts a task.

Emulator: the same ListMetrics call, issued right after the cluster is created and before any task definition is registered or any task is run, answers 200 with a fabricated set of eight Metric entries in namespace ECS/ContainerInsights, each carrying the single dimension ClusterName=<the new cluster>: ContainerInstanceCount, MemoryUtilized, NetworkRxBytes, NetworkTxBytes, ServiceCount, StorageReadBytes, StorageWriteBytes, TaskCount. The names and dimension set are an emulator invention in two further ways: the list mixes per-task metrics (MemoryUtilized, NetworkRxBytes, NetworkTxBytes, StorageReadBytes, StorageWriteBytes) into the ClusterName-only dimension set where AWS publishes them under ClusterName and ClusterName+TaskDefinitionFamily, and it omits the rest of the per-task set (CpuUtilized, CpuReserved, MemoryReserved, EphemeralStorageUtilized, EphemeralStorageReserved) entirely. The check aborts at the baseline assertion (AssertionError: "metrics already exist for a brand-new cluster: [...]"), so none of the later reservation/unit/dimension-set assertions nor the /aws/ecs/containerinsights/<cluster>/performance log-group assertions are reached. Only the cluster name in the recorded list is a per-run value; the eight metric names and the ClusterName-only dimension set are the emulator's fixed fabrication.

Why: a client that uses ListMetrics to discover what Container Insights is actually reporting — a dashboard builder, an alarm provisioner, or any readiness probe that waits for the metric set to appear — is told the metrics exist before the publisher has emitted anything. It will create alarms and widgets over metrics that have no datapoints (GetMetricStatistics/GetMetricData return empty for them), and it can never use the presence of a metric as the signal that telemetry has started. Conversely, code that waits for the *complete* documented metric set never converges, because the fabricated list is permanently missing CpuUtilized/CpuReserved/MemoryReserved/EphemeralStorage* and never grows the ClusterName+TaskDefinitionFamily dimension set.

Fix: the CloudWatch metric store behind the ListMetrics handler must only list metrics that were actually published (i.e. metric identities created by a PutMetricData or by the emulator's own Container Insights publisher), not pre-register a namespace's metric catalogue when an ECS cluster is created; and the ECS Container Insights publisher that feeds it must emit the documented metric names under the documented dimension sets (cluster metrics under ClusterName, task metrics under both ClusterName and ClusterName+TaskDefinitionFamily) once a task is running, rather than seeding a flat ClusterName-only list up front.

Traces: cloudwatch__ecs__logs.container-insights-publishes-cluster-metrics-and-performance-logs (fails at the baseline ListMetrics assertion, line 76 of the check). Related open issues do NOT cover this: 20261123T014745Z-cloudwatch-ecs-logs-container-insights-inherited-from-the-account-default-publishes.md and 20261123T054448Z-cloudwatch-ecs-logs-a-container-insights-cluster-s.md are about telemetry/stdout never being delivered, i.e. the opposite symptom, and neither carries this check's replay key (this run does not mark this check OWNED).

## Evidence
Suite run (1073/1450 passed, 74.0%): service cloudwatch__ecs__logs scored 2/3 (67%), 1 failed, and that failure is marked neither ALREADY FILED nor OWNED.

[mismatch] cloudwatch__ecs__logs.container-insights-publishes-cluster-metrics-and-performance-logs
  File "check_cloudwatch__ecs__logs_container_insights_publishes_cluster_metrics_and_performance_logs.py", line 76, in run
    assert baseline == [], f"metrics already exist for a brand-new cluster: {baseline}"
  AssertionError: metrics already exist for a brand-new cluster: [{'Namespace': 'ECS/ContainerInsights', 'MetricName': 'ContainerInstanceCount', 'Dimensions': [{'Name': 'ClusterName', 'Value': 'sim2real-xsvc-ecs-cluster-77b509a57ed2'}]}, {'Namespace': 'ECS/ContainerInsights', 'MetricName': 'MemoryUtilized', ...}, {'MetricName': 'NetworkRxBytes', ...}, {'MetricName': 'NetworkTxBytes', ...}, {'MetricName': 'ServiceCount', ...}, {'MetricName': 'StorageReadBytes', ...}, {'MetricName': 'StorageWriteBytes', ...}, {'MetricName': 'TaskCount', ...}]

The failing call sequence, as the check makes it:
  ecs:CreateCluster(settings=[{name:'containerInsights', value:'enabled'}])
  ecs:DescribeClusters(include=['SETTINGS'])  -> containerInsights == 'enabled' (passes)
  cloudwatch:ListMetrics(Namespace='ECS/ContainerInsights', Dimensions=[{Name:'ClusterName', Value:<cluster>}])

Expected (AWS): HTTP 200 with Metrics = [] — the brand-new cluster has run no task and the Container Insights publisher has emitted no datapoint, so CloudWatch holds no metric identity in that namespace for that dimension.

Actual (emulator): HTTP 200 with eight Metric entries in ECS/ContainerInsights, each with the single dimension ClusterName=<cluster>: ContainerInstanceCount, MemoryUtilized, NetworkRxBytes, NetworkTxBytes, ServiceCount, StorageReadBytes, StorageWriteBytes, TaskCount.

What is fixed text and what is per-run: the eight metric names and the ClusterName-only dimension set are the emulator's fixed fabrication and are the divergence. The cluster name ('sim2real-xsvc-ecs-cluster-77b509a57ed2') is a per-run value taken from the CreateCluster request and is not part of the requirement. No HTTP error or error code is involved on either side — both answers are 200; the divergence is the body.

## Steps to Reproduce
1. Point an AWS client at the emulator.
2. ecs:CreateCluster with clusterName=<any new name> and settings=[{name:'containerInsights', value:'enabled'}].
3. ecs:DescribeClusters(clusters=[<cluster>], include=['SETTINGS']) and confirm containerInsights == 'enabled'.
4. WITHOUT registering a task definition or calling RunTask, call cloudwatch:ListMetrics(Namespace='ECS/ContainerInsights', Dimensions=[{Name:'ClusterName', Value:<cluster>}]).
   -> AWS: 200, Metrics = [] (nothing has been published for this cluster yet).
   -> Emulator: 200 with eight ECS/ContainerInsights metrics (ContainerInstanceCount, MemoryUtilized, NetworkRxBytes, NetworkTxBytes, ServiceCount, StorageReadBytes, StorageWriteBytes, TaskCount), each dimensioned on ClusterName alone.
5. Confirm the metrics are fabricated rather than published: call cloudwatch:GetMetricStatistics for any of those names over a window covering the cluster's creation — there are no datapoints behind the listed identities.
6. Re-replay check cloudwatch__ecs__logs.container-insights-publishes-cluster-metrics-and-performance-logs to confirm the fix; it asserts the empty baseline before it runs any task, and then asserts the full documented metric set and both dimension sets after the task is RUNNING.
