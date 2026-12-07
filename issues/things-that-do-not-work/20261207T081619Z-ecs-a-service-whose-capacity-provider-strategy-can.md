Issue-Source: trace-sweep-divergence
Issue-Trace: ecs-ecsnrt-traj-zero-capacity-provider-strategy-repair
Issue-Step: task#16
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: ecs-ecsnrt-traj-zero-capacity-provider-strategy-repair
Issue-Shape-Id: com.amazonaws.ecs#AmazonEC2ContainerServiceV20141113
Issue-Key: ecs|DescribeServices|2xx->2xx|$
Issue-Key: ecs|DescribeServices|2xx->2xx|$.services[*].currentServiceRevisions[*]
Issue-Key: ecs|DescribeServices|2xx->2xx|$.services[*].deployments
Issue-Related: 20261110T175605Z-ecs-service-deployments-never-reflect-the-circuit-breaker.md
Issue-Commit: 1d325755acd9d8bf489e265f2dcfc84ab07a574a

# ecs: a service whose capacity-provider strategy can place no tasks never records failed task launches, so a DescribeServices wait never settles

> _Note: this issue was identified against the code base at commit `1d325755acd9d8bf489e265f2dcfc84ab07a574a`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeServices

## Description
One net-new ECS wire divergence (1 cause).

Cause 1 of 1 — DescribeServices on a service whose capacityProviderStrategy resolves to a capacity provider with no usable capacity never reports a failing deployment: the deployment's failure counters stay at zero and the polled DescribeServices predicate is never satisfied, so the step is cut off at the replay harness's 180 s poll cap (DescribeServices, fixture ecs-ecsnrt-traj-zero-capacity-provider-strategy-repair, step task#16).

AWS: Smithy (com.amazonaws.ecs) DescribeServices -> output member `services` -> `Service`; `Service.deployments` -> `Deployment`. `Deployment.failedTasks` is documented as "The number of consecutively failed tasks in the deployment. A task is considered a failure if the service scheduler can't launch the task, the task doesn't transition to a RUNNING state, or if it fails any of its defined health checks and is stopped" — a deployment whose strategy cannot place tasks is exactly the "service scheduler can't launch the task" case, so failedTasks counts up while the deployment keeps its requested `desiredCount` and a `runningCount` of 0. `Deployment.rolloutState` is documented as beginning IN_PROGRESS and transitioning to COMPLETED only "When the service reaches a steady state" (and to FAILED only when the circuit breaker is turned on), so an unplaceable deployment stays IN_PROGRESS with its rolloutStateReason describing the in-progress rollout, and the service does not report itself steady. The recording's additional deployment fields (`failedLaunchTaskCount`, `totalFailedTasks`, `healthyTaskCount`, `replacedTaskCount`, `scale`, `stabilityStatus`) are not in this checkout's Smithy model — recorded behavior only: the recording shows the deployment with desiredCount 1, runningCount 0, pendingCount 0, failedTasks / failedLaunchTaskCount / totalFailedTasks all greater than zero and equal to the number of launch attempts, stabilityStatus STABILIZING and rolloutState IN_PROGRESS, i.e. a deployment that is visibly retrying and visibly failing. Both the recording and the emulator answer HTTP 200; there is no error code or message involved in this cause.

Emulator: the DescribeServices response never takes that shape, so the harness reports `$: poll capped at 180s` for the whole document — the predicate is still unsatisfied when the budget runs out. The emulator's deployment for this service carries no failed-launch accounting at all (failedTasks, failedLaunchTaskCount and totalFailedTasks remain 0) and does not reflect a deployment that is trying and failing to place tasks against a zero-capacity capacity provider; the same step additionally reports `$.services[0].deployments[1]` and `$.services[0].currentServiceRevisions[1]` as extra entries. Hypothesis: the service scheduler treats a capacity-provider strategy that yields no placement target as "nothing to do" rather than as a failed launch attempt, so no attempt is ever counted and the deployment never becomes observably unhealthy.

Why: a client relying on AWS's behavior cannot see that its service is broken. Every standard wait — the AWS CLI's `ecs wait services-stable`, a deployment-watch loop, a CI gate that aborts when `failedTasks` crosses a threshold, or a circuit-breaker/rollback decision that keys off the failure counters — reads the deployment's failure counts and rollout state to decide whether a rollout is failing. Against this emulator those counters never move, so a misconfigured capacity-provider strategy looks indistinguishable from an idle, healthy service: the client waits until its own timeout with no diagnosis, never triggers rollback, and a scenario that depends on observing the failure (as this fixture does, before repairing the strategy with UpdateService) cannot proceed at all.

Fix: the ECS service scheduler's deployment state — the placement path that resolves a service's `capacityProviderStrategy` to a target and records the outcome of each launch attempt on the service's `Deployment` record. An attempt that cannot be placed must be counted as a failed task launch (incrementing the deployment's consecutive-failure counters), the deployment must retain its requested desiredCount with runningCount 0, and its rolloutState must remain IN_PROGRESS rather than settling or reporting steady state. The DescribeServices serializer itself needs no change.

Traces: ecs-ecsnrt-traj-zero-capacity-provider-strategy-repair#task#16 (DescribeServices, expected 200 / actual 200, `$: poll capped at 180s`).

No open issue covers this step — the replay report attributes it to none (empty owned_by, empty stub_path). The closest open ECS issues are 20261206T152951Z-ecs-updateservice-keeps-the-superseded-deployment-and-its.md, which owns the NEXT step of this same fixture (task#17) and covers only the superseded deployment/revision being retained by UpdateService — that same retained-entry symptom is why task#16 also lists extra `deployments[1]`/`currentServiceRevisions[1]`, but the cause filed here is the absent failed-launch accounting that keeps the DescribeServices wait from ever settling; 20261110T175605Z-ecs-service-deployments-never-reflect-the-circuit-breaker.md (rollout outcome/rollback after a FAILED deployment, not the failure counters of a deployment that cannot place at all); and 20261130T011647Z-ecs-service-and-task-records-render-wrong-field.md (wrong field values on otherwise-settled service/task records). None of them carries this replay key.

## Evidence
Replay of trace set simparity-wire-aws-v1 (149 fixtures, 1661 steps, 1620 passed, 40 mismatched, 1 errored, 0 blocked, score 97.5%, emulator_up=true, bootstrap_signal=false) reported 21 divergence clusters; 20 are already owned by open issues, and this 1 is net-new (stub_path empty, owned_by empty).

Fixture ecs-ecsnrt-traj-zero-capacity-provider-strategy-repair, step task#16, operation DescribeServices, service ecs, verdict mismatch, expected_status 200, actual_status 200, divergence keys $, $.services[0].currentServiceRevisions[1], $.services[0].deployments, $.services[0].deployments[1]:
  $: poll capped at 180s

Expected (recorded): the service's single deployment reports a deployment that is actively failing to place tasks — desiredCount 1, runningCount 0, pendingCount 0, failedTasks / failedLaunchTaskCount / totalFailedTasks all > 0 (2 in this recording), healthyTaskCount 0, stabilityStatus STABILIZING, rolloutState IN_PROGRESS with an in-progress rolloutStateReason, carrying the service's capacityProviderStrategy; exactly one entry in `deployments` and one in `currentServiceRevisions`.

Actual: the emulator's DescribeServices response never satisfies the poll predicate within 180 s — the deployment's failure counters stay at 0, so the failing-deployment state is never observable; the response also carries a second `deployments` entry and a second `currentServiceRevisions` entry (the superseded, task-less deployment/revision, whose retention is owned by 20261206T152951Z-ecs-updateservice-keeps-the-superseded-deployment-and-its.md).

Model grounding (Smithy com.amazonaws.ecs): DescribeServices output member `services` -> `Service`; Service.deployments -> Deployment; Deployment.failedTasks doc "The number of consecutively failed tasks in the deployment. A task is considered a failure if the service scheduler can't launch the task, the task doesn't transition to a RUNNING state, or if it fails any of its defined health checks and is stopped"; Deployment.rolloutState doc "When a service deployment is started, it begins in an IN_PROGRESS state. When the service reaches a steady state, the deployment transitions to a COMPLETED state. If the service fails to reach a steady state and circuit breaker is turned on, the deployment transitions to a FAILED state."; Deployment.desiredCount/runningCount/pendingCount docs. The counters `failedLaunchTaskCount`, `totalFailedTasks`, `healthyTaskCount`, `replacedTaskCount`, `scale` and `stabilityStatus` are not modeled in this checkout — recorded behavior only.

The account, region, cluster/service/task-definition names, ARNs, deployment and revision ids, timestamps and the specific failure count (2) above are this recording's values, not requirements. The requirement is that a deployment whose capacity-provider strategy cannot place tasks accumulates consecutive launch failures, keeps its requested desiredCount with zero running tasks, and stays IN_PROGRESS instead of looking idle.

## Steps to Reproduce
1. CreateCluster, and create a capacity provider for it whose backing capacity cannot run tasks (no container instances available to it).
2. RegisterTaskDefinition (EC2 launch type).
3. CreateService on that cluster with desiredCount 1 and a capacityProviderStrategy naming that capacity provider, so the deployment is started but no task can ever be placed.
4. Poll DescribeServices for that service and read services[0].deployments[0].
5. AWS shows the deployment trying and failing: desiredCount 1, runningCount 0, pendingCount 0, the consecutive-failure counters (failedTasks, and in the recorded shape failedLaunchTaskCount / totalFailedTasks) rising above zero, stabilityStatus STABILIZING and rolloutState IN_PROGRESS — the failure is observable within seconds.
6. The emulator's deployment keeps all failure counters at 0 and never reports a failing rollout, so the poll never observes the failing-deployment state and the step is cut off at the 180 s poll cap. The response additionally carries a second deployments entry and a second currentServiceRevisions entry (the superseded task-less deployment/revision).

Replay the whole corpus to confirm ecs-ecsnrt-traj-zero-capacity-provider-strategy-repair#task#16 passes afterwards.
