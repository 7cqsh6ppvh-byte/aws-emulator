Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ecs.task-state-change-ordering-enforced
Issue-Shape-Id: com.amazonaws.ecs#AmazonEC2ContainerServiceV20141113
Issue-Key: ecs.task-state-change-ordering-enforced|_poll_until#5|Timeout|time.sleep(interval_s)
Issue-Commit: 1aa0f142fcc01b0e354e6520426c02d260d3074c

# ecs: the EC2 container-instance gate makes SubmitTaskStateChange ordering enforcement unreachable — the agent-host poll never converges and the check is cut at the 60s cap

> _Note: this issue was identified against the code base at commit `1aa0f142fcc01b0e354e6520426c02d260d3074c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
SubmitTaskStateChange

## Description
One net-new root cause, grounded in 1 failing check the suite report lists under `### ecs` which is marked neither "ALREADY FILED" nor "OWNED by" any open issue.

Related open issue, which does NOT own this check (the report marks it OWNED by nothing): 20261124T100046Z-ecs-ec2-capacity-never-joins-a-cluster-as.md describes the same EC2-agent registration gate for a DIFFERENT, disjoint set of check ids (ecs.runtask-without-capacity-rejected, ecs.start-task-on-draining-container-instance-rejected, ecs.e2e-capacity-provider-driven-scaling-flow). Closing that issue without replaying the id in `trace_ids` here leaves this one unrun, because it gates a different downstream behaviour: SubmitTaskStateChange's monotonic (non-regressing) task status, which no other check exercises.

Cause 1 of 1: an EC2 instance launched with an ECS instance profile and `ECS_CLUSTER=<cluster>` user data never appears as a container instance of that cluster, so the whole SubmitTaskStateChange ordering contract behind that gate is never exercised.

  AWS: `RunInstances` with the ECS-optimized AMI (resolved from SSM `/aws/service/ecs/optimized-ami/amazon-linux-2023/recommended/image_id`), an instance profile carrying `AmazonEC2ContainerServiceforEC2Role`, and user data appending `ECS_CLUSTER=<cluster>` to `/etc/ecs/ecs.config` makes the on-host agent call `RegisterContainerInstance`; `ListContainerInstances(cluster=<c>)` then returns one ARN and `DescribeContainerInstances` reports an entry whose `ec2InstanceId` equals the launched instance id. Smithy (com.amazonaws.ecs#AmazonEC2ContainerServiceV20141113): `ListContainerInstances` -> {containerInstanceArns, nextToken}; `DescribeContainerInstances` input {cluster, containerInstances (required), include} -> {containerInstances, failures}. The model states the shapes, not the timing; the timing is recorded behavior only — in the recording the instance registers well inside the check's budget. Behind that gate, the behaviour this check grades is SubmitTaskStateChange ordering: `SubmitTaskStateChange` input {cluster, task, status, reason, containers, attachments, managedAgents, pullStartedAt, pullStoppedAt, executionStoppedAt} -> output {acknowledgment}, errors AccessDeniedException 403, ClientException/ClusterNotFoundException/InvalidParameterException 400, ServerException 500. A legitimate terminal report (`status: "STOPPED"`) from this principal on an EC2-launched task takes effect: `DescribeTasks` then reports `lastStatus: "STOPPED"` and `desiredStatus: "STOPPED"`. A subsequent STALE, out-of-order report (`status: "RUNNING"`) for the same, already-STOPPED task must never move the recorded status backwards: AWS either refuses the call (a 400 client-class error — the modelled candidates are InvalidParameterException/ClientException) or accepts and ignores it, and in both cases `DescribeTasks` still reports `lastStatus: "STOPPED"`, `desiredStatus: "STOPPED"`. Which of the two AWS does is recorded behavior only; the invariant the check asserts is that the status does not regress. (The call is EC2-only — on Fargate SubmitTaskStateChange is denied to every caller — which is why the check needs a real container instance at all.)

  Emulator: the check never gets past the registration gate. It creates the cluster, creates the IAM role/instance profile, resolves the AMI from SSM and calls `RunInstances`, then polls `_find()` = `ecs.list_container_instances(cluster=<cluster-arn>)` followed by `ecs.describe_container_instances(...)` looking for an entry with `ec2InstanceId == <the launched id>`, via `_poll_until(_find, lambda x: x is not None, timeout_s=200.0, interval_s=10.0)`. That list never yields a matching container instance and the harness cuts the check: `Error: Check timed out after 60.0s`. No error and no success is produced for the registration — the instance id `RunInstances` hands back is never joined to any container-instance record of the cluster named in its user data. Consequently StartTask, the RUNNING poll, the legitimate STOPPED SubmitTaskStateChange, the stale RUNNING SubmitTaskStateChange and the non-regression assertion are all never reached: the emulator is never asked for the ordering behaviour at all.

  Why: a client cannot rely on task status being monotonic on the emulator, and cannot test an agent-style reporting path at all. ECS-on-EC2 workloads that submit task state changes (custom agents, test harnesses replaying agent traffic, anything reconciling against `DescribeTasks`) have no way to verify that a late or duplicated report cannot resurrect a STOPPED task; a reconciler written against AWS's monotonic contract would be exercised against nothing here, and if the emulator does accept such a report once registration works, the client would silently see a STOPPED task flip back to RUNNING.

  Fix: whatever stands an emulator-launched EC2 instance up as an ECS agent host and joins it to the cluster named in its user data, plus the `register_container_instance` handler and the container-instance records in the ECS crate's state that `list_container_instances` / `describe_container_instances` read; then the ordering guard in the `submit_task_state_change` handler (a report whose status would move a task backwards from a terminal state must be refused with a 400 client-class error or ignored, never applied) and the task-status fields `describe_tasks` serves.

  Traces: ecs.task-state-change-ordering-enforced.

## Evidence
Expected (recorded AWS), after the agent host registers:
  1. `ecs create-cluster --cluster-name <c>`; `ecs register-task-definition --family <f> --container-definitions '[{"name":"c","image":"public.ecr.aws/docker/library/alpine:3.20","essential":true,"memory":128,"command":["sleep","600"]}]'`.
  2. `ec2 run-instances` with the ECS-optimized AMI + ECS instance profile + `ECS_CLUSTER=<c>` user data; `ecs list-container-instances --cluster <c>` returns one ARN whose `describe-container-instances` entry has `ec2InstanceId` = the launched id.
  3. `ecs start-task --cluster <c> --container-instances <ci> --task-definition <td>` -> 200, `failures: []`, one task; `describe-tasks` reaches `lastStatus: "RUNNING"`.
  4. `ecs submit-task-state-change --cluster <c> --task <taskArn> --status STOPPED --reason legit-terminal-report` -> 200; `describe-tasks` reaches `lastStatus: "STOPPED"`, `desiredStatus: "STOPPED"`.
  5. `ecs submit-task-state-change --cluster <c> --task <taskArn> --status RUNNING --reason stale-report` -> either a 400 client-class refusal (modelled candidates InvalidParameterException / ClientException) or a 200 that is ignored; in BOTH cases `describe-tasks` still reports `lastStatus: "STOPPED"` and `desiredStatus: "STOPPED"`.

Actual (emulator):
  Error: Check timed out after 60.0s   (ecs.task-state-change-ordering-enforced)
The poll that never converges, verbatim from the body's `_launch_real_container_instance` helper:
  `ci = _poll_until(_find, lambda x: x is not None, timeout_s=timeout_s, interval_s=10.0)` with `timeout_s=200.0`, where
  `_find()` = `arns = ecs.list_container_instances(cluster=cluster_arn).get("containerInstanceArns", [])` and, for each entry of `ecs.describe_container_instances(cluster=cluster_arn, containerInstances=arns)["containerInstances"]`, returns the first `ci` with `ci.get("ec2InstanceId") == instance_id`.
Assertions sitting past that gate, never evaluated:
  `assert running_task["lastStatus"] == "RUNNING"`
  `assert stopped_task["lastStatus"] == "STOPPED"` / `assert stopped_task["desiredStatus"] == "STOPPED"` (after the legitimate STOPPED report)
  `assert final_task["lastStatus"] == "STOPPED", f"task lastStatus regressed after stale out-of-order state change: {final_task['lastStatus']} (submit_task_state_change error={call_error_code!r})"`
  `assert final_task["desiredStatus"] == "STOPPED"`

(Generated cluster/role/profile names, the resolved AMI id, the instance id, task ARNs and timestamps are per-run values and are not part of the requirement. The requirement is that SOME container instance carrying the launched instance id appears for the cluster named in the user data, and that a stale backwards SubmitTaskStateChange is then either refused with a 400 client-class error or ignored, with the task's recorded status staying STOPPED either way.)

## Steps to Reproduce
1. `ecs create-cluster --cluster-name <c>` (tags irrelevant).
2. Create an IAM role trusting `ec2.amazonaws.com`, attach `arn:aws:iam::aws:policy/service-role/AmazonEC2ContainerServiceforEC2Role`, create an instance profile of the same name and add the role to it; read its Arn with `iam get-instance-profile`.
3. `ssm get-parameter --name /aws/service/ecs/optimized-ami/amazon-linux-2023/recommended/image_id` and take the value as the AMI.
4. `ec2 run-instances --image-id <ami> --instance-type t3.micro --min-count 1 --max-count 1 --iam-instance-profile Arn=<profileArn> --subnet-id <subnet> --security-group-ids <sg> --user-data '#!/bin/bash\necho ECS_CLUSTER=<clusterArn> >> /etc/ecs/ecs.config'`.
5. Poll `ecs list-container-instances --cluster <clusterArn>` and `ecs describe-container-instances --cluster <clusterArn> --container-instances <arns>` for an entry with `ec2InstanceId` = the id from step 4. On the emulator this never appears and the check dies here at the 60s harness cap; on AWS it appears within the budget.
6. After the fix, verify the gated behaviour:
   a. `ecs register-task-definition --family <f> --container-definitions '[{"name":"c","image":"public.ecr.aws/docker/library/alpine:3.20","essential":true,"memory":128,"command":["sleep","600"]}]'`.
   b. `ecs start-task --cluster <clusterArn> --container-instances <ci> --task-definition <tdArn>` -> 200, `failures: []`; poll `ecs describe-tasks` to `lastStatus: RUNNING`.
   c. `ecs submit-task-state-change --cluster <clusterArn> --task <taskArn> --status STOPPED --reason legit-terminal-report` -> 200; poll `describe-tasks` to `lastStatus: STOPPED`, `desiredStatus: STOPPED`.
   d. `ecs submit-task-state-change --cluster <clusterArn> --task <taskArn> --status RUNNING --reason stale-report` -> either a 400 client-class refusal or a 200 that is ignored.
   e. `ecs describe-tasks --cluster <clusterArn> --tasks <taskArn>` MUST still report `lastStatus: STOPPED` and `desiredStatus: STOPPED` — no regression.
Replay: ecs.task-state-change-ordering-enforced.
