Issue-Source: trace-sweep-divergence
Issue-Trace: ecs-ecsnrt-traj-zero-capacity-provider-strategy-repair
Issue-Step: task#17
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: ecs-ecsnrt-traj-zero-capacity-provider-strategy-repair
Issue-Shape-Id: com.amazonaws.ecs#AmazonEC2ContainerServiceV20141113
Issue-Key: ecs|UpdateService|2xx->2xx|$.service.currentServiceRevisions[*]
Issue-Key: ecs|UpdateService|2xx->2xx|$.service.deployments[*]
Issue-Commit: 6cecac8f9053d28fd687b228ea6bcc464f7c87ba

# ecs: UpdateService keeps the superseded deployment and its service revision in the service record instead of retiring them

> _Note: this issue was identified against the code base at commit `6cecac8f9053d28fd687b228ea6bcc464f7c87ba`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
UpdateService

## Description
One net-new ECS wire divergence (1 cause).

Cause 1 of 1 — an UpdateService that replaces the service definition (here the repair of a zero-weight capacity-provider strategy on a service whose current deployment has no running tasks) returns a Service record that still carries the OLD deployment and the OLD service revision alongside the new PRIMARY ones (UpdateService, fixture ecs-ecsnrt-traj-zero-capacity-provider-strategy-repair, step task#17).

AWS: Smithy: UpdateService -> output member `service` -> shape `Service`; `Service.deployments` is documented as "The current state of deployments for the service" and `Service.currentServiceRevisions` as "The list of the service revisions". Smithy: `Deployment.status` documents the three states — PRIMARY "The most recent deployment of a service", ACTIVE "A service deployment that still has running tasks, but are in the process of being replaced with a new PRIMARY deployment", INACTIVE "A deployment that has been completely replaced". So when an update starts a new deployment, the superseded deployment is retained only while it still has running tasks (ACTIVE); once it has none it is completely replaced, becomes INACTIVE, and is no longer part of the service's current deployment state — AWS's Service.deployments then lists only the new PRIMARY deployment, and currentServiceRevisions lists only the revision that deployment targets. Smithy: `Deployment.rolloutState` further states a deployment "begins in an IN_PROGRESS state. When the service reaches a steady state, the deployment transitions to a COMPLETED state" — a superseded deployment that launches no new tasks is not left reporting IN_PROGRESS/STABILIZING. In the recording the response carries exactly one element in each list.

Emulator: the UpdateService response has one EXTRA element in both lists. Replay detail: `$.service.currentServiceRevisions[1]: extra (expected None, got {'arn': 'arn:aws:ecs:<region>:<account>:service-revision/<cluster>/<service>/<prior-revision-id>', 'requestedTaskCount': 0, 'runningTaskCount': 0, 'pendingTaskCount': 0})` and `$.service.deployments[1]: extra (expected None, got {'id': '<prior-deployment-id>', 'status': 'ACTIVE', 'desiredCount': 0, 'runningCount': 0, 'pendingCount': 0, 'scale': {'value': 0.0, 'unit': 'PERCENT'}, 'stabilityStatus': 'STABILIZING', 'rolloutState': 'IN_PROGRESS', 'rolloutStateReason': 'ECS deployment <prior-deployment-id> in progress.', ...})`. Status is 200 in both the recording and the emulator; only the extra list entries diverge. The retained deployment has zero desired, running and pending tasks, so it is a completely-replaced deployment that the emulator classifies ACTIVE and still reports as rolling out (IN_PROGRESS / STABILIZING) rather than retiring to INACTIVE and dropping it from the current deployment state. Its service revision is likewise retained in currentServiceRevisions with all task counts zero. Hypothesis: the update path appends the new deployment/revision to the service's lists without demoting and pruning the one it supersedes, and the superseded record's rolloutState is never advanced.

Why: the Service record is how every client decides whether an update rolled. A caller that reads `deployments` to find the rollout in flight sees two "current" deployments, one of them permanently IN_PROGRESS/STABILIZING with a zero scale, so a standard "wait until there is a single PRIMARY deployment that is COMPLETED/steady" wait never succeeds and a "is anything still rolling?" test answers yes forever. Deployment-count assertions and `deployments[0]`-style selection pick an arbitrary record, and `currentServiceRevisions` — which is meant to say which revisions are actually in use — advertises a revision running no tasks, so revision-pinning and rollback-target logic choose a dead revision.

Fix: the UpdateService handler's service-deployment/service-revision state transition — on starting a new deployment the superseded deployment must be demoted (ACTIVE only while it still has running tasks, otherwise INACTIVE) and excluded from the Service record's `deployments`, its rolloutState must not stay IN_PROGRESS, and its service revision must be removed from `currentServiceRevisions` once it carries no tasks. The Service serializer itself needs no change.

Traces: ecs-ecsnrt-traj-zero-capacity-provider-strategy-repair#task#17 (UpdateService, expected 200 / actual 200, two extra list entries).

No open issue covers this step — the replay report attributes it to none (empty owned_by, no stub_path). The closest open ECS issues are 20261204T170829Z-ecs-2-net-new-service-call-divergences-a.md (a no-change UpdateService MINTING an extra service-deployment record, i.e. a deployment that should never have been started, seen through ListServiceDeployments — here the new deployment is legitimate and the defect is that the OLD one is never retired from the Service record), 20261110T175605Z-ecs-service-deployments-never-reflect-the-circuit-breaker.md (circuit-breaker rollout outcomes) and 20261130T011647Z-ecs-service-and-task-records-render-wrong-field.md (wrong field VALUES on service/task records, not extra entries). None of them carries this replay key.

## Evidence
Replay of trace set simparity-wire-aws-v1 (149 fixtures, 1661 steps, 1601 passed, 58 mismatched, 2 errored, score 96.4%, emulator_up=true, bootstrap_signal=false) reported 24 divergence clusters; 23 are already owned by open issues or blocked by an unimplemented-operation stub, and this 1 is net-new (stub_path empty, owned_by empty).

Fixture ecs-ecsnrt-traj-zero-capacity-provider-strategy-repair, step task#17, operation UpdateService, service ecs, verdict mismatch, expected_status 200, actual_status 200:
  $.service.currentServiceRevisions[1]: extra (expected None, got {'arn': 'arn:aws:ecs:us-west-2:000000000000:service-revision/<cluster>/<service>/0000000000000000001', 'requestedTaskCount': 0, 'runningTaskCount': 0, 'pendingTaskCount': 0})
  $.service.deployments[1]: extra (expected None, got {'id': 'ecs-svc/0000000000000000001', 'status': 'ACTIVE', 'taskDefinition': 'arn:aws:ecs:us-west-2:000000000000:task-definition/<td>:1', 'desiredCount': 0, 'pendingCount': 0, 'runningCount': 0, 'failedTasks': 0, 'healthyTaskCount': 0, 'failedLaunchTaskCount': 0, 'replacedTaskCount': 0, 'totalFailedTasks': 0, 'scale': {'value': 0.0, 'unit': 'PERCENT'}, 'stabilityStatus': 'STABILIZING', 'launchType': 'EC2', 'rolloutState': 'IN_PROGRESS', 'rolloutStateReason': 'ECS deployment ecs-svc/0000000000000000001 in progress.', 'serviceConnectResources': [], 'volumeConfigurations': [], 'vpcLatticeConfigurations': []})

Expected: service.deployments has exactly one element (the new PRIMARY deployment) and service.currentServiceRevisions exactly one element (the revision that deployment targets). Actual: two elements in each list, the extra pair being the superseded deployment/revision with all task counts zero, classified ACTIVE and still reporting rolloutState IN_PROGRESS with stabilityStatus STABILIZING.

Model grounding (Smithy com.amazonaws.ecs, UpdateService): output member `service` -> `Service`; Service.deployments doc "The current state of deployments for the service"; Service.currentServiceRevisions doc "The list of the service revisions"; Deployment.status doc PRIMARY = most recent deployment, ACTIVE = "still has running tasks, but are in the process of being replaced with a new PRIMARY deployment", INACTIVE = "A deployment that has been completely replaced"; Deployment.rolloutState doc IN_PROGRESS -> COMPLETED on steady state. The ARNs, deployment ids, revision ids, account, region and timestamps above are this recording's values, not requirements — the requirement is that a superseded, task-less deployment and its revision are not part of the service's current deployment state.

## Steps to Reproduce
1. CreateCluster and RegisterTaskDefinition (EC2 launch type).
2. CreateService on that cluster with a capacity-provider strategy whose weight/base yields zero capacity, so the initial deployment is created but places no tasks (desiredCount 0, no running or pending tasks).
3. Call UpdateService to repair the service definition (supply a valid capacity-provider strategy), which starts a new deployment and a new service revision.
4. Read the UpdateService response's `service.deployments` and `service.currentServiceRevisions`.
5. AWS returns exactly one deployment (the new PRIMARY) and exactly one current service revision: the superseded deployment had no running tasks, so it is completely replaced (INACTIVE) and is not part of the service's current deployment state.
6. The emulator returns two entries in each list — the superseded deployment is still reported with status ACTIVE, zero desired/running/pending counts, scale 0 PERCENT, stabilityStatus STABILIZING and rolloutState IN_PROGRESS, and its revision is still in currentServiceRevisions with zero task counts.

Replay the whole corpus to confirm ecs-ecsnrt-traj-zero-capacity-provider-strategy-repair#task#17 passes afterwards.
