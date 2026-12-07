Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ecs__efs__logs.ecs-efs-volume-shared-across-two-fargate-tasks-and-readonly-mount-write-denied
Issue-Key: ecs__efs__logs.ecs-efs-volume-shared-across-two-fargate-tasks-and-readonly-mount-write-denied|_poll_until#5|Timeout|return last
Issue-Commit: 09ee92d01ac08c27a5adb1a20d183298bd0c94b1

# ecs__efs__logs: the shared-EFS Fargate scenario reaches no verdict — tasks mounting an EFS access point never complete and deliver no awslogs output

> _Note: this issue was identified against the code base at commit `09ee92d01ac08c27a5adb1a20d183298bd0c94b1`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
RunTask

## Description
Cause 1 of 1: a Fargate task whose task definition mounts an EFS file system through an access point never runs to a graded completion — the check that shares one EFS volume across four tasks is killed at the harness cap without a single leg being compared, so neither the shared-bytes contract nor the readOnly-mount refusal can be observed. Failing check id: ecs__efs__logs.ecs-efs-volume-shared-across-two-fargate-tasks-and-readonly-mount-write-denied.

AWS: Smithy (com.amazonaws.ecs) — a task definition volume carries EFSVolumeConfiguration{fileSystemId (required), rootDirectory, transitEncryption (EFSTransitEncryption enum; "Transit encryption must be turned on if Amazon EFS IAM authorization is used"), authorizationConfig.accessPointId}, and a container's MountPoint carries readOnly, documented as "If this value is true, the container has read-only access to the volume. If this value is false, then the container can write to the volume. The default value is false." RunTask with networkConfiguration.awsvpcConfiguration gives each task its own ENI, and DescribeTasks reports the task's lifecycle through STOPPED with containers[].exitCode, stoppedAt/startedAt and the ENI in its attachments; the awslogs log driver delivers the container's stdout to the configured CloudWatch Logs group. EFS DescribeFileSystems reports SizeInBytes, metered asynchronously, and DescribeAccessPoints lists the file system's access points. Recorded behavior only for the guest-visible parts: a task writing through a read-write mount and a later, separately-started task reading the same path see the same bytes across a task boundary, while an append through a readOnly:true mountPoint fails with the kernel's own EROFS text "Read-only file system", the same mount still READS the current content, and the refused write leaves the file byte-identical.

Emulator: the check is terminated with 'Error: Check timed out after 60.0s'. Nothing in the body is reached: the first positive control — task A running 'echo "$MARKER" > /mnt/shared/payload' and its A-SIZE/A-MODE/A-DONE lines arriving in the awslogs group — never lands, so every later leg is never evaluated: task B reading back A's exact marker bytes after A STOPPED, A and B being distinct tasks on distinct awsvpc ENIs, task C's append through the readOnly mount failing with "Read-only file system" while its read still succeeds and no C-WROTE appears, task D confirming the refused write left no trace, EFS SizeInBytes rising above 0, DescribeAccessPoints listing exactly the one created access point, and DescribeTaskDefinition echoing authorizationConfig.accessPointId and transitEncryption=ENABLED. Hypothesis: the Fargate task runtime does not mount an efsVolumeConfiguration volume (or the task lifecycle never reaches STOPPED with an exitCode, or the awslogs driver never delivers the container's stdout), so every _run_and_wait/_stream_lines poll in the check spins until the cap.

Why: a client cannot use or validate shared task storage at all. EFS-backed Fargate tasks are how stateful workloads share data between tasks; against this emulator such a task never produces an exit code or a log line, so a deployment pipeline that waits for a task to finish hangs, and the readOnly mount — the guard a client relies on to keep a sidecar or an untrusted container from mutating shared data — is unobservable, which is indistinguishable from it being absent.

Fix: the ecs Fargate task runtime's EFS volume support — mounting a volume's efsVolumeConfiguration (access point + transit encryption) into the container at its mountPoint, enforcing MountPoint.readOnly so a write is refused with EROFS and leaves the file unchanged, driving the task lifecycle to STOPPED with containers[].exitCode and startedAt/stoppedAt, and the awslogs driver's delivery of container stdout to the configured log group; plus EFS's SizeInBytes metering of the written bytes. Related but not covering: open issue 20261023T153329Z-efs-lambda-the-shared-efs-mount-check-never.md records the same never-converges pattern for a Lambda-mounted EFS file system and carries neither this check's replay key nor the ECS task path.

Traces: ecs__efs__logs.ecs-efs-volume-shared-across-two-fargate-tasks-and-readonly-mount-write-denied.

## Evidence
Check ecs__efs__logs.ecs-efs-volume-shared-across-two-fargate-tasks-and-readonly-mount-write-denied, verdict mismatch:

Error: Check timed out after 60.0s

Expected (AWS), in the check's own order: (1) task A on a read-write mount exits 0 and its awslogs stream carries 'A-SIZE=<len(marker)+1>', an 'A-MODE=-rw...' line and 'A-DONE'; (2) a second task B, started only after A's stoppedAt, logs 'B-SAW=<marker>' — A's exact bytes — exits 0, and A and B have different taskArns and different awsvpc ENIs; (3) task C, whose mountPoint has readOnly=true, logs 'C-READ=<marker>|B-APPEND|', fails its append with a stderr line containing the kernel text 'Read-only file system', never logs 'C-WROTE', and still exits 0; (4) task D reads 'D-CONTENT=<marker>|B-APPEND|', proving C's refused write landed nothing; (5) efs.DescribeFileSystems reports SizeInBytes.Value > 0, DescribeAccessPoints lists exactly the created access point, and DescribeTaskDefinition echoes efsVolumeConfiguration.authorizationConfig.accessPointId and transitEncryption='ENABLED'.

Actual (emulator): no status, no exit code, no log line and no refusal text is ever compared — the check is killed at its 60 s cap while still waiting on the first task's completion/log delivery. Fixed text that must appear in the guest's stderr for leg (3) is 'Read-only file system'; the marker, task arns, ENI ids and file sizes in the legs above are values the run produces, not requirements.

## Steps to Reproduce
1. Boot the emulator. sts.GetCallerIdentity for the account; pick a VPC subnet and security group for awsvpc networking; ecs.CreateCluster.
2. logs.CreateLogGroup for the awslogs destination. efs.CreateFileSystem, efs.CreateMountTarget in that subnet (wait for 'available'), efs.CreateAccessPoint.
3. Create a task role allowing elasticfilesystem:ClientMount and ClientWrite on the file-system ARN conditioned on the access-point ARN, and an execution role allowing the ecr:* / logs:CreateLogStream / logs:PutLogEvents set.
4. ecs.RegisterTaskDefinition twice (FARGATE, awsvpc) with one volume whose efsVolumeConfiguration names the file system, authorizationConfig.accessPointId and transitEncryption=ENABLED: once with the container mountPoint readOnly=false, once with readOnly=true; awslogs driver pointed at the log group.
5. ecs.RunTask the read-write definition with command 'sh -c "echo $MARKER > /mnt/shared/payload; sync; echo A-DONE"' and poll ecs.DescribeTasks for STOPPED plus containers[].exitCode, then logs.FilterLogEvents/GetLogEvents for the A-DONE line. On AWS the task stops with exitCode 0 and the lines arrive; against the emulator neither happens and the check is killed at the 60 s cap.
6. Repeat with the reader task, then with the readOnly definition (expect the append to fail with 'Read-only file system' while the read succeeds), then with a final reader to confirm the file is unchanged.
