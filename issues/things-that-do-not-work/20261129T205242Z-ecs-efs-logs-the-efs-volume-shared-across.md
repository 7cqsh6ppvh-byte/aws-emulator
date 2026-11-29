Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ecs__efs__logs.ecs-efs-volume-shared-across-two-fargate-tasks-and-readonly-mount-write-denied
Issue-Key: ecs__efs__logs.ecs-efs-volume-shared-across-two-fargate-tasks-and-readonly-mount-write-denied|_poll_until#5|Timeout|return last
Issue-Commit: 1aa0f142fcc01b0e354e6520426c02d260d3074c

# ecs__efs__logs: the EFS-volume-shared-across-two-Fargate-tasks scenario reaches no verdict — the check is killed at the 60 s cap with no graded step

> _Note: this issue was identified against the code base at commit `1aa0f142fcc01b0e354e6520426c02d260d3074c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
RunTask

## Description
Cause 1 of 1: the cross-service ECS+EFS+CloudWatch-Logs shared-volume scenario makes no observable progress inside the replay budget, so not one of its graded assertions is ever reached. Failing check id: ecs__efs__logs.ecs-efs-volume-shared-across-two-fargate-tasks-and-readonly-mount-write-denied.

AWS: on real AWS this scenario settles end to end well inside the check's own per-step deadlines. The EFS file system, its mount target and its access point each reach LifeCycleState 'available' (EFS documents 1-3 min for a mount target), and each RunTask Fargate task walks the modeled task lifecycle and settles. Smithy (ECS, com.amazonaws.ecs#Task): 'lastStatus' — 'The last known status for the task' (Task Lifecycle: PROVISIONING → PENDING → ACTIVATING → RUNNING → DEACTIVATING → STOPPING → DEPROVISIONING → STOPPED); 'startedAt' — the time the task transitioned from PENDING to RUNNING; 'stoppedAt' — the time it transitioned from RUNNING to STOPPED; 'stopCode'/'stoppedReason' are set on a task that failed to start. DescribeTasks therefore answers, for each RunTask'd task, a record that eventually has lastStatus=STOPPED with containers[0].exitCode populated, and the awslogs driver delivers the container's stdout to the configured log group/stream so GetLogEvents returns the container's lines. Nothing in the scenario depends on a real account or a live-only value: it uses a public-ECR busybox image pinned by digest, the run's own shared network, and roles it creates itself.

Emulator: the check is killed by the harness at its 60.0 s cap — the suite reports only 'Error: Check timed out after 60.0s', with no traceback and therefore no graded assertion, no mismatch and no refusal. Every step of the body is a bounded poll (file system available ≤600 s, mount target available ≤600 s, access point available ≤600 s, each task to lastStatus=STOPPED ≤900 s, sentinel log line delivered ≤420 s, SizeInBytes>0 ≤600 s), so a poll whose predicate is never satisfied consumes the whole 60 s cap and the run ends with the scenario stalled rather than divergent. The emulator answers the calls but never advances the state those polls read.

Hypothesis: the stall is in the task data plane, the same family already recorded against this emulator for other ECS scenarios — a RunTask Fargate task that never settles (never RUNNING, or wedged in PROVISIONING, or never reaching lastStatus=STOPPED with an exitCode), which is what this check waits on first after the EFS estate. Related open issues describe that shape for other checks but none carries this check's replay key: 20261125T214101Z-ec2-ecs-logs-the-managed-ebs-runtask-task.md, 20261125T221450Z-ecs-the-task-data-plane-never-produces-a.md, 20261124T130746Z-ecs-iam-sns-sqs-a-runtask-fargate-task.md. The EFS side cannot be ruled out from the replay output alone, since the EFS lifecycle polls run before the first RunTask; whichever poll never converges, the defect is that the emulator's state never reaches the terminal value the recording shows.

Why: a client cannot use the emulator for any EFS-backed Fargate workload. Code that launches a task and waits for it to reach RUNNING or STOPPED, reads its exitCode, or reads its container output from CloudWatch Logs hangs until its own timeout instead of completing, and the shared-volume behavior the scenario exists to exercise (one task reading bytes another task wrote, and a readOnly:true mountPoint refusing a write with EROFS 'Read-only file system') can be neither confirmed nor refuted. A stalled lifecycle is worse than a wrong answer: there is no error to branch on.

Fix: the ECS task lifecycle driver that advances a RunTask'd task through PROVISIONING→PENDING→RUNNING→STOPPED and populates startedAt/stoppedAt/stopCode/stoppedReason and containers[].exitCode on the task record DescribeTasks serves, together with the EFS lifecycle transitions (file system, mount target, access point → 'available') that the scenario's first polls read, and the awslogs delivery path that must put the container's stdout into the configured log group/stream. The scenario must converge inside a replay budget, not merely accept the calls.

Traces: ecs__efs__logs.ecs-efs-volume-shared-across-two-fargate-tasks-and-readonly-mount-write-denied (mismatch — 'Check timed out after 60.0s').

## Evidence
Suite report, ### ecs__efs__logs (0/1, 1 failed):

  #### [mismatch] ecs__efs__logs.ecs-efs-volume-shared-across-two-fargate-tasks-and-readonly-mount-write-denied
  Error: Check timed out after 60.0s

No traceback, so no assertion in the check body was ever reached. The body's own bounded polls, any one of which can absorb the whole cap: _create_filesystem (LifeCycleState=='available', 600 s), _create_mount_target (600 s), _create_access_point (600 s), _run_and_wait (lastStatus=='STOPPED', 900 s per task, four tasks A/B/C/D), _stream_lines (sentinel line delivered to the awslogs stream, 420 s), and the SizeInBytes>0 metering poll (600 s).

Expected (AWS): the four tasks each settle to lastStatus 'STOPPED' with containers[0].exitCode 0, startedAt/stoppedAt set, each task on its own awsvpc ENI; the awslogs stream yields the A-DONE/B-DONE/C-DONE/D-DONE sentinel lines; the readOnly mount's append fails with the kernel's 'Read-only file system'; EFS SizeInBytes becomes > 0.
Actual (emulator): no step observable within the cap — the check is killed with no assertion evaluated.

## Steps to Reproduce
1. Replay ecs__efs__logs.ecs-efs-volume-shared-across-two-fargate-tasks-and-readonly-mount-write-denied against the emulator.
2. Create an EFS file system, a mount target in the task subnet and an access point (PosixUser 1000:1000, RootDirectory /data), polling each to LifeCycleState 'available'.
3. RegisterTaskDefinition (FARGATE, awsvpc, cpu 256 / memory 512) with an efsVolumeConfiguration for that file system + access point, transitEncryption ENABLED, mounted at /mnt/shared, and an awslogs logConfiguration.
4. RunTask (launchType FARGATE, count 1) with a command that writes to /mnt/shared and echoes a sentinel, then poll DescribeTasks for that taskArn.
5. Observe that the task never settles to lastStatus 'STOPPED' with an exitCode (and/or an earlier lifecycle poll never reaches 'available'), so the check consumes the 60 s cap and is killed before any assertion runs.
