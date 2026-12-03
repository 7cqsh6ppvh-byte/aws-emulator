Issue-Severity: HIGH
Issue-Commit: 1aa0f142fcc01b0e354e6520426c02d260d3074c

# ecs__efs__logs: the shared-EFS Fargate scenario never converges — the EFS-backed task lifecycle stalls and the check is cut at the 60s cap, so cross-task EFS sharing and the readOnly-mount EROFS refusal are never exercised

> _Note: this issue was identified against the code base at commit `1aa0f142fcc01b0e354e6520426c02d260d3074c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
RunTask

## Description
One net-new root cause, grounded in 1 failing check the suite report lists under `### ecs__efs__logs`, marked neither "ALREADY FILED" nor "OWNED by" any open issue.

Related open issues, none of which owns this check: 20261023T153329Z-efs-lambda-the-shared-efs-mount-check-never.md is the same symptom for efs__lambda (a different service and a different check id), and 20261123T134708Z-efs-2-net-new-causes-the-two-node.md covers EFS mounted from EC2 nodes. Neither carries this check's replay key, so closing either leaves this ECS-on-Fargate EFS path unrun.

Cause 1 of 1: an EFS volume attached to Fargate tasks through an access point never becomes a working shared filesystem inside the tasks — the lifecycle the check polls (mount target, task run-to-completion, awslogs delivery, EFS metering) never converges, so none of the data-plane claims is ever reached.

  AWS: with an EFS file system, a mount target in the task's subnet and an access point, a task definition carrying `volumes[0].efsVolumeConfiguration` = {fileSystemId, transitEncryption: "ENABLED", authorizationConfig: {accessPointId}} and a `mountPoints` entry at /mnt/shared, `RunTask` with `launchType: FARGATE` and an `awsvpcConfiguration` places the task, mounts EFS and runs the container; `DescribeTasks` reports the container's `exitCode: 0` and the task's `stoppedAt`/`startedAt`, each task gets its OWN awsvpc ENI attachment, and the container's stdout is delivered to the configured CloudWatch Logs group. The filesystem is genuinely shared and persistent across task boundaries: a task B started AFTER task A has STOPPED reads back exactly the bytes A wrote (A's marker line), and an append by B is visible to later tasks. A mount point declared `readOnly: true` still READS the current content but refuses a write with the kernel's own EROFS text — busybox sh reports `Read-only file system` on stderr — and that refused write leaves NO trace: a later read/write task sees exactly A's line plus B's appended line and no extra byte. EFS's own metering then reports `DescribeFileSystems` `SizeInBytes.Value > 0`, `DescribeAccessPoints(FileSystemId=<fs>)` lists exactly the one access point created, and `DescribeTaskDefinition` echoes back `volumes[0].efsVolumeConfiguration.authorizationConfig.accessPointId` = the access point and `transitEncryption: "ENABLED"`. Smithy (com.amazonaws.ecs#AmazonEC2ContainerServiceV20141113): `RunTask` -> {tasks, failures}; `DescribeTasks` input {cluster, tasks (required), include} -> {tasks, failures}. The models state the shapes; the per-stage timings and the kernel's EROFS wording are recorded behavior only — in the recording every stage converges inside the check's generous per-stage budgets (mount target available <= 600s, per-task placement+pull+mount+run <= 900s, awslogs delivery <= 420s, EFS metering <= 600s).

  Emulator: the scenario never completes. The check is cut by the harness with `Error: Check timed out after 60.0s`, before any of its data-plane assertions can be graded — no stage of the chain (create file system -> mount target available -> access point -> register the two task definitions -> run task A to exit 0 with its log lines -> run B -> run readOnly C -> run D) is observed to converge, and neither an error nor a success is produced for the stage that stalls. The emulator is therefore never asked for cross-task EFS sharing, for the readOnly refusal, or for the EFS metering and task-definition echo at the end.

  Why: a client cannot use EFS-backed ECS storage against the emulator for what it exists for. Durable state handed from one task to the next is invisible — a workload that writes in one task and reads in the next can neither be proved to work nor shown to fail — and the read-only mount's protection is unverifiable, so an over-permissive runtime that silently ACCEPTS a write through a `readOnly: true` mount (the exact divergence this check's C arm exists to catch) would go undetected. A client waiting for the EFS-mounting task to reach a terminal state waits indefinitely instead of receiving either the completed task or a placement/mount failure.

  Fix: the ECS task data plane that materialises an `efsVolumeConfiguration` mount inside a Fargate task (the volume/mountPoint handling in the task-launch path, including the `readOnly` flag reaching the mount as read-only so the kernel produces EROFS), the task lifecycle state that must reach a terminal `exitCode`/`stoppedAt` so `describe_tasks` can report it, the awslogs delivery path that carries the container's stdout to the configured log group, and the EFS crate's mount-target readiness and `SizeInBytes` metering that `describe_file_systems` serves; plus the `register_task_definition`/`describe_task_definition` round-trip of `efsVolumeConfiguration.authorizationConfig.accessPointId` and `transitEncryption`.

  Traces: ecs__efs__logs.ecs-efs-volume-shared-across-two-fargate-tasks-and-readonly-mount-write-denied.

## Evidence
Expected (recorded AWS):
  1. `efs create-file-system`, `efs create-mount-target --file-system-id <fs> --subnet-id <s> --security-groups <sg>` polled to `LifeCycleState: available`, `efs create-access-point --file-system-id <fs>`.
  2. Two task definitions, identical except `containerDefinitions[0].mountPoints[0].readOnly` (false / true), each with `volumes[0].efsVolumeConfiguration` = {fileSystemId: <fs>, transitEncryption: "ENABLED", authorizationConfig: {accessPointId: <ap>}} and an awslogs log configuration.
  3. Task A (rw) runs `echo "$MARKER" > /mnt/shared/payload` and prints `A-SIZE=<len(marker)+1>`, `A-MODE=-rw...`, `A-DONE`; `describe-tasks` -> container `exitCode: 0`.
  4. Task B (rw), started only after A reached STOPPED (`A.stoppedAt < B.startedAt`), prints `B-SAW=<marker>` — A's exact bytes — appends `B-APPEND`, exits 0; A and B are distinct tasks with DIFFERENT awsvpc ENIs.
  5. Task C (readOnly mount) prints `C-READ=<marker>|B-APPEND|`, and its append FAILS with the kernel text `Read-only file system` on stderr (`C-DENIED-ERR=...`); `C-WROTE` must NOT appear; the task itself still exits 0.
  6. Task D (rw) prints `D-CONTENT=<marker>|B-APPEND|` — the refused write left no trace.
  7. `efs describe-file-systems --file-system-id <fs>` -> `SizeInBytes.Value > 0`; `efs describe-access-points --file-system-id <fs>` lists exactly `[<ap>]`; `ecs describe-task-definition` echoes `authorizationConfig.accessPointId = <ap>` and `transitEncryption: "ENABLED"`; every created resource tears down with no leaks.

Actual (emulator):
  Error: Check timed out after 60.0s   (ecs__efs__logs.ecs-efs-volume-shared-across-two-fargate-tasks-and-readonly-mount-write-denied)
The check is killed inside its EFS/Fargate lifecycle, so NONE of the assertions above is evaluated. The ones sitting past the stall, verbatim from the body:
  `assert _container(a_task)["exitCode"] == 0` (writing task must exit 0)
  `assert f"A-SIZE={len(marker) + 1}" in a_log` and `any(line.startswith("A-MODE=-rw") for line in a_log)`
  `assert f"B-SAW={marker}" in b_log` — "task B must read back task A's EXACT bytes from the shared filesystem -- this is the whole claim, and a per-task local mount fails here"
  `assert a_task["stoppedAt"] < b_task["startedAt"]` and `assert _eni(a_task) != _eni(b_task) and _eni(a_task) and _eni(b_task)`
  `assert read_line == f"C-READ={marker}|B-APPEND|"`; `assert denied is not None`; `assert any("Read-only file system" in line for line in c_log)`; `assert not any("C-WROTE" in line for line in c_log)`
  `assert content == f"D-CONTENT={marker}|B-APPEND|"`
  `assert described["SizeInBytes"]["Value"] > 0`; `assert [a["AccessPointId"] for a in aps] == [ap_id]`; `assert vol["efsVolumeConfiguration"]["authorizationConfig"]["accessPointId"] == ap_id`; `assert vol["efsVolumeConfiguration"]["transitEncryption"] == "ENABLED"`

(The per-run marker string, cluster/log-group/role/file-system/access-point names and ids, ENI ids, task ARNs and timestamps are per-run values and are not part of the requirement. The requirement is that the bytes one task writes are read back verbatim by a later, distinct task; that a `readOnly: true` mount reads but refuses the write with the kernel's `Read-only file system` (EROFS) text and leaves the content byte-identical; and that EFS metering, the access-point listing and the task-definition echo report as above. `Read-only file system` is fixed kernel text; the marker and the file content are values from the request.)

## Steps to Reproduce
1. `ecs create-cluster --cluster-name <c>`; `iam create-service-linked-role --aws-service-name ecs.amazonaws.com`; `logs create-log-group --log-group-name <lg>`.
2. `efs create-file-system`; `efs create-mount-target --file-system-id <fs> --subnet-id <subnet> --security-groups <sg>` and poll `efs describe-mount-targets` to `LifeCycleState: available`; `efs create-access-point --file-system-id <fs>`.
3. Create a task role allowing `elasticfilesystem:ClientMount`/`ClientWrite` on the file-system ARN conditioned on `elasticfilesystem:AccessPointArn`, and an execution role allowing the ECR pull + `logs:CreateLogStream`/`logs:PutLogEvents`.
4. `ecs register-task-definition` twice (Fargate, awsvpc, awslogs to <lg>) with `volumes=[{name:shared, efsVolumeConfiguration:{fileSystemId:<fs>, transitEncryption:ENABLED, authorizationConfig:{accessPointId:<ap>}}}]` and `mountPoints=[{sourceVolume:shared, containerPath:/mnt/shared, readOnly:false}]` for the rw revision and `readOnly:true` for the ro revision; image busybox pinned by digest.
5. `ecs run-task --cluster <c> --launch-type FARGATE --task-definition <rwTd> --network-configuration awsvpcConfiguration={subnets=[<subnet>],securityGroups=[<sg>],assignPublicIp=ENABLED} --overrides` running `sh -c 'set -e; echo "$MARKER" > /mnt/shared/payload; sync; echo "A-SIZE=$(wc -c < /mnt/shared/payload)"; echo "A-MODE=$(ls -l /mnt/shared/payload | cut -c1-10)"; echo A-DONE'`, then poll `ecs describe-tasks` to STOPPED and read the awslogs stream. On the emulator the lifecycle never converges and the check is cut at the 60s harness cap; on AWS the task exits 0 and the three lines appear.
6. After the fix, verify the rest: run task B (rw) with `sh -c 'set -e; echo "B-SAW=$(cat /mnt/shared/payload)"; echo B-APPEND >> /mnt/shared/payload; echo B-DONE'` only after A reached STOPPED — it must print A's exact marker, and A/B must have different ENIs; run task C on the readOnly revision with `sh -c 'echo "C-READ=$(tr "\n" "|" < /mnt/shared/payload)"; if echo x 2>/tmp/err >> /mnt/shared/payload; then echo C-WROTE; else echo "C-DENIED-ERR=$(tr "\n" " " < /tmp/err)"; fi; echo C-DONE'` — it must print the current content, must NOT print C-WROTE, and its stderr must contain `Read-only file system`; run task D (rw) printing the content — it must equal `<marker>|B-APPEND|` with no extra byte.
7. Then `efs describe-file-systems --file-system-id <fs>` -> `SizeInBytes.Value > 0`; `efs describe-access-points --file-system-id <fs>` -> exactly `[<ap>]`; `ecs describe-task-definition --task-definition <roTd>` -> `volumes[0].efsVolumeConfiguration.authorizationConfig.accessPointId == <ap>` and `transitEncryption == "ENABLED"`; tear every resource down and confirm no leaks.
Replay: ecs__efs__logs.ecs-efs-volume-shared-across-two-fargate-tasks-and-readonly-mount-write-denied.

## Resolution note (added by the fix that closed this report)

Cause 1 is SERVED, and this report carries no corpus pointer, so what stands for it is a suite
that drives the chain the way the client does.

Every stage of the chain reaches a state a client can act on, measured end to end over the
calls this report lists — including the three it names that nothing drove before: the HAND-OVER
ORDER a client reads off the task records (`stoppedAt` of one arm strictly before `startedAt`
of the next), the stored revision's echo of `volumes[0].efsVolumeConfiguration`
(`authorizationConfig.accessPointId` and `transitEncryption`), and the teardown that must leave
nothing behind. `core/router/tests/all/ecs_efs_fargate_scenario_reaches_its_verdict.rs` drives
it: the file system, its mount target and its access point polled to `available`; the launch
roles the chain creates (the task role's Amazon EFS grant scoped to the file-system ARN and
conditioned on the access point it mounts through, the execution role for the pull and the log
stream) and the service-linked role; a subnet whose OWN associated route table carries the
default route; an image pinned by DIGEST; the two revisions; the four arms, each placed only
once the one before it STOPPED, each reaching `STOPPED` with `EssentialContainerExited`,
`startedAt`/`stoppedAt`, its own `awsvpc` interface and its container's `exitCode` 0, with its
lines delivered to `<prefix>/app/<taskId>`; `B-SAW` reading arm A's exact bytes; the read-only
arm's read answered and its write refused with `Read-only file system` and no `C-WROTE`;
`D-CONTENT` byte-identical to what the writable arms left; the metered `SizeInBytes` equal to
those bytes with its `Timestamp`; exactly the one access point listed; and then every resource
deleted, with the mount target, the access point, the file system, the revisions, the log group
and the cluster all reporting themselves gone.

Why the recorded check can still answer `Check timed out after 60.0s`, and why no emulator
change moves it: the check's own poll helper sleeps `interval_s = 10` between looks (quoted
from the check's source in the earlier report of this same unit,
`issues/things-that-now-work/20261104T054216Z-ecs-efs-logs-the-shared-efs-fargate-scenario.md`).
A transition the clock owes is never instantaneous — a caller reading straight after the call
that starts it has to see the transient state — so the mount target and each of the four arms
cost one look plus one 10 s sleep whatever the emulator does: five sequential sleeps, 50 s,
before the first assertion past the arms is reached. The whole chain above, teardown included,
is answered in about 25 s of emulator-owed time in process and about 27 s against the started
binary, i.e. every stage converges well inside a single one of the client's own intervals.
