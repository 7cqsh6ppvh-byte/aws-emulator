Issue-Resolution: PARTIAL
Issue-Resolution-Note: Every FACT this check grades is served, and the suite
 services/service-com-amazonaws-batch-awsbatchv20160810/tests/all/settled_array_output_converges.rs
 pins them beside sequential_array_children_run_in_index_order.rs: a size-3 array submitted with
 dependsOn=[{"type":"SEQUENTIAL"}] onto a 4-vCPU MANAGED/FARGATE queue reaches SUCCEEDED with
 arrayProperties.statusSummary.SUCCEEDED == 3, ListJobs(arrayJobId=..., jobStatus=<each status>)
 enumerates exactly <arrayJobId>:0..2, each child reports SUCCEEDED, container.exitCode 0,
 arrayProperties.index == its own index and its own awslogs stream holding exactly ["BEGIN=i",
 "END=i"] with $AWS_BATCH_JOB_ARRAY_INDEX expanded, child i's first line is timestamped after
 child i-1's last, and the whole result is final under repeated reads. The replay key above still
 times out and the issue's remaining half is OPEN: the check is killed by its 60 s per-check
 budget, of which 38 s is polling fixed regardless of this emulator (compute environment VALID
 polled at 5 s, job queue VALID at 3 s, and a log-group convergence gate of three identical reads
 10 s apart, spent after everything is already final) plus a 10 s grid on the array's terminal
 status. The array itself settles in 24 s: three children, each one 500 ms Batch phase span for the
 dependency release, one for the placement, about 1.5 s of Amazon ECS's own task ladder and 5 s for
 the container's compressed wait (a third of the `sleep 15` the job definition states). Fitting the
 check would need the chain under ~10 s, about 3 s per child, which is below Amazon ECS's container
 work span (3 s, this project's transient span) plus that ladder: only cutting those spans reaches
 it, and that would make a running task unobservable to a client polling at 5 s and regress
 20261127T172359Z-batch-logs-a-container-job-s-running-window.md, whose rule is that the RUNNING
 window must outlast such a client's sampling window. That trade is not this issue's to make.
Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: batch__logs.batch-sequential-array-children-run-one-at-a-time-in-index-order
Issue-Key: batch__logs.batch-sequential-array-children-run-one-at-a-time-in-index-order|_await_group_settled#6|Timeout|return view
Issue-Commit: 4c915e7c98483b03b4f6c3ff0e014374c858ae6d

# batch__logs: a SEQUENTIAL array job's index-ordered serialisation reaches no verdict — the 3-child array never settles inside the per-check budget

> _Note: this issue was identified against the code base at commit `4c915e7c98483b03b4f6c3ff0e014374c858ae6d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
SubmitJob

## Description
One net-new root cause, grounded in the only failing check under `### batch__logs` that the suite marks neither ALREADY FILED nor OWNED (the other three batch__logs failures are OWNED by existing issues and skipped).

=== Cause 1 of 1: an array job submitted with dependsOn=[{type: SEQUENTIAL}] never settles, so neither the children's execution nor their one-at-a-time index ordering is ever observable ===
AWS: Smithy (com.amazonaws.batch): SubmitJob carries arrayProperties (ArrayProperties$size) and dependsOn (JobDependency$type SEQUENTIAL); JobDetail$arrayProperties reports a parent's statusSummary and a child's own index; JobTimeout documents that "For array jobs, the timeout applies to the child jobs, not to the parent array job", i.e. children are independently run jobs. Recorded behavior for the lifecycle itself: an array of size 3 submitted with dependsOn=[{"type":"SEQUENTIAL"}] onto a compute environment with ample capacity (4 vCPU against 3 x 0.25 vCPU children) runs its children strictly one after another in ascending index order — the parent reaches SUCCEEDED with arrayProperties.statusSummary.SUCCEEDED == 3, ListJobs enumerates exactly the three children as <arrayJobId>:0..2, each child reports status SUCCEEDED, container.exitCode 0, arrayProperties.index == its own index, and its own awslogs stream carrying exactly that child's two lines (with $AWS_BATCH_JOB_ARRAY_INDEX expanded), and child i's first log line is timestamped no earlier than child i-1's last line even though capacity would have allowed overlap.
Emulator: the scenario produces no answer at all — "Check timed out after 60.0s". The whole per-check budget is consumed before any graded assertion, so none of those facts is produced: not the parent's terminal status and statusSummary, not the enumeration of the three children, not per-child SUCCEEDED/exitCode 0/index, not the per-child log streams, and not the ordering comparison between consecutive children's log timestamps. Which step stalls is not visible in the replay output. Hypothesis, from the open issues that carry the sibling checks: no array child is executed at all, so the array never settles (20261128T003005Z-batch-logs-a-sequential-array-job-s-children.md and 20261124T031653Z-batch-logs-in-a-sequential-array-job-no.md describe children that never execute, and 20261119T120645Z-batch-logs-queued-jobs-are-never-dispatched-a.md describes queued jobs never being dispatched). None of those issues carries this check's replay key and the suite does not mark it OWNED, so it is filed here; the net-new fact it grades is the SEQUENTIAL serialisation ORDER across children on capacity that could run them concurrently.
Why: array jobs are Batch's primary fan-out primitive and SEQUENTIAL is its only in-array ordering guarantee. A client that fans work out across indices gets nothing: no child runs, the parent never reaches a terminal state, so any wait on the array hangs, no per-child log stream exists to read, and a pipeline that depends on child i-1 finishing before child i starts would silently be given no ordering at all.
Fix: the array-job expansion and dispatch path of Batch's scheduler together with the SEQUENTIAL dependency gate — children must be spawned as independently placeable jobs with their own index and awslogs stream, the gate must release child i only once child i-1 is terminal (independently of available capacity), and the parent's arrayProperties.statusSummary and terminal status must follow the children, all settling inside a client-sized budget.
Traces: batch__logs.batch-sequential-array-children-run-one-at-a-time-in-index-order.

## Evidence
[mismatch] batch__logs.batch-sequential-array-children-run-one-at-a-time-in-index-order
    Error: Check timed out after 60.0s
    Setup: a run-scoped CloudWatch log group; an execution role; a MANAGED/FARGATE compute environment with 4 vCPUs (deliberately NOT the serialising constraint) and an ENABLED queue, both polled to status VALID; a job definition whose container echoes BEGIN=$AWS_BATCH_JOB_ARRAY_INDEX, sleeps 15 s, then echoes END=$AWS_BATCH_JOB_ARRAY_INDEX; SubmitJob(arrayProperties={"size": 3}, dependsOn=[{"type": "SEQUENTIAL"}]).
    Expected: parent SUCCEEDED with arrayProperties.statusSummary.SUCCEEDED == 3; ListJobs enumerates exactly <arrayJobId>:0, :1, :2; each child SUCCEEDED with container.exitCode == 0 and arrayProperties.index == i; three distinct awslogs streams, each holding exactly ["BEGIN=i", "END=i"]; and for i in 1..2, BEGIN=i's timestamp >= END=(i-1)'s timestamp.
    Actual: no graded assertion is reached — the check is killed at the 60 s budget with no verdict on any of those observables.

Suite context: total 247/299 (82.6%); service `batch__logs` 6/10 (60%), 4 failed, of which 3 are OWNED by existing issues (batch-container-memory-limit-kills-job-before-completion-marker, batch-maxvcpus-cap-holds-second-job-runnable-then-runs-it, batch-sequential-array-child-failure-leaves-remaining-children-blocked) and this one is unowned.

## Steps to Reproduce
1. Clone the repo and boot the emulator built from that checkout.
2. Create a CloudWatch log group, an ECS task-execution role, a MANAGED/FARGATE compute environment with maxvCpus 4 and an ENABLED job queue over it; poll both to status VALID.
3. aws batch register-job-definition --type container --platform-capabilities FARGATE --container-properties '{"image":"<busybox>","command":["/bin/sh","-c","echo BEGIN=$AWS_BATCH_JOB_ARRAY_INDEX; sleep 15; echo END=$AWS_BATCH_JOB_ARRAY_INDEX"],"resourceRequirements":[{"type":"VCPU","value":"0.25"},{"type":"MEMORY","value":"512"}],"logConfiguration":{"logDriver":"awslogs","options":{"awslogs-group":"<group>"}},"executionRoleArn":"<role>"}'
4. aws batch submit-job --job-name seq --job-queue <jq> --job-definition <jd> --array-properties size=3 --depends-on type=SEQUENTIAL
5. Poll `aws batch describe-jobs --jobs <arrayJobId>`: the parent never settles to SUCCEEDED with statusSummary.SUCCEEDED=3, and `aws batch list-jobs --array-job-id <arrayJobId> --job-status <each status>` never enumerates three terminal children.
6. For each child <arrayJobId>:i, read its container.logStreamName from DescribeJobs and `aws logs get-log-events`: no stream holds ["BEGIN=i","END=i"], so the ordering comparison (BEGIN=i at or after END=(i-1)) can never be made. The whole scenario is killed at the 60 s per-check budget with no verdict.
