Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ec2__ecs__logs.deep-ecs-1-guestdepth-ebs-volume-configured-at-launch
Issue-Key: ec2__ecs__logs.deep-ecs-1-guestdepth-ebs-volume-configured-at-launch|_poll_until#51|Timeout|time.sleep(interval_s)
Issue-Commit: 50a43c49022f24834b8ce7dbfa4651be8e1bafe2

# ec2__ecs__logs: the managed-EBS RunTask flow now reaches no verdict at all — the task never settles inside a polling client's budget, so neither the volume attachment nor the in-guest mount nor the volume's deletion is observable

> _Note: this issue was identified against the code base at commit `50a43c49022f24834b8ce7dbfa4651be8e1bafe2`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
RunTask

## Description
1 net-new root cause, grounded in the one failing check under the suite heading '### ec2__ecs__logs' that the report marks neither ALREADY FILED nor OWNED (the group scored 2/4; the other failure, deep-ecs-1-guestdepth-ebs-runtask-without-volume-configuration-rejected, is OWNED by 20261118T053334Z-ec2-ecs-logs-2-net-new-causes-a-7de377.md).

SCOPE NOTE (read before changing code): this check reports only 'Error: Check timed out after 60.0s'. Its own waits (a RunTask assume-role retry loop up to 180 s, a DescribeTasks wait for RUNNING/STOPPED up to 900 s, a 420 s log-stream wait, a 600 s stop wait and a 900 s volume-deletion poll, each additionally capped by the run budget) are longer than the replay ceiling, so the replay proves only that nothing the check awaited had appeared while it ran. It does not isolate which wait blocks, and no HTTP status, error code or error message of the emulator diverges here — there is no response to grade, only a flow that never advances. The non-observed part is labelled Hypothesis below; a fixer should re-replay exactly the id in trace_ids with per-wait timing and settle the blocking wait before editing.

Cause 1 of 1: the whole managed-EBS-at-launch RunTask scenario now produces no graded step. Earlier replays of this same check at least reached assertions — the in-guest mount assertion (open issue 20261118T053334Z-ec2-ecs-logs-2-net-new-causes-a-7de377.md, cause 2, replay key `assert len(mount) == 1`) and then, earlier still, the lastStatus assertion (open issue 20261125T214101Z-ec2-ecs-logs-the-managed-ebs-runtask-task.md, replay key `assert running.get("lastStatus") == "RUNNING"`). This run reaches neither key: the flow stalls ahead of any assertion, which is a distinct, net-new behavior that hides both of those and is owned by no open issue.
Failing check ids for this cause: ec2__ecs__logs.deep-ecs-1-guestdepth-ebs-volume-configured-at-launch.

AWS: Smithy (ecs) RunTask accepts `volumeConfigurations: TaskVolumeConfigurations`, whose entry's `managedEBSVolume: TaskManagedEBSVolumeConfiguration` carries roleArn, sizeInGiB, volumeType, filesystemType and tagSpecifications; it is required for a task definition volume declared `configuredAtLaunch` (ecs#Volume.configuredAtLaunch: "To configure a volume at launch time, use this task definition revision and specify a volumeConfigurations object when calling the CreateService, UpdateService, RunTask or StartTask APIs"); ecs#Task.lastStatus is "The last known status for the task". Recorded behavior for the flow's settlement and side effects: a FARGATE task whose single essential container prints its probe sections and then runs a long-lived command settles at lastStatus RUNNING and stays there; while it is RUNNING, DescribeVolumes filtered on the tag supplied in tagSpecifications returns exactly one volume of the requested sizeInGiB and volumeType, State 'in-use', with exactly one attachment in State 'attached'; the container's stdout reaches the awslogs stream named <prefix>/<container>/<taskId>; and after StopTask and the task reaching STOPPED, ECS deletes the volume so DescribeVolumes on its id is refused InvalidVolume.NotFound with the message "The volume '<volume-id>' does not exist." — fixed text apart from the volume id, which comes from state. Each settlement step is expected to be observable to a polling client within the budgets above; the generated cluster/task/volume ids, the tag value and the stream suffix are per-run values, not requirements.

Emulator: no assertion of the check is reached; it is cut off at the replay ceiling ('Check timed out after 60.0s'). The earliest things it waits on are RunTask succeeding (it retries only while the refusal message mentions role assumption) and the first DescribeTasks poll reaching RUNNING or STOPPED. Hypothesis (not attributable from this replay): the ECS placement/settlement path for a task carrying volumeConfigurations does not advance within a polling client's budget — either RunTask keeps being refused with an assume-role message so the retry loop spins to its deadline, or the task record never leaves PROVISIONING/PENDING on DescribeTasks. Beyond that, the two causes already open against this check (the task being settled STOPPED/'Essential container in task exited' instead of RUNNING, and the attached volume never being mounted into the container) would still be in the way even with time, so this is a prerequisite of both rather than a replacement for either.

Why: a client that supplies a managed EBS volume at RunTask gets no answer at all about its task: nothing distinguishes 'the task is still being placed' from 'the task will never be placed', so a deploy script, an IaC provider or an operator polling DescribeTasks hangs instead of resolving, and every downstream fact — the volume's existence, size, type and attachment, the container's log output, and the volume's deletion when the task stops — is unreachable. Identical code settles on AWS within seconds.

Fix: the ECS RunTask placement/settlement component — a task accepted by RunTask with volumeConfigurations must advance through its lifecycle so a polling DescribeTasks client observes a terminal-or-RUNNING lastStatus promptly (and RunTask itself must stop refusing on role assumption once the roles exist), so that the managed-EBS behaviour behind it becomes gradable. The mount realisation tracked by 20261118T053334Z and the premature STOPPED/'Essential container in task exited' settlement tracked by 20261125T214101Z sit behind this wait; neither of those open issues carries this run's replay key.

Traces: ec2__ecs__logs.deep-ecs-1-guestdepth-ebs-volume-configured-at-launch ('Check timed out after 60.0s').

## Evidence
Suite simparity-behavioral-aws-v1 replayed against the emulator built from this checkout: 1151/1450 passed (79.4%), 235 mismatched, 64 errored, bootstrap_signal false. Service heading '### ec2__ecs__logs': 2/4 (50%), 2 failed; one is OWNED, this issue is grounded in the other.

[mismatch] ec2__ecs__logs.deep-ecs-1-guestdepth-ebs-volume-configured-at-launch — Error: Check timed out after 60.0s

Expected (AWS), in the order the check observes it:
1. RegisterTaskDefinition with volumes=[{name:'ebs', configuredAtLaunch:true}] echoes configuredAtLaunch true.
2. RunTask (FARGATE, count 1, awsvpcConfiguration, volumeConfigurations=[{name:'ebs', managedEBSVolume:{roleArn:<infra role>, sizeInGiB:4, volumeType:'gp3', filesystemType:'ext4', tagSpecifications:[{resourceType:'volume', tags:[{key:'sim2real:ebs-run', value:<run tag>}]}]}}]) is accepted, and DescribeTasks reports lastStatus 'RUNNING' (the check asserts "task never reached RUNNING: lastStatus=... stoppedReason=..." otherwise).
3. DescribeVolumes filtered on tag:sim2real:ebs-run returns exactly one volume, Size 4, VolumeType 'gp3', State 'in-use', with one attachment State 'attached'.
4. The awslogs stream ecs/app/<taskId> exists and carries the guest's BEGIN-MOUNT/END-MOUNT, BEGIN-PART, BEGIN-DF sections and READY; /data is exactly one ext4 mount of 4194304 KiB and the probe write/read-back succeeds.
5. After StopTask the task reaches STOPPED and DescribeVolumes on the volume id is refused InvalidVolume.NotFound with Message "The volume '<volume-id>' does not exist."

Actual (emulator): none of 2-5 is graded. The check is cut off at the 60 s replay ceiling with no assertion reached and no error response from the emulator; the earliest wait (RunTask succeeding, then DescribeTasks reaching RUNNING/STOPPED) had not resolved. Which of the two is blocking is not attributable from this run.

Smithy consulted: ecs RunTask input member volumeConfigurations -> TaskVolumeConfigurations -> TaskManagedEBSVolumeConfiguration{roleArn, sizeInGiB, volumeType, filesystemType, tagSpecifications}; ecs#Volume.configuredAtLaunch doc; ecs#Task.lastStatus doc; ecs#MountPoint.containerPath. The settlement timings, the awslogs stream naming and ECS's deletion of the volume after the task stops are recorded behavior only; the InvalidVolume.NotFound message is EC2's fixed text with the volume id from state.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the id in trace_ids; it reproduces as 'Check timed out after 60.0s'.
2. Create a VPC subnet + security group, a CloudWatch Logs log group, an ECS task-execution role (logs:CreateLogStream, logs:PutLogEvents), an ECS infrastructure role trusting ecs.amazonaws.com with AmazonECSInfrastructureRolePolicyForVolumes, and an ECS cluster.
3. RegisterTaskDefinition: volumes=[{name:'ebs', configuredAtLaunch:true}], one FARGATE LINUX/X86_64 essential container with mountPoints=[{sourceVolume:'ebs', containerPath:'/data', readOnly:false}], an awslogs logConfiguration, and a command that prints its mount/partition/df probe sections, writes and re-reads /data/probe.txt, prints READY and then sleeps.
4. RunTask with volumeConfigurations=[{name:'ebs', managedEBSVolume:{roleArn:<infra role>, sizeInGiB:4, volumeType:'gp3', filesystemType:'ext4', tagSpecifications:[{resourceType:'volume', tags:[{key:'sim2real:ebs-run', value:<unique run tag>}]}]}}], retrying only while the refusal message mentions role assumption.
5. Poll DescribeTasks for lastStatus in {RUNNING, STOPPED}, recording how long each poll takes to change.
   -> AWS: settles promptly at RUNNING.
   -> Emulator: the flow does not reach any graded step inside the replay ceiling; no RUNNING (or STOPPED) observation is made.
6. Re-replay the id in trace_ids with per-wait timing recorded to confirm the fix and to settle which wait blocks.
