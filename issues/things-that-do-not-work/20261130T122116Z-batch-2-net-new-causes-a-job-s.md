Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: batch.job-attempt-duration-timeout-terminates-running-job batch.job-timeout-attribute-triggers-timeout-failure batch.compute-environment-disabled-withholds-placement-until-reenabled
Issue-Shape-Id: com.amazonaws.batch#AWSBatchV20160810
Issue-Key: batch.job-attempt-duration-timeout-terminates-running-job|run#18|AssertionError|raise AssertionError(
Issue-Key: batch.job-timeout-attribute-triggers-timeout-failure|run#16|AssertionError|assert running["status"] == "RUNNING", f"job never reached RUNNING before terminating: {running['status']}/{running.get('statusReason')}"
Issue-Key: batch.compute-environment-disabled-withholds-placement-until-reenabled|run#17|Timeout|_assert_withheld(
Issue-Commit: 4c915e7c98483b03b4f6c3ff0e014374c858ae6d

# batch: 2 net-new causes — a job's attemptDurationSeconds fires before the attempt ever runs (job never observable RUNNING, straight to FAILED), and the DISABLED/re-ENABLED compute-environment withholding lifecycle never settles

> _Note: this issue was identified against the code base at commit `4c915e7c98483b03b4f6c3ff0e014374c858ae6d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
SubmitJob

## Description
Two net-new root causes in AWS Batch's container job plane, grounded in the three failing checks the suite lists under `### batch` that are marked neither ALREADY FILED nor OWNED (the other surviving batch failures share a separate IAM-catalog cause, filed alongside this issue). Both causes must be closed before this issue is submitted.

=== Cause 1 of 2: timeout.attemptDurationSeconds is enforced without an attempt — the job is answered FAILED "Job attempt duration exceeded timeout" and is never observable RUNNING ===
AWS: Smithy (com.amazonaws.batch) JobTimeout$attemptDurationSeconds: "The job timeout time (in seconds) that's measured from the job attempt's startedAt timestamp. After this time passes, Batch terminates your jobs if they aren't finished. The minimum value for the timeout is 60 seconds." JobDetail$startedAt is "when the job transitioned from the STARTING state to the RUNNING state", JobDetail$stoppedAt "when the job transitioned from the RUNNING state to a terminal state", and JobDetail$isTerminated indicates a job Batch terminated. So for a FARGATE job whose container command is `sleep 600` and whose timeout is attemptDurationSeconds=60 (set on SubmitJob or carried by the job definition), AWS walks the job through RUNNABLE/STARTING to RUNNING with a startedAt, lets the attempt run, and only then forces it to FAILED with isTerminated=true and a statusReason attributing the stop to the attempt timeout — stoppedAt - startedAt lands near 60 s and well short of the container's own 600 s.
Emulator: the job is never observable in RUNNING at all. Both checks poll DescribeJobs (every 5-6 s, with 360-480 s of budget) for the first of RUNNING/FAILED/SUCCEEDED and read FAILED, with statusReason "Job attempt duration exceeded timeout" — i.e. the attempt timeout is evaluated against something other than an attempt's elapsed RUNNING time, and no attempt is ever run or recorded, so startedAt/stoppedAt cannot bracket a 60 s run. Hypothesis: the deadline is computed at submit/placement time and the job is retired by the same pass that would have placed it, giving the attempt zero duration. The statusReason text is also emulator-authored: AWS's statusReason for this class names the attempt timeout in AWS's own wording (the model documents the statusReason value set for placement/misconfiguration classes, and the timeout class is not "Job attempt duration exceeded timeout"); its only variable parts are the job's own configured limit, never a per-run id or clock value.
Why: a client that sets attemptDurationSeconds as a safety net gets its work killed instead of run — the job never executes a single attempt, so no container output, exit code, log stream or side effect is ever produced, while the status word and reason make it look as though a real run overran its limit. Conversely, no client can distinguish "my job overran" from "my job was never placed": the two are reported identically. Any orchestration that waits for RUNNING before attaching to logs or for a bounded run before retrying is broken.
Fix: the attempt lifecycle and timeout enforcement in Batch's job state machine (the scheduler that moves SUBMITTED->RUNNABLE->STARTING->RUNNING and the timeout sweep that terminates an over-running attempt), not SubmitJob's validation: the timeout must be armed from the attempt's startedAt and must only fire against a job that is in RUNNING, and a timed-out job must carry isTerminated=true, exactly one attempt, a startedAt, and a stoppedAt about attemptDurationSeconds later. Related: fixed issue 20261119T015949Z-batch-2-net-new-causes-timeout-attemptdurationseconds-is.md asked for this timeout to be enforced at all and the enforcement has now over-corrected to firing with no attempt; open issue 20261127T024408Z-batch-logs-a-job-s-timeout-attemptdurationseconds-is.md records the older opposite symptom (the container ran to completion and the job ended SUCCEEDED), and open issue 20261126T012211Z-batch-5-net-new-causes-a-running-job.md covers a RUNNING job's duration collapsing — neither carries these two checks, and what is net-new here is a timeout that fires while the job has never been RUNNING.
Traces: batch.job-attempt-duration-timeout-terminates-running-job, batch.job-timeout-attribute-triggers-timeout-failure.

=== Cause 2 of 2: the DISABLED-compute-environment withholding and re-ENABLE release lifecycle never settles — the scenario reaches no verdict inside the per-check budget ===
AWS: recorded behavior only (the model states no placement-timing rule; UpdateComputeEnvironment carries state ENABLED/DISABLED and DescribeComputeEnvironments reports state and status as independent fields). Recorded behavior: with two identically wired FARGATE compute environments, one ENABLED and one DISABLED, each fronted by its own ENABLED job queue, the job submitted to the queue over the DISABLED compute environment stays in RUNNABLE with no `attempts` and no `startedAt` for the whole observation window, while the identical control job on the ENABLED twin is placed (its container reports a taskArn at STARTING) and reaches SUCCEEDED; the DISABLED compute environment still reports state DISABLED / status VALID at the end of the window; and UpdateComputeEnvironment(state=ENABLED) releases the ALREADY-submitted job with no re-submission, which then records exactly one attempt with a taskArn, a startedAt later than the control's stoppedAt, and SUCCEEDED.
Emulator: the scenario produces no answer at all — the check is killed with "Check timed out after 60.0s", so none of those observables is graded and the replay output does not say which step stalls. What the scenario waits on, in order: the IAM execution role readable, a run-scoped VPC/subnet/default-SG, both compute environments polled VALID, both queues polled VALID, the control job placed with a container.taskArn, a sampled absence window over the withheld job, the control job terminal SUCCEEDED, the re-enabled compute environment settling ENABLED/VALID, and the released job terminal SUCCEEDED. Hypothesis: the stall is the control job's run — open issue 20261109T161717Z-batch-3-net-new-causes-tag-untag-204.md records that a Fargate job never reaches SUCCEEDED — but that issue does not carry this check and the timeout alone does not identify the step, so it is labelled a hypothesis.
Why: the compute environment's ENABLED/DISABLED state is the documented switch for withholding placement, and it is unobservable here: a client cannot confirm that disabling a compute environment stops new work (so it cannot drain one safely), cannot confirm that a withheld job stays RUNNABLE without attempts rather than failing, and cannot rely on re-enabling releasing the work it already submitted. The whole scenario must settle in a client-sized budget; an emulator that never settles is indistinguishable from one that silently drops the job.
Fix: the compute-environment state/placement path and the job-run settling in Batch's scheduler (placement eligibility keyed on the compute environment's state, and the run/termination of a placed FARGATE job), so that the withheld job rests in RUNNABLE with no attempt, the control job completes promptly, and UpdateComputeEnvironment(state=ENABLED) re-arms the resting job without re-submission.
Traces: batch.compute-environment-disabled-withholds-placement-until-reenabled.

## Evidence
Cause 1:
  [mismatch] batch.job-attempt-duration-timeout-terminates-running-job
    Setup: FARGATE compute environment + ENABLED queue (both VALID); RegisterJobDefinition(type=container, platformCapabilities=[FARGATE], containerProperties.image=public.ecr.aws/docker/library/busybox:1.36, command=["sleep","600"], 0.25 VCPU / 512 MEMORY); SubmitJob(..., timeout={"attemptDurationSeconds": 60}).
    Expected: DescribeJobs reports status RUNNING with a startedAt, then FAILED with a statusReason naming the attempt timeout, 30 s <= (stoppedAt - startedAt) < 300 s.
    Actual: File "run.py", line 461, in <lambda> ... AssertionError: job never reached RUNNING (a precondition for this test), got FAILED: Job attempt duration exceeded timeout

  [mismatch] batch.job-timeout-attribute-triggers-timeout-failure
    Setup: same wiring; RegisterJobDefinition(..., image=public.ecr.aws/amazonlinux/amazonlinux:2023, command=["/bin/sh","-c","sleep 600"], 1 VCPU / 2048 MEMORY, timeout={"attemptDurationSeconds": 60}); SubmitJob with no timeout override.
    Expected: RUNNING first (polled every 6 s for up to 360 s), then FAILED with isTerminated=true, a timeout statusReason, and 55 s <= (stoppedAt - startedAt) < 300 s.
    Actual: AssertionError: job never reached RUNNING before terminating: FAILED/Job attempt duration exceeded timeout

In both, the first non-queued status DescribeJobs ever reports is FAILED, with statusReason "Job attempt duration exceeded timeout" and no attempt recorded — the 600 s container is never run.

Cause 2:
  [mismatch] batch.compute-environment-disabled-withholds-placement-until-reenabled
    Error: Check timed out after 60.0s
    Setup: run-scoped ECS task-execution role; run-scoped VPC with one public subnet and that VPC's default SG; two MANAGED/FARGATE compute environments (state=ENABLED and state=DISABLED) each polled to status VALID; one ENABLED queue per compute environment polled VALID; one FARGATE job definition; a job submitted to the DISABLED-backed queue and an identical control job to the ENABLED-backed queue.
    Expected: control job placed with container.taskArn then SUCCEEDED; the withheld job sampled >= 3 times over the calibrated window, each sample RUNNABLE with no attempts and no startedAt; the withholding compute environment still state DISABLED; after UpdateComputeEnvironment(state=ENABLED) the same job reaches SUCCEEDED with exactly 1 attempt carrying a taskArn and startedAt >= the control's stoppedAt.
    Actual: no graded assertion at all — the whole per-check budget is consumed with no answer (Check timed out after 60.0s).

Suite context: total 247/299 (82.6%); service `batch` 215/254 (85%), 39 failed (4 OWNED, 32 sharing the IAM-catalog cause filed separately, these 3 here).

## Steps to Reproduce
Cause 1:
1. Clone the repo and boot the emulator built from that checkout.
2. Create a MANAGED FARGATE compute environment and an ENABLED job queue over it; wait for both to report status VALID.
3. aws batch register-job-definition --type container --platform-capabilities FARGATE --container-properties '{"image":"public.ecr.aws/docker/library/busybox:1.36","command":["sleep","600"],"executionRoleArn":"<role>","resourceRequirements":[{"type":"VCPU","value":"0.25"},{"type":"MEMORY","value":"512"}],"networkConfiguration":{"assignPublicIp":"ENABLED"}}'
4. aws batch submit-job --job-name t --job-queue <jq> --job-definition <jd> --timeout attemptDurationSeconds=60
5. Poll `aws batch describe-jobs --jobs <jobId>` every 5 s: the job is never reported RUNNING; it is reported FAILED with statusReason "Job attempt duration exceeded timeout", with no attempts entry and no startedAt/stoppedAt bracketing a ~60 s run. Expected: RUNNING with a startedAt, then FAILED ~60 s later with isTerminated=true and one attempt.
6. Repeat with the timeout declared on the job definition instead of on SubmitJob (batch.job-timeout-attribute-triggers-timeout-failure): same outcome.

Cause 2:
1. Create two identically wired MANAGED/FARGATE compute environments, one with state=ENABLED and one with state=DISABLED; poll both to status VALID.
2. Create one ENABLED job queue in front of each; poll both to VALID. Register one FARGATE job definition.
3. Submit the same job to each queue. Expected: the job on the DISABLED-backed queue stays RUNNABLE with no attempts and no startedAt while the control job on the ENABLED-backed queue is placed (container.taskArn) and reaches SUCCEEDED.
4. aws batch update-compute-environment --compute-environment <disabled-ce> --state ENABLED, then poll the already-submitted job: expected SUCCEEDED with exactly one attempt carrying a taskArn and startedAt >= the control's stoppedAt.
5. Observed: the scenario never settles — the check is killed at the 60 s budget with no verdict on any of those observables.
