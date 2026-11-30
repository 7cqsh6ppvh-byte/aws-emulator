Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: emr-serverless.list-job-runs-failed-filter-reports-raising-spark-script
Issue-Shape-Id: com.amazonaws.emrserverless#AwsToledoWebService
Issue-Key: emr-serverless.list-job-runs-failed-filter-reports-raising-spark-script|_await#17|AssertionError|raise AssertionError(f"{what} never reached {sorted(wanted)}; last read {value!r}")
Issue-Commit: 48bac69924cc69cdcebf86ea85a7631d09e9ac8a

# EMR Serverless: a job run submitted alongside another in-flight run of the same application never leaves SUBMITTED (regression of a fix claimed by 20261127T222636Z)

> _Note: this issue was identified against the code base at commit `48bac69924cc69cdcebf86ea85a7631d09e9ac8a`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetJobRun

## Description
One cause. Note on prior work: the fixed issue 20261127T222636Z-emr-serverless-6-net-new-root-causes-a.md claimed this exact behaviour as its "Cause 2 of 6" and is now marked fixed, yet the same check fails again with the identical assertion and the identical last-read state. The divergence is not a refusal (every call answers 200), so it is filed here as a live defect rather than as a reopened refusal; a fixer should treat that file's Cause 2 as not closed. The still-open issues 20261022T154846Z-emr-serverless-job-runs-are-recorded-but-never-executed.md, 20261024T013257Z-emr-serverless-job-runs-never-execute-the-submitted.md and 20261026T072046Z-emr-serverless-startjobrun-s-accepted-run-terminates-failed.md describe a run that DOES reach a terminal state (FAILED without executing) and therefore do not cover a run that reaches no terminal state at all.

Cause 1 of 1: when two job runs are submitted back-to-back to the same EMR Serverless application, the first run is read back as SUBMITTED on every GetJobRun poll for the whole wait budget and never transitions to any other JobRunState, so no terminal state is ever reached. Failing check: emr-serverless.list-job-runs-failed-filter-reports-raising-spark-script

AWS: Smithy model services/service-com-amazonaws-emrserverless-awstoledowebservice/smithy-model/com-amazonaws-emrserverless-awstoledowebservice.json (com.amazonaws.emrserverless#AwsToledoWebService). com.amazonaws.emrserverless#JobRunState enumerates SUBMITTED, PENDING, SCHEDULED, RUNNING, SUCCESS, FAILED, CANCELLING, CANCELLED, QUEUED; SUBMITTED is the entry state a run leaves as soon as it is placed, advancing through the non-terminal states (PENDING/SCHEDULED/QUEUED/RUNNING) to a terminal SUCCESS, FAILED or CANCELLED. com.amazonaws.emrserverless#JobRunSummary (and JobRun) mark both `state` -> JobRunState and `stateDetails` -> String256 @required, and `updatedAt` @required, i.e. the state is expected to move and to be re-reported. Two sparkSubmit runs started back-to-back on one CREATED application with autoStartConfiguration.enabled=true and maximumCapacity 8vCPU/32GB/200GB are both placed — serialised behind QUEUED if capacity requires — and both settle terminally: the run whose PySpark script completes settles SUCCESS and leaves its computed output under its S3 destination prefix, and the run whose script raises settles FAILED with stateDetails naming the driver's own exception type and message (here Python's RuntimeError and its text). Recorded behavior only for the pace of the intermediate transitions and for the exact stateDetails wording of a driver exception.
Emulator: GetJobRun(applicationId, jobRunId) for the first of the two submitted runs returns jobRun.state == 'SUBMITTED' on every poll until the client's 900 s budget is exhausted; no non-terminal or terminal transition ever occurs. StartJobRun answered 200 with a jobRunId for both runs, so nothing in the control-plane response signals that the run will never be scheduled. The check dies on "succeeding job never reached ['CANCELLED', 'FAILED', 'SUCCESS']; last read 'SUBMITTED'". Hypothesis: the run-lifecycle driver advances at most one run per application (or only advances a run under a condition the second concurrent submission does not satisfy), leaving the other run parked in the initial state with no transition pending.
Why: submitting more than one job run to an application is the normal use of EMR Serverless, and a client doing so hangs forever instead of receiving a verdict. There is no error and no timeout to branch on: a poller waiting for a terminal JobRunState, a Step Functions .sync task, an Airflow sensor or a shell driver all block until their own deadline and then report a timeout rather than the run's outcome. Everything keyed on a settled run is unreachable too: the ListJobRuns `states` filter can never be observed splitting SUCCESS from FAILED runs of one application, the FAILED summary's stateDetails never carries the driver exception AWS puts there, and the succeeding run's S3 output is never written.
Fix: the job-run scheduler / lifecycle state machine in the emr-serverless ops layer that advances a run behind StartJobRun and is read by GetJobRun / ListJobRuns — every accepted run of an application must be advanced out of SUBMITTED (concurrently, or serialised through QUEUED) to a terminal state, rather than only one run per application being driven; and the terminal FAILED stateDetails must report the driver's own exception type and message.
Traces: emr-serverless.list-job-runs-failed-filter-reports-raising-spark-script (AssertionError raised in the check's `_await` helper while polling the succeeding run's state).

## Evidence
Replay of simparity-behavioral-aws-v1 against this checkout: 52/56 passed (92.9%), 3 mismatched, 1 errored. Per-service: emr-serverless 51/52 (98%), 1 failed. The other three failures (athena__emr-serverless__glue__s3 x1, cloudformation__emr-serverless x2) are OWNED by open issues and are not part of this issue.

[mismatch] emr-serverless.list-job-runs-failed-filter-reports-raising-spark-script
  check_emr_serverless_list_job_runs_failed_filter_reports_raising_spark_script.py line 84:
    good_state = _await(ctx, lambda: state_of(good_id), _TERMINAL, "succeeding job", _JOB_DEADLINE_S)
  -> line 203 in _await:
    AssertionError: succeeding job never reached ['CANCELLED', 'FAILED', 'SUCCESS']; last read 'SUBMITTED'

Expected (AWS): both runs submitted to the one application leave SUBMITTED and settle terminally within the poll budget — the completing script's run SUCCESS (with its computed sum written under s3://<bucket>/out/good/), the raising script's run FAILED with stateDetails naming the driver's RuntimeError and its message — after which ListJobRuns(states=['FAILED']) lists only the raising run, states=['SUCCESS'] only the good run, and states=['SUCCESS','FAILED'] exactly the two.
Actual (emulator): GetJobRun reports jobRun.state == 'SUBMITTED' for the first run on every poll for the full 900 s budget; no transition is ever observed, so none of the terminal-state, stateDetails, ListJobRuns-filter or S3-output assertions is reached. StartJobRun returned 200 with a jobRunId for both runs (the generated ids are per-run values, not part of the requirement).

## Steps to Reproduce
1. Boot the emulator from this checkout, point botocore at it, and replay check emr-serverless.list-job-runs-failed-filter-reports-raising-spark-script. By hand:
2. s3 CreateBucket; put two PySpark scripts under code/: one that computes a value and writes it with .write.mode('overwrite').text(<dest>), and one that calls parallelize(...).count() and then raises RuntimeError.
3. iam CreateRole trusted by emr-serverless.amazonaws.com with an inline policy allowing s3:GetObject/PutObject/DeleteObject on the bucket's objects and s3:ListBucket on the bucket.
4. emr-serverless CreateApplication(name=..., releaseLabel='emr-7.0.0', type='SPARK', clientToken=..., maximumCapacity={'cpu':'8vCPU','memory':'32GB','disk':'200GB'}, autoStartConfiguration={'enabled': True}, autoStopConfiguration={'enabled': True, 'idleTimeoutMinutes': 1}); poll GetApplication until application.state == 'CREATED'.
5. StartJobRun for the completing script (jobDriver.sparkSubmit.entryPoint = s3://<bucket>/code/good.py, entryPointArguments=[n, 's3://<bucket>/out/good/'], small driver/executor sparkSubmitParameters, executionTimeoutMinutes=15), then immediately StartJobRun for the raising script the same way.
6. Poll GetJobRun(applicationId, jobRunId) for the FIRST run until jobRun.state is one of SUCCESS / FAILED / CANCELLED.
7. Observe the state is 'SUBMITTED' on every poll and never changes; expected it to leave SUBMITTED and settle SUCCESS.
8. Then confirm what the stall blocks: ListJobRuns(applicationId, states=['FAILED']) should name only the raising run with stateDetails containing 'RuntimeError' and the script's message, states=['SUCCESS'] only the good run, and s3://<bucket>/out/good/ should hold the computed sum while s3://<bucket>/out/raises/ stays empty.
