Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: batch__logs.batch-sequential-array-child-failure-leaves-remaining-children-blocked
Issue-Key: batch__logs.batch-sequential-array-child-failure-leaves-remaining-children-blocked|_describe_ce#6|Timeout|return envs[0] if envs else None
Issue-Commit: 9b66c4353b7f2398c0bb990a795056b0923361c4

# batch__logs: a SEQUENTIAL array job's failure face reaches no verdict — no array child (nor the non-array control job) is ever executed, so the failing child's own exit code is never carried back and its successors' blocking is unobservable

> _Note: this issue was identified against the code base at commit `9b66c4353b7f2398c0bb990a795056b0923361c4`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
SubmitJob

## Description
One net-new root cause, grounded in the only failing check the suite lists under `### batch__logs` that it marks neither ALREADY FILED nor OWNED (the other three batch__logs failures are marked OWNED and were skipped).

Related open issues that do NOT cover this check (the suite does not mark it OWNED by any of them, so none carries its current replay key): 20261124T031653Z-batch-logs-in-a-sequential-array-job-no.md (describes the same negative face but its recorded key no longer binds this failure), 20261130T122116Z-batch-logs-a-sequential-array-job-s-index.md (the POSITIVE index-ordering face), 20261107T153156Z-batch-logs-a-placed-batch-job-ends-failed.md and 20261104T041055Z-batch-logs-array-job-submission-is-unimplemented-and.md (container jobs/array submission generally).

=== Cause 1 of 1: array children carrying a SEQUENTIAL dependency are never dispatched, so neither a failing child's unchanged container exit code nor the never-attempted state of the children after it is ever produced ===

AWS: Smithy (com.amazonaws.batch): `SubmitJob` accepts `arrayProperties` (ArrayProperties$size) and `dependsOn` (JobDependency$type, an `ArrayJobDependency` enum of [N_TO_N, SEQUENTIAL]); `ArrayPropertiesDetail$index` is "The job index within the array that's associated with this job" (returned for array job children) and `ArrayPropertiesDetail$statusSummary` is "A summary of the number of array job children in each available job status" (returned for parent array jobs). Recorded behavior for the lifecycle: a size-N array submitted with dependsOn=[{"type":"SEQUENTIAL"}] onto a compute environment whose capacity could run every child at once runs its children strictly one at a time in ascending index order; each child is addressable as `<arrayJobId>:<index>` by DescribeJobs. The child whose container exits non-zero ends `FAILED` with `container.exitCode` equal to the exact code the container exited with (Batch carries the container's own code back unchanged, not a Batch-authored substitute) and reports the awslogs stream its container wrote, holding the line printed before the exit. Because that child failed, every later index is never attempted: each ends `FAILED` with an empty `attempts` list, no `container.logStreamName` at all, and no `container.exitCode` (absent, since no container ran), and the group holds no log line from those indices. A non-array control job on the same definition/queue/role takes the success branch and reaches `SUCCEEDED` with `container.exitCode` 0 and its own stream; the parent array ends `FAILED`.

Emulator: nothing in the submission ever runs or settles. The scenario consumes the entire per-check budget polling and is killed — `Error: Check timed out after 60.0s` — before any graded assertion. So none of those observables is produced: the control job never reaches SUCCEEDED with exitCode 0, child index 0 never reaches FAILED and never reports its container's own exit code, no per-child awslogs stream exists, the parent never reaches a terminal status, and the must-be-absent facts for the later indices (empty `attempts`, no stream, absent `container.exitCode`) cannot be distinguished from "has not started yet" — which is precisely what makes the fail-fast blocking unverifiable. Which step stalls is not visible in the replay output. Hypothesis, from the sibling batch__logs issues above: array children (and placed container jobs generally) are never dispatched, so the array never terminates.

Why: a client modelling an ordered, fail-fast pipeline as a SEQUENTIAL array job relies on two guarantees — that the exit code of the step that failed comes back verbatim so the failure can be classified, and that no later step runs after a failure. Here it gets neither: any wait on the array or on a child hangs indefinitely, no retry/alerting logic keyed on `container.exitCode` can fire, and a blocked successor is indistinguishable from a pending one, so the ordering/fail-fast contract is entirely absent.

Fix: the array-job expansion and dispatch path of Batch's scheduler plus its SEQUENTIAL dependency gate and attempt-result propagation — spawn children as independently placeable jobs with their own `arrayProperties.index` and awslogs stream, release index i only once index i-1 is terminal (independently of free capacity), carry a non-zero container exit code into `container.exitCode` with the job `FAILED`, and on a predecessor failure terminate the remaining children `FAILED` with no attempt (empty `attempts`, no stream, absent exitCode) while the parent settles to FAILED inside a client-sized budget.

Traces: batch__logs.batch-sequential-array-child-failure-leaves-remaining-children-blocked (see Evidence; the 60 s budget, the array size 3, the exit code 7 and the 4-vCPU ceiling are this check's inputs, not the requirement).

## Evidence
[mismatch] batch__logs.batch-sequential-array-child-failure-leaves-remaining-children-blocked
  Error: Check timed out after 60.0s

Setup performed by the check: a run-scoped CloudWatch log group; a Fargate task-execution IAM role; a MANAGED/FARGATE compute environment with maxvCpus 4 (deliberately NOT the serialising constraint, against 0.25-vCPU children) and an ENABLED queue, both polled to VALID; one job definition whose command is `sh -c 'echo BEGIN=$AWS_BATCH_JOB_ARRAY_INDEX; if [ "$AWS_BATCH_JOB_ARRAY_INDEX" = "0" ]; then exit 7; fi; echo END=$AWS_BATCH_JOB_ARRAY_INDEX'` with awslogs logging into that group; then SubmitJob twice — once plain (the control job) and once with arrayProperties={"size":3}, dependsOn=[{"type":"SEQUENTIAL"}].

Expected (AWS):
  - control job SUCCEEDED, container.exitCode == 0, container.logStreamName present and holding its `END=` line;
  - child `<arrayJobId>:0` FAILED with container.exitCode == 7 (the container's own code, unchanged) and a stream holding `BEGIN=0`;
  - children `<arrayJobId>:1` and `:2` FAILED with `attempts` == [], no container.logStreamName, and container.exitCode absent;
  - ListJobs still enumerates all 3 children; the parent array ends FAILED;
  - the log group holds exactly the two streams of the containers that ran, and no `BEGIN=1`, `BEGIN=2` or `END=0` line anywhere.

Actual (emulator): no graded assertion is reached at all. The check is killed at the per-check budget (`Check timed out after 60.0s`) with no verdict on any observable above: no job in the submission — control job or any array child — reaches a terminal JobStatus, no exit code is carried back, and no per-child log stream ever appears.

Suite context: total 249/299 (83.3%); service `batch__logs` 6/10 (60%), 4 failed, three of them OWNED by existing issues and skipped; this one is marked neither ALREADY FILED nor OWNED.

## Steps to Reproduce
1. Clone the repo and boot the emulator built from that checkout.
2. Create a CloudWatch Logs log group and an IAM ECS task-execution role (trust ecs-tasks.amazonaws.com, AmazonECSTaskExecutionRolePolicy attached).
3. Create a MANAGED/FARGATE compute environment with computeResources.maxvCpus=4 and poll it to VALID; create an ENABLED job queue over it and poll to VALID.
4. aws batch register-job-definition --type container --platform-capabilities FARGATE --container-properties '{"image":"<busybox>","command":["sh","-c","echo BEGIN=$AWS_BATCH_JOB_ARRAY_INDEX; if [ \"$AWS_BATCH_JOB_ARRAY_INDEX\" = \"0\" ]; then exit 7; fi; echo END=$AWS_BATCH_JOB_ARRAY_INDEX"],"resourceRequirements":[{"type":"VCPU","value":"0.25"},{"type":"MEMORY","value":"512"}],"networkConfiguration":{"assignPublicIp":"ENABLED"},"logConfiguration":{"logDriver":"awslogs","options":{"awslogs-group":"<group>","awslogs-region":"<region>","awslogs-stream-prefix":"batch"}},"executionRoleArn":"<role-arn>"}'
5. aws batch submit-job --job-name control --job-queue <jq> --job-definition <jd>
6. aws batch submit-job --job-name seq --job-queue <jq> --job-definition <jd> --array-properties size=3 --depends-on type=SEQUENTIAL
7. Poll `aws batch describe-jobs --jobs <controlId> <arrayJobId> <arrayJobId>:0 <arrayJobId>:1 <arrayJobId>:2` until terminal: nothing settles within the run budget. The control job never reaches SUCCEEDED/exitCode 0; `<arrayJobId>:0` never reaches FAILED and never reports container.exitCode 7; `:1`/`:2` never reach FAILED, so their never-attempted guarantees (empty attempts, no logStreamName, absent exitCode) cannot be asserted.
8. `aws logs describe-log-streams --log-group-name <group>` / `get-log-events`: no stream is ever written, so the "only the containers that ran wrote streams" absence check is ungradeable. In AWS all four jobs settle, `:0` returns exitCode 7 with a `BEGIN=0` line, and `:1`/`:2` are FAILED with no attempt and no stream.
