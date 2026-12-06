Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ec2__ecr__ecs.ecsnrt-fargate-task-on-unpushed-tag-fails-pull-until-retagged
Issue-Key: ec2__ecr__ecs.ecsnrt-fargate-task-on-unpushed-tag-fails-pull-until-retagged|_poll#17|Timeout|time.sleep(interval_s)
Issue-Commit: 5702356b82483e5debf93e9ae4a5331bbb049f60

# A Fargate task on an unpushed ECR tag never settles, so the image-pull differential reaches no verdict inside the check budget

> _Note: this issue was identified against the code base at commit `5702356b82483e5debf93e9ae4a5331bbb049f60`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
RunTask

## Description
Cause 1 of 1: the ECR-tag image-pull differential never reaches a verdict — the check is cut off at its 60 s budget with no observable progress, so neither the unpushed-tag task nor the pushed-tag control ever reaches a stopped state the caller can read.

AWS: recorded behaviour only (the task lifecycle is not stated by the Smithy model beyond the Task shape's lastStatus/stopCode/containers members). A Fargate RunTask whose container image names an ECR tag that was never pushed resolves no manifest: the task stops with stopCode `TaskFailedToStart`, its container carries no `imageDigest`, and `startedAt` is absent. The control task on the pushed tag resolves the pushed manifest digest and records it as the container's `imageDigest` (it also stops with `TaskFailedToStart`, because the test image has no runnable entrypoint — the recorded digest, not the stop code, is what distinguishes the two). After ecr:PutImage re-tags the same manifest under the referenced tag, the identical task definition resolves that digest. All of this settles well inside the check's budget in the recording.

Emulator: the check is killed with "Check timed out after 60.0s". Nothing downstream of RunTask was observable: no task reached a stopped state with a stopCode and container imageDigest, so the pull-resolution differential (unpushed tag → no digest; pushed tag → the pushed digest; retagged → that digest) produced no verdict at all.

Why: a client that depends on a task's terminal state and the recorded container image digest — to distinguish "the image tag does not exist" from "the container crashed", which is the first thing any CI/CD rollout diagnoses — can never obtain it. Deployment tooling that polls DescribeTasks for a terminal lastStatus/stopCode hangs, and the ECR-tag-to-task-definition binding is unverifiable.

Fix: the ECS task lifecycle for the FARGATE launch type — the RunTask handler and the task state machine that must advance a task to a terminal state carrying stopCode and per-container imageDigest, including the ECR manifest/tag resolution that fills (or leaves absent) that digest, in the ECS service's task runtime and its ECR image-resolution path.

Traces: ec2__ecr__ecs.ecsnrt-fargate-task-on-unpushed-tag-fails-pull-until-retagged.

## Evidence
Expected (AWS): after RunTask on both task definitions, ecs:DescribeTasks reports each task stopped — the pushed-tag control with stopCode 'TaskFailedToStart' and containers[0].imageDigest equal to the digest PutImage assigned, the unpushed-tag task with stopCode 'TaskFailedToStart', containers[0].imageDigest absent and startedAt absent; after ecr:PutImage re-tags the manifest, a fresh run of the same definition resolves that digest.

Actual (emulator): Error: Check timed out after 60.0s — no task ever reached a readable terminal state, so none of those assertions was reached.

## Steps to Reproduce
1. Build and boot the emulator.
2. Create an ECR repository and ecr:PutImage a small manifest under the tag 'dev_build_service_main' only (leave 'dev_build_service_latest' unpushed).
3. Create a VPC with a public subnet, an ECS cluster, and an execution role trusting ecs-tasks.amazonaws.com with AmazonECSTaskExecutionRolePolicy attached.
4. Register two Fargate task definitions (awsvpc, cpu 256, memory 512) whose container image is <repositoryUri>:dev_build_service_main and <repositoryUri>:dev_build_service_latest respectively.
5. ecs:RunTask both on launchType FARGATE with assignPublicIp ENABLED, then poll ecs:DescribeTasks for a terminal lastStatus.
6. Observe that no task settles and the check exhausts its 60 s budget.
