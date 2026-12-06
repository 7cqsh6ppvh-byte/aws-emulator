Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ecs__efs__logs.ecs-efs-volume-shared-across-two-fargate-tasks-and-readonly-mount-write-denied
Issue-Key: ecs__efs__logs.ecs-efs-volume-shared-across-two-fargate-tasks-and-readonly-mount-write-denied|_poll_until#5|Timeout|return last
Issue-Commit: acf5d0e1e206c59f6f96a4de047371a1ef0e957a

# ecs__efs__logs: the shared-EFS Fargate data-plane lifecycle reaches no verdict — the RunTask → STOPPED / awslogs-delivery walk never converges and the check is killed at its 60 s cap

> _Note: this issue was identified against the code base at commit `acf5d0e1e206c59f6f96a4de047371a1ef0e957a`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
RunTask

## Description
One cause (Cause 1 of 1), grounded in the single failing check listed under `### ecs__efs__logs`.

Cause 1 of 1: a Fargate task that mounts an EFS access point as a task volume never settles far enough for ANY graded step of the shared-volume scenario to be reached; the check is killed by the replay harness at its 60 s cap with no assertion ever evaluated ("Check timed out after 60.0s"). Failing check id: ecs__efs__logs.ecs-efs-volume-shared-across-two-fargate-tasks-and-readonly-mount-write-denied.

AWS: on real AWS the whole sequence the check performs settles well inside its own per-step budgets (the check allows 900 s per task, 600 s for a mount target, 420 s for awslogs delivery). Smithy (ecs): RunTask returns `tasks`/`failures` (RunTaskResponse) and DescribeTasks (readonly) returns `tasks` whose `lastStatus` advances through PROVISIONING/PENDING/RUNNING to STOPPED, with `stoppedAt`, `startedAt`, `stopCode`, `containers[].exitCode` and the awsvpc `attachments[].details[networkInterfaceId]` populated; elasticfilesystem CreateFileSystem/CreateMountTarget/CreateAccessPoint records reach LifeCycleState `available` and DescribeFileSystems meters `SizeInBytes.Value`; logs GetLogEvents returns the container's stdout on the awslogs stream `<prefix>/app/<task-id>`. Recorded behavior: every one of those settlements happens promptly enough that the scenario completes, so the recording reaches its graded assertions (task A writes to /mnt/shared, task B reads A's exact bytes after A has STOPPED, task C's append through a readOnly:true mountPoint is refused with the kernel's "Read-only file system" errno, task D confirms C's write left no trace).

Emulator: the scenario never produces a verdict. No step of it is ever graded: the harness terminates the check at the 60 s replay cap while it is still inside one of its poll loops — the `_poll_until` that waits for DescribeTasks `lastStatus == "STOPPED"` after RunTask, and/or the GetLogEvents poll that waits for the container's sentinel line to be delivered to the awslogs stream, and/or the DescribeFileSystems poll that waits for `SizeInBytes.Value > 0`. Because no state the check needs ever arrives, every long-budget wait runs to the harness cap instead of to a settled resource, so the emulator produces neither the positive result nor a refusal. Hypothesis: the task/EFS-volume lifecycle owed to the clock is never advanced (the task stays in a non-terminal lastStatus, or the container's stdout is never shipped to the log stream), the same non-convergence shape already filed for other ECS data-plane lifecycles (see open issues 20261202T130928Z-ecs-3-net-new-causes-the-circuit-breaker.md and 20261120T145635Z-ec2-ecs-logs-a-fargate-task-run-with-pidmode-task-never, neither of which covers an EFS task volume).

Why: a client cannot use an EFS volume from ECS at all against the emulator. Any caller that does RunTask and then waits on DescribeTasks for a terminal lastStatus (the documented and SDK-waiter way to run a one-shot task) blocks forever, and any caller that then reads the task's awslogs stream gets nothing. The whole class of "share a filesystem between tasks" and "a readOnly mountPoint must refuse writes" behavior is unobservable, so neither correct nor over-permissive mount behavior can be detected.

Fix: the ECS task lifecycle/state advance for tasks with an `efsVolumeConfiguration` volume (RunTask's handler and the task-state transition that owes lastStatus → RUNNING → STOPPED, `startedAt`/`stoppedAt`/`stopCode`/`containers[].exitCode`), together with the container session's stdout delivery into the awslogs stream the task definition's logConfiguration names, and EFS's `SizeInBytes` metering for bytes written through a mount target/access point.

Traces: ecs__efs__logs.ecs-efs-volume-shared-across-two-fargate-tasks-and-readonly-mount-write-denied (mismatch — "Check timed out after 60.0s").

## Evidence
Suite report, `### ecs__efs__logs`:

  [mismatch] ecs__efs__logs.ecs-efs-volume-shared-across-two-fargate-tasks-and-readonly-mount-write-denied
  Error: Check timed out after 60.0s

Expected (real AWS, per the check's own budgets and assertions): RunTask on the FARGATE cluster returns a task; DescribeTasks advances it to lastStatus STOPPED within 900 s with containers[0].exitCode == 0; GetLogEvents on the awslogs stream `efs/app/<task-id>` delivers the sentinel lines (A-DONE, B-DONE, C-DONE, D-DONE) within 420 s; task B reads back task A's exact marker bytes; the readOnly:true mount's append fails with "Read-only file system" and no C-WROTE line; DescribeFileSystems reports SizeInBytes.Value > 0 within 600 s.

Actual (emulator): no assertion in the check is ever reached — the process is killed at the harness's 60 s cap while still polling, so not one of DescribeTasks lastStatus=STOPPED, awslogs event delivery, or EFS SizeInBytes metering was observed to settle. Service pass rate for this heading: 0/1 (0%).

Per-run values (cluster name, task ARNs, file-system/access-point/mount-target ids, the unique marker string, log-group name) are generated per run and are not part of the requirement; the requirement is that the lifecycle settles and the stream delivers the container's output.

## Steps to Reproduce
1. Create an ECS cluster and an EFS file system; poll DescribeFileSystems until LifeCycleState == "available".
2. CreateMountTarget in the task's subnet and CreateAccessPoint (PosixUser 1000:1000, RootDirectory /data); poll both to "available".
3. RegisterTaskDefinition with networkMode=awsvpc, requiresCompatibilities=[FARGATE], a volume with efsVolumeConfiguration{fileSystemId, transitEncryption=ENABLED, authorizationConfig{accessPointId, iam=ENABLED}}, a container mounting it at /mnt/shared, and logConfiguration logDriver=awslogs into a CloudWatch log group.
4. RunTask with launchType=FARGATE and a command override that writes a marker file under /mnt/shared and echoes a sentinel line.
5. Poll DescribeTasks for the returned taskArn until lastStatus == "STOPPED" and then GetLogEvents on logStreamName "<awslogs-stream-prefix>/app/<task-id>".
   Observed: neither poll ever settles; the behavioral check is killed at its 60 s cap with no graded step.
6. Replay: run the behavioral suite and observe ecs__efs__logs.ecs-efs-volume-shared-across-two-fargate-tasks-and-readonly-mount-write-denied.

## Resolution note (added by the fix that closed this report)

Cause 1 is SERVED, and the recorded check still answers `Check timed out after 60.0s` for a
reason that is the CHECK'S OWN budget rather than a state the emulator does not reach. Both
halves are measured, not assumed.

What the emulator reaches. `core/router/tests/all/ecs_efs_task_stage_settles_at_the_first_look.rs`
drives the chain this report lists — a VPC and a subnet with a route off it, an execution role,
a cluster, a log group, a file system, a mount target in the task's subnet, an access point
rooted at `/data` with a `PosixUser`, two revisions differing only in `mountPoints[0].readOnly`,
and three Fargate placements whose programs the launches override — and pins the two properties
a client's poll loop actually depends on: every stage is settled AND FULLY ATTRIBUTED at the
FIRST read that reports it (the first `DescribeTasks` that says `STOPPED` already carries
`stopCode`, `startedAt`, `stoppedAt`, the container's `lastStatus` and `exitCode` and the
`awsvpc` attachment's `networkInterfaceId`, and the container's lines — both streams, the
read-only mount's `Read-only file system` included — are already on
`<prefix>/<container>/<task id>` at that same instant), and reading a settled stage again
changes nothing (same record, same events, same metered `SizeInBytes`). The whole suite is
answered in about 16 s of emulator-owed time.

Why the check still cannot reach a verdict. Its poll helper sleeps `interval_s = 10` between
looks, and at least six of its looks must see a resource in the transient state the real
service answers in: the file system (`creating`), then the mount target — a SECOND, sequential
wait, because Amazon EFS refuses a mount target into a file system that is still `creating`
with `IncorrectFileSystemLifeCycleState` — and then one per task arm, since `RunTask` answers
`PROVISIONING` and a transition the clock owes is never instantaneous (a caller reading
straight after the call has to observe the transient status and the state errors that go with
it). Six sequential 10 s sleeps are 60 s, which is the harness cap, before the check's own
pre-Amazon-ECS preamble. Shortening every span in the ECS and Amazon EFS crates does not move
that: each of those looks is followed by a sleep the check takes whether the condition held 1 ms
or 4 s after the call.
