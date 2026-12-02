Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: iot.job-retry-requeues-failed-execution-but-not-rejected-one
Issue-Key: iot.job-retry-requeues-failed-execution-but-not-rejected-one|_wait_until#15|Timeout|time.sleep(2)
Issue-Commit: e872ed9eb1f271d5f2fbfed6f8bd1c1b9078e778

# iot: a job retry OVERWRITES the failed attempt instead of recording a new one, so a thing's FAILED attempt disappears and no second (QUEUED, retryAttempt=1) attempt is ever listed

> _Note: this issue was identified against the code base at commit `e872ed9eb1f271d5f2fbfed6f8bd1c1b9078e778`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListJobExecutionsForThing

## Description
Cause 1 of 1: a job whose `jobExecutionsRetryConfig` covers a device-reported failure re-queues the SAME execution record in place, so the failed attempt is destroyed and the retry is not an additional attempt. The check `iot.job-retry-requeues-failed-execution-but-not-rejected-one` therefore polls `ListJobExecutionsForThing` forever for the two attempts AWS shows and reaches no verdict (the harness kills it at 60s).

AWS: `iot` CreateJob takes `jobExecutionsRetryConfig.criteriaList[].{failureType,numberOfRetries}` (Smithy: `RetryCriteria.failureType` -> `RetryableFailureType` = FAILED | TIMED_OUT | ALL — REJECTED is deliberately NOT a retryable failure type; `RetryCriteria.numberOfRetries` @range 0..10). A thing's execution that finishes in a covered failure is handed to the device AGAIN as a further ATTEMPT: `ListJobExecutionsForThing(thingName, jobId)` then reports the attempts the thing holds for that job — the one that finished FAILED, AND a new pending one carrying `jobExecutionSummary.retryAttempt = 1` (Smithy: `JobExecutionSummary.retryAttempt` — "The number that indicates how many retry attempts have been completed for this job on this device"). The failed attempt is NOT rewritten: once the retry succeeds the job reaches COMPLETED with `jobProcessDetails` counting the failed first attempt beside the succeeded retry (for a 2-thing job where one thing REJECTED and the other FAILED then SUCCEEDED on retry: numberOfRejectedThings=1, numberOfSucceededThings=1, numberOfFailedThings=1). A REJECTED execution is covered by NO retry criterion however the criterion is written (`ALL` included), so the rejecting thing keeps exactly one attempt, stays REJECTED, keeps its `statusDetails.detailsMap`, and the job is no longer pending for it. The model does not spell out the two-attempt listing — recorded behavior only for that part; the failureType catalog and the retryAttempt semantics are the model's.

Emulator: the retry settlement mutates the single stored record. `services/common/src/iot_job_rollout.rs` `settle_failed_execution` resolves the ONE record for (thing, job, executionNumber) and calls `record.requeue_for_retry(now)`, which (`services/common/src/iot_job_executions.rs`, `JobExecutionRecord::requeue_for_retry`) sets `status = QUEUED`, re-stamps `queued_at`, clears `started_at` and both timers, and increments `retry_attempt` and `version_number` ON THE FAILED RECORD. No second attempt record is inserted. Consequently, after the device reports FAILED on a job with `criteriaList=[{failureType: ALL, numberOfRetries: 1}]`, `ListJobExecutionsForThing` returns exactly ONE summary — status QUEUED, retryAttempt 1 — and the FAILED attempt no longer exists anywhere: `DescribeJobExecution` reports only QUEUED, and the thing contributes at most one terminal status to `jobProcessDetails`, so after the retry succeeds the completed job reports numberOfFailedThings=0 instead of 1. The REJECTED side is modelled correctly (`RetryCriterion::covers` returns false for REJECTED), so this is purely the requeue losing the attempt.

Why: a client that reads a thing's attempt history gets a false picture of the rollout. A fleet operator polling `ListJobExecutionsForThing` can never see that an attempt failed — the record it would read is silently rewritten to QUEUED — so retry diagnostics, per-attempt `statusDetails` and "which attempt am I on" logic all break; a client that waits for N+1 summaries (the shape AWS serves) waits forever. A completed job's `jobProcessDetails` under-reports numberOfFailedThings, so dashboards and abort/alerting logic built on those counts under-count failures for every retried execution.

Fix: the retry path of the shared job-execution state. `settle_failed_execution`'s requeue branch must INSERT a new attempt record for the (thing, job) pair — queued at `now`, `retryAttempt` = previous attempt's + 1, fresh startedAt/timers, its own executionNumber ordinal — and LEAVE the failed attempt's record terminal and readable, rather than calling the in-place `JobExecutionRecord::requeue_for_retry`. The store's per-(thing, job) lookups and quotas must then admit more than one attempt, the data-plane pending/next-execution reads must hand the device the newest pending attempt, and the control plane's `ListJobExecutionsForThing` / `DescribeJobExecution` / `jobProcessDetails` projections must report every attempt the thing holds (the terminal ones still counted).

Traces: iot.job-retry-requeues-failed-execution-but-not-rejected-one (mismatch, "Check timed out after 60.0s" — the wait for "a retry attempt for the FAILED execution" (len(summaries)==2 and last status QUEUED) never becomes true).

## Evidence
Failing check: iot.job-retry-requeues-failed-execution-but-not-rejected-one — verdict `mismatch`, detail `Check timed out after 60.0s`.

The check creates two things, creates a SNAPSHOT job targeting both with `jobExecutionsRetryConfig={"criteriaList":[{"failureType":"ALL","numberOfRetries":1}]}`, waits for both executions to be QUEUED (this succeeds), then reports REJECTED on one thing and IN_PROGRESS -> FAILED on the other via `iot-jobs-data` UpdateJobExecution (all succeed). It then polls `ListJobExecutionsForThing(thingName=<failing thing>, jobId=<job>, maxResults=50)` until two summaries exist with the last QUEUED.

Expected (AWS): two summaries for the failing thing — statuses ['FAILED', 'QUEUED'], the QUEUED one with jobExecutionSummary.retryAttempt == 1; one summary for the rejecting thing — ['REJECTED'] with statusDetails.detailsMap preserved; and after the retry is started and reported SUCCEEDED, DescribeJob reports status COMPLETED with jobProcessDetails (numberOfRejectedThings, numberOfSucceededThings, numberOfFailedThings) == (1, 1, 1).

Actual (emulator): the failing thing keeps exactly ONE summary, rewritten from FAILED to QUEUED with retryAttempt 1 — the FAILED attempt is gone. The poll can never reach len==2, so the check consumes its whole budget and is killed at 60s; nothing after the poll (the REJECTED-side assertions, the retry start, the COMPLETED job counts) is ever reached.

Code path (source of the divergence):
- services/service-com-amazonaws-iotjobsdataplane-iotlaserthingjobmanagerexternalservice/src/ops/update_job_execution.rs:494-513 — on a failure status it calls `service_common::iot_job_rollout::settle_failed_execution_of(...)`.
- services/common/src/iot_job_rollout.rs:287-319 — resolves the ONE record via `execution_index(thing_name, job_id, execution_number)` and, while retries remain, calls `record.requeue_for_retry(now); settled.requeued = true;`.
- services/common/src/iot_job_executions.rs:670-680 — `requeue_for_retry` mutates that record in place: `status = QUEUED`, `queued_at = now`, `started_at = None`, timers cleared, `retry_attempt += 1`, `version_number += 1`. No new attempt record is inserted anywhere.

## Steps to Reproduce
1. `iot CreateThing` two things, T_fail and T_reject.
2. `iot CreateJob` with jobId=J, targets=[arn(T_fail), arn(T_reject)], targetSelection=SNAPSHOT, document='{"operation":"calibrate"}', jobExecutionsRetryConfig={"criteriaList":[{"failureType":"ALL","numberOfRetries":1}]}.
3. Wait until `iot ListJobExecutionsForThing(thingName=T_fail, jobId=J)` reports one QUEUED summary.
4. Against the `iot-jobs-data` endpoint: `UpdateJobExecution(jobId=J, thingName=T_fail, status=IN_PROGRESS)` then `UpdateJobExecution(jobId=J, thingName=T_fail, status=FAILED, statusDetails={"cause":"download-interrupted"})`.
5. `iot ListJobExecutionsForThing(thingName=T_fail, jobId=J, maxResults=50)`.
   - AWS: TWO summaries — FAILED, and a QUEUED one with retryAttempt=1.
   - Emulator: ONE summary — QUEUED with retryAttempt=1; the FAILED attempt is gone (confirm with `iot DescribeJobExecution(jobId=J, thingName=T_fail)`, which reports QUEUED only).
6. `iot-jobs-data StartNextPendingJobExecution(thingName=T_fail)`, then `UpdateJobExecution(jobId=J, thingName=T_fail, status=SUCCEEDED)`; also `UpdateJobExecution(jobId=J, thingName=T_reject, status=REJECTED, statusDetails={"cause":"unsupported-hardware"})`.
7. `iot DescribeJob(jobId=J)` once COMPLETED.
   - AWS: jobProcessDetails numberOfRejectedThings=1, numberOfSucceededThings=1, numberOfFailedThings=1.
   - Emulator: the failed first attempt is not counted (numberOfFailedThings=0), because the record that held FAILED was overwritten by the requeue.
