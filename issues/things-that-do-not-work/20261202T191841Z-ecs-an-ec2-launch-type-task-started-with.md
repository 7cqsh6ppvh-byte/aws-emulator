Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ecs.deep-ecs-2-ec2place-bridge-dynamic-host-port-serves-sibling-and-fixed-port-collision-rejected
Issue-Shape-Id: com.amazonaws.ecs#AmazonEC2ContainerServiceV20141113
Issue-Key: ecs.deep-ecs-2-ec2place-bridge-dynamic-host-port-serves-sibling-and-fixed-port-collision-rejected|_poll_until#29|TimeoutError|raise TimeoutError(f"{description}: the run budget ended first; not graded")
Issue-Commit: b9829c8f19a1be6eea8e72f987daf2d6c7a512ec

# ecs: an EC2 launch-type task started with StartTask never settles to STOPPED, so the bridge dynamic-host-port / fixed-hostPort collision contract is never reached

> _Note: this issue was identified against the code base at commit `b9829c8f19a1be6eea8e72f987daf2d6c7a512ec`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StartTask

## Description
One net-new root cause, grounded in the single failing check listed under `### ecs` that is marked neither ALREADY FILED nor OWNED (ecs.deep-ecs-2-ec2place-bridge-dynamic-host-port-serves-sibling-and-fixed-port-collision-rejected). Related OPEN issues that do NOT carry this check's replay key and therefore do not cover it, but which a fixer should dedupe against: 20261129T011524Z-ecs-2-net-new-causes-stoptask-reports-a.md (clock-owed task/deployment transitions never settle), 20261120T145635Z-ec2-ecs-logs-a-fargate-task-run-with-pidmode-task-never.md (a Fargate task run with pidMode=task never reaches lastStatus STOPPED), 20261122T113224Z-ec2-ecr-ecs-the-unpushed-ecr-tag-fargate.md and 20261105T143800Z-ecs-2-net-new-causes-containers-never-execute.md. All of those are about other launch paths/checks; this one is the EC2 launch type + bridge network mode placement path.

Cause 1 of 1: a task placed on a registered container instance with StartTask (EC2 launch type, bridge network mode, a short-lived essential container) never reaches lastStatus STOPPED. DescribeTasks keeps answering a non-STOPPED lastStatus for the task for the whole remaining run budget, so the task is never terminal and nothing downstream of it can be asserted.

AWS: Smithy: ecs StartTask returns `tasks` (Tasks) and `failures` (Failures) and DescribeTasks is @readonly, returning Tasks whose `lastStatus`/`desiredStatus` carry the task's lifecycle. A task whose essential container runs to completion is moved by ECS through PENDING -> RUNNING -> DEPROVISIONING -> STOPPED, and once STOPPED DescribeTasks reports a terminal `lastStatus` of STOPPED together with the container's `exitCode` and `stoppedReason`/`stopCode`; the container's host/container port assignment is visible in `containers[].networkBindings` (Smithy: NetworkBinding documents "After a task reaches the RUNNING status, manual and automatic host and container port assignments are visible in the networkBindings section of DescribeTasks API responses"). For the port-collision leg AWS does not place a task that asks for a hostPort already held on the chosen instance: RunTask returns an EMPTY `tasks` list and one `failures` entry whose `arn` is that container instance's ARN and whose `reason` is the fixed string `RESOURCE:PORTS` (Smithy: Failure.reason, "API failure reasons" in the ECS Developer Guide), with no task created under the request's `startedBy`. The fixed text of that failure is the reason token `RESOURCE:PORTS`; the only variable part is the container-instance ARN in `arn`.

Emulator: the check dies with `TimeoutError: tasks ['arn:aws:ecs:<region>:<account>:task/<cluster>/<task-id>'] to reach STOPPED: the run budget ended first; not graded`, raised from _wait_tasks/_poll_until after StartTask returned exactly one task ARN with no failures. The started client container (a busybox/python one-shot HTTP GET that exits within seconds on AWS) is never settled: DescribeTasks never reports lastStatus STOPPED for it, so neither its `exitCode` nor its log output is ever produced, and the replay never reaches the fixed-hostPort RESOURCE:PORTS collision assertions or the positive control on the other host at all.

Why: a client that launches a one-shot EC2-launch-type task and waits for it to finish — the normal batch/one-shot ECS pattern — waits forever: the task is never terminal, `exitCode` is never populated, and the task keeps counting against the container instance's remaining CPU/memory/ports, so subsequent placement decisions on that instance are made against capacity that AWS would have released. Placement refusals keyed on held host ports (RESOURCE:PORTS) are consequently unobservable too.

Fix: the ECS task data plane / task lifecycle driver that owns task state transitions for the EC2 launch type (the component that must actually execute the container and then advance lastStatus to STOPPED with exitCode, stopCode and stoppedReason), the StartTask handler's placement bookkeeping on the named container instance, and the bridge-network-mode host-port accounting those transitions release — plus the RunTask placement check that must answer an already-held fixed hostPort with an empty `tasks` list and a `failures` entry of reason `RESOURCE:PORTS`.

Traces: ecs.deep-ecs-2-ec2place-bridge-dynamic-host-port-serves-sibling-and-fixed-port-collision-rejected.

## Evidence
Suite: service token `ecs` 476/528 (90%), 52 failed; 51 of those are marked OWNED or ALREADY FILED, this one is unmarked.

Expected (AWS): StartTask on a registered container instance places one task; the task runs its essential container and DescribeTasks then reports lastStatus `STOPPED` with containers[0].exitCode 0 and the container's networkBindings for the bridge mapping; a later RunTask asking for a fixed hostPort already held on the same instance returns tasks=[] plus failures=[{arn: <that container instance ARN>, reason: "RESOURCE:PORTS"}] and creates no task under the request's startedBy, while the identical task placed on the other instance reaches RUNNING with hostPort bound to the requested fixed port.

Actual (error, replay exhausted): `File "check_ecs_deep_ecs_2_ec2place_bridge_dynamic_host_port_serves_sibling_and_fixed_port_collision_rejected.py", line 356, in _wait_tasks` -> `line 328, in _poll_until` -> `TimeoutError: tasks ['arn:aws:ecs:us-west-2:000000000000:task/sim2real-behav-ecs-cluster-ccfb66e6c7dd/00000000000000000000000000000002'] to reach STOPPED: the run budget ended first; not graded`. The region, account, cluster suffix and task id in that ARN are per-run values and are not part of the requirement; the requirement is that the task reaches a terminal STOPPED lastStatus once its essential container exits.

## Steps to Reproduce
1. Create an ECS cluster and register two EC2 container instances in it.
2. RegisterTaskDefinition for a bridge-network-mode task whose single essential container publishes {containerPort: 8080, hostPort: 0} and serves a fixed marker body; RunTask it with launchType=EC2 on one instance and wait for RUNNING, then read containers[0].networkBindings for the dynamically assigned hostPort.
3. RegisterTaskDefinition for a one-shot client container (fetches the marker over the dynamic host port of the other instance and exits) and StartTask it with containerInstances=[<the other instance ARN>].
4. Poll DescribeTasks for that task until lastStatus == "STOPPED". Observed: lastStatus never becomes STOPPED and the poll exhausts the run budget; expected: STOPPED with containers[0].exitCode populated.
5. (Blocked by step 4, never reached) RunTask a task declaring a FIXED hostPort 8090 pinned with placementConstraints memberOf ec2InstanceId == <instance already holding 8090>; expect tasks=[] and failures=[{arn: <that container instance ARN>, reason: "RESOURCE:PORTS"}], no task under the request's startedBy, and the identical task on the other instance reaching RUNNING with hostPort 8090.
6. Re-replay check ecs.deep-ecs-2-ec2place-bridge-dynamic-host-port-serves-sibling-and-fixed-port-collision-rejected.
