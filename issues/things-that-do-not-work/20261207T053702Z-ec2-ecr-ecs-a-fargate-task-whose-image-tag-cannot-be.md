Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ec2__ecr__ecs.ecsnrt-fargate-task-on-unpushed-tag-fails-pull-until-retagged
Issue-Key: ec2__ecr__ecs.ecsnrt-fargate-task-on-unpushed-tag-fails-pull-until-retagged|_poll#19|Timeout|return last
Issue-Commit: cf49605ab458de749af9a6c5eb0ab3f61cffef70

# A Fargate task whose image tag cannot be pulled never reaches lastStatus STOPPED, so the image-pull failure is never observable

> _Note: this issue was identified against the code base at commit `cf49605ab458de749af9a6c5eb0ab3f61cffef70`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeTasks

## Description
Cause 1 of 1: RunTask on a Fargate task definition whose container image is an ECR reference (both a pushed tag and a never-pushed tag) is accepted, but the tasks never settle: DescribeTasks never reports lastStatus 'STOPPED' for them, so the pull outcome (stopCode, containers[].imageDigest, startedAt) can never be read. The check exhausts its replay budget polling DescribeTasks. Failing check id: ec2__ecr__ecs.ecsnrt-fargate-task-on-unpushed-tag-fails-pull-until-retagged.

AWS: Smithy (ECS) Task.lastStatus is the task's current status and Task.stopCode is "The stop code indicating why a task was stopped" (see Stopped tasks error codes), with stoppedReason carrying the detail; Task.containers[].imageDigest is the digest of the image the agent actually resolved, and Task.startedAt is absent for a task that never started a container. A Fargate task that cannot resolve its image reaches lastStatus STOPPED with stopCode 'TaskFailedToStart', no imageDigest on the container and no startedAt; a task whose tag does resolve records the pushed manifest digest on the container. Recorded behavior: the recording completes this transition (the check's own deadline for STOPPED is 600 s with 10 s polling and real AWS settles well inside it), then re-runs the same definition after PutImage retags the manifest and sees the digest resolve.

Emulator: RunTask succeeds (failures == [], one task returned), but the subsequent DescribeTasks(cluster, tasks=[good, bad]) poll never satisfies lastStatus == 'STOPPED' for the tasks and the check is killed at the 60 s replay budget with "Check timed out after 60.0s". Nothing downstream of the task reaching a terminal state is ever reachable: neither stopCode 'TaskFailedToStart', nor the per-container imageDigest for the pushed tag, nor the absent digest/startedAt for the unpushed tag, nor the post-retag resolution. Hypothesis: the emulator leaves these Fargate tasks in a non-terminal lastStatus (PROVISIONING/PENDING) because the image-pull step is never attempted or never fails, so no task lifecycle transition to STOPPED is produced.

Why: a client cannot detect a bad image reference at all. Deployment tooling, CI gates and operators rely on a task reaching STOPPED with stopCode 'TaskFailedToStart' to report "image not found"; against the emulator such a task hangs indefinitely in a pending state, so a broken tag looks like a slow launch and a successful pull is indistinguishable from a failed one (no imageDigest is ever recorded either way).

Fix: the RunTask/task-lifecycle progression and the image-resolution step in the ECS data-plane simulation (the task state machine that advances PROVISIONING -> PENDING -> RUNNING/STOPPED), plus the DescribeTasks projection of stopCode, stoppedReason, containers[].imageDigest and startedAt — an unresolvable image reference must terminate the task with stopCode 'TaskFailedToStart' and no container imageDigest, and a resolvable one must record the digest ECR assigned.

Traces: ec2__ecr__ecs.ecsnrt-fargate-task-on-unpushed-tag-fails-pull-until-retagged.

## Evidence
Expected (AWS): DescribeTasks for both tasks eventually returns lastStatus 'STOPPED'; the control task on the pushed tag has stopCode 'TaskFailedToStart' and containers[0].imageDigest == the digest PutImage assigned; the task on the never-pushed tag has stopCode 'TaskFailedToStart', containers[0].imageDigest absent and startedAt absent; after PutImage retags the same manifest under the referenced tag, a fresh RunTask of the same definition resolves that digest.

Actual (emulator): Check timed out after 60.0s while polling DescribeTasks(cluster, tasks=[<good>, <bad>]) for `all(t["lastStatus"] == "STOPPED")` (poll interval 10 s, check-internal deadline 600 s). RunTask itself returned failures == [] and one task, so the tasks exist but never reach a terminal lastStatus and none of the pull-outcome fields ever become readable.

## Steps to Reproduce
1. Build and boot the emulator.
2. CreateRepository in ECR; push a minimal single-layer image (InitiateLayerUpload/UploadLayerPart/CompleteLayerUpload for the layer and config blobs, then PutImage) under tag `dev_build_service_main` and note the digest PutImage returned.
3. Create an IAM role assumable by ecs-tasks.amazonaws.com with AmazonECSTaskExecutionRolePolicy attached, a VPC with a public subnet (IGW + default route), and an ECS cluster.
4. RegisterTaskDefinition twice (awsvpc, FARGATE, cpu 256, memory 512, the execution role): one container image `<repositoryUri>:dev_build_service_main`, the other `<repositoryUri>:dev_build_service_latest` (never pushed).
5. RunTask both definitions on FARGATE with assignPublicIp ENABLED.
6. Poll ecs:DescribeTasks(cluster, tasks=[both arns]) and observe neither task ever reaches lastStatus 'STOPPED' (so stopCode / containers[].imageDigest / startedAt never report the pull outcome).
