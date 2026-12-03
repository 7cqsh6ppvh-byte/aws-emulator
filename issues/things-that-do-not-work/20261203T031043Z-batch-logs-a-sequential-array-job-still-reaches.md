Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: batch__logs.batch-sequential-array-children-run-one-at-a-time-in-index-order
Issue-Key: batch__logs.batch-sequential-array-children-run-one-at-a-time-in-index-order|_paginate#6|Timeout|return out
Issue-Commit: 24963265d9fa41232d6f07cd14d95922ae196b54

# batch__logs: a SEQUENTIAL array job still reaches no verdict — the 3-child array never settles, so children are never executed in index order

> _Note: this issue was identified against the code base at commit `24963265d9fa41232d6f07cd14d95922ae196b54`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
SubmitJob

## Description
One net-new root cause, grounded in the only failing check under `### batch__logs` that the suite marks neither ALREADY FILED nor OWNED (the other three batch__logs failures are OWNED by existing issues and were skipped).

Related open issues, named here because none of them carries this check's replay key and the suite therefore does not mark it OWNED — an open issue that looks similar does not cover it: 20261130T122116Z-batch-logs-a-sequential-array-job-s-index.md (same scenario, recorded against an earlier commit with a different failure signature — a timeout inside the group-settled wait, not a bare per-check timeout), 20261202T015042Z-batch-logs-a-sequential-array-job-s-failing.md, 20261130T192916Z-batch-logs-a-sequential-array-job-s-failure.md, 20261124T031653Z-batch-logs-in-a-sequential-array-job-no.md and 20261104T041055Z-batch-logs-array-job-submission-is-unimplemented-and.md all describe array children that never execute. The net-new fact this check grades, and that none of them grades, is the SEQUENTIAL serialisation ORDER between consecutive children on capacity that would have allowed them to overlap.

=== Cause 1 of 1: an array job submitted with arrayProperties.size=3 and dependsOn=[{type: SEQUENTIAL}] never settles, so neither the children's execution nor their one-at-a-time index ordering is ever observable ===
AWS: Smithy (com.amazonaws.batch): SubmitJob takes arrayProperties (ArrayProperties$size) and dependsOn (JobDependency$type, enum value SEQUENTIAL); JobDetail$arrayProperties reports a parent's statusSummary and a child's own index; JobTimeout's documentation states that for array jobs the timeout applies to the child jobs and not to the parent, i.e. children are independently run jobs. The model does not state the ordering semantics, so for the lifecycle itself this is recorded behavior only: an array of size 3 submitted with dependsOn=[{"type":"SEQUENTIAL"}] onto a compute environment with ample capacity (maxvCpus 4 against three 0.25-vCPU children) runs its children strictly one after another in ascending index order. The parent reaches SUCCEEDED with arrayProperties.statusSummary.SUCCEEDED equal to the array size; ListJobs enumerates exactly the children as <arrayJobId>:<index> for every index in the array; each child reports status SUCCEEDED, container.exitCode 0 and arrayProperties.index equal to its own index, and each child has its own awslogs stream holding exactly that child's own lines with $AWS_BATCH_JOB_ARRAY_INDEX expanded to its index; and child i's first log line is timestamped no earlier than child i-1's last log line even though capacity would have permitted overlap.
Emulator: the scenario produces no answer at all — the replay reports `Check timed out after 60.0s`, the whole per-check budget consumed before any graded assertion. None of those facts is produced: not the parent's terminal status or statusSummary, not the enumeration of the children, not per-child SUCCEEDED / exitCode 0 / index, not the per-child awslogs streams, and not the ordering comparison between consecutive children's log timestamps. Which step stalls is not visible in the replay output. Hypothesis, from the sibling open issues named above: no array child is dispatched at all, so the array never reaches a terminal state and the wait cannot end.
Why: array jobs are Batch's primary fan-out primitive, and SEQUENTIAL is its only in-array ordering guarantee. A client that fans work out across indices gets nothing usable: the parent never settles so any wait on the array hangs until the client's own timeout, no per-child log stream exists to read, and a pipeline that relies on child i-1 finishing before child i starts is silently given no ordering at all.
Fix: Batch's array-job expansion and dispatch path together with the SEQUENTIAL dependency gate — children must be spawned as independently placeable jobs carrying their own arrayProperties.index and their own awslogs stream, the gate must release child i only once child i-1 is terminal (independently of available capacity), and the parent's arrayProperties.statusSummary and terminal status must follow the children, all settling inside a client-sized budget.
Traces: batch__logs.batch-sequential-array-children-run-one-at-a-time-in-index-order.

## Evidence
[mismatch] batch__logs.batch-sequential-array-children-run-one-at-a-time-in-index-order
    Error: Check timed out after 60.0s
    Setup: a run-scoped CloudWatch log group; an ECS task-execution role; a MANAGED/FARGATE compute environment with maxvCpus 4 (deliberately NOT the serialising constraint) and an ENABLED queue over it, both polled to VALID; a job definition whose container echoes BEGIN=$AWS_BATCH_JOB_ARRAY_INDEX, sleeps, then echoes END=$AWS_BATCH_JOB_ARRAY_INDEX with 0.25 VCPU / 512 MEMORY and the awslogs driver pointed at that group; SubmitJob(arrayProperties={"size": 3}, dependsOn=[{"type": "SEQUENTIAL"}]).
    Expected (AWS): parent SUCCEEDED with arrayProperties.statusSummary.SUCCEEDED == 3; ListJobs enumerates exactly <arrayJobId>:0, :1, :2; each child SUCCEEDED with container.exitCode == 0 and arrayProperties.index == i; three distinct awslogs streams each holding exactly ["BEGIN=i", "END=i"]; and for i in 1..2, BEGIN=i's timestamp >= END=(i-1)'s timestamp.
    Actual: no graded assertion is reached at all — the check is killed at the 60 s per-check budget with no verdict on any of those observables.

Suite context: service heading `batch__logs` 6/10 (60%), 4 failed; three of those are OWNED (batch-container-memory-limit-kills-job-before-completion-marker, batch-maxvcpus-cap-holds-second-job-runnable-then-runs-it, batch-sequential-array-child-failure-leaves-remaining-children-blocked) and this one is unowned and not ALREADY FILED.

## Steps to Reproduce
1. Clone the repo and boot the emulator built from that checkout.
2. Create a CloudWatch log group, an ECS task-execution role, a MANAGED/FARGATE compute environment with maxvCpus 4 and an ENABLED job queue over it; poll both to status VALID.
3. aws batch register-job-definition --type container --platform-capabilities FARGATE --container-properties '{"image":"<busybox>","command":["/bin/sh","-c","echo BEGIN=$AWS_BATCH_JOB_ARRAY_INDEX; sleep 15; echo END=$AWS_BATCH_JOB_ARRAY_INDEX"],"resourceRequirements":[{"type":"VCPU","value":"0.25"},{"type":"MEMORY","value":"512"}],"logConfiguration":{"logDriver":"awslogs","options":{"awslogs-group":"<group>"}},"executionRoleArn":"<role>"}'
4. aws batch submit-job --job-name seq --job-queue <jq> --job-definition <jd> --array-properties size=3 --depends-on type=SEQUENTIAL
5. Poll aws batch describe-jobs --jobs <arrayJobId>: the parent never settles to SUCCEEDED with arrayProperties.statusSummary.SUCCEEDED=3, and aws batch list-jobs --array-job-id <arrayJobId> --job-status <each status> never enumerates three terminal children.
6. For each expected child <arrayJobId>:i, read container.logStreamName from DescribeJobs and aws logs get-log-events: no stream holds ["BEGIN=i","END=i"], so the ordering comparison (BEGIN=i at or after END=(i-1)) can never be made. The whole scenario is killed at the 60 s per-check budget with no verdict.
