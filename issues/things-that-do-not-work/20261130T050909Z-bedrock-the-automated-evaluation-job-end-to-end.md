Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: bedrock.e2e-evaluation-job-runs-and-is-purged
Issue-Shape-Id: com.amazonaws.bedrock#AmazonBedrockControlPlaneService
Issue-Key: bedrock.e2e-evaluation-job-runs-and-is-purged|_poll_until#12|Timeout|time.sleep(interval_s)
Issue-Commit: c24de9ee54eb0a1fc4ccf6438467bcfaa70a88f6

# bedrock: the automated-evaluation-job end-to-end scenario reaches no verdict — a polling client never observes the job in a terminal status

> _Note: this issue was identified against the code base at commit `c24de9ee54eb0a1fc4ccf6438467bcfaa70a88f6`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetEvaluationJob

## Description
Cause 1 of 1: an accepted automated evaluation job is never observable in a terminal status by a client that polls it on AWS's cadence, so the create → run → results-in-S3 → BatchDeleteEvaluationJob → purge scenario never reaches any assertion at all and is killed at the replay budget (60.0s). Failing check: bedrock.e2e-evaluation-job-runs-and-is-purged.

AWS: CreateEvaluationJob answers 202 with the jobArn and the job runs asynchronously; GetEvaluationJob reports EvaluationJobStatus, modelled [InProgress, Completed, Failed, Stopping, Stopped, Deleting] (Smithy: shape EvaluationJobStatus; CreateEvaluationJob success status 202, output jobArn under EvaluationJobArn `^arn:aws(-[^:]+)?:bedrock:[a-z0-9-]{1,20}:[0-9]{12}:evaluation-job/[a-z0-9]{12}$`). The job progresses out of InProgress to Completed on the service's own clock, writes its result records under outputDataConfig.s3Uri (Smithy: EvaluationOutputDataConfig$s3Uri — "the Amazon S3 URI where the results of the evaluation job are saved"), and only then is it a job BatchDeleteEvaluationJob accepts (Smithy: BatchDeleteEvaluationJob — "An evaluation job can only be deleted if it has following status FAILED, COMPLETED, and STOPPED"), after which GetEvaluationJob answers 404 ResourceNotFoundException and ListEvaluationJobs stops reporting it. A client therefore polls GetEvaluationJob until a terminal status appears, and every observation it makes after the job's run has finished must report that terminal status.

Emulator: the read that immediately follows the 202 reports InProgress and nothing the client can observe after that reports anything else inside the replay budget: the move to a terminal status is owed from a stored due instant one span after the create (state/limits.rs EVALUATION_JOB_COMPLETE_AFTER, state/resource_records.rs EvaluationJobRecord::settle materialises completed_due_at on the next call that touches the record), while the run itself (state/evaluation_run.rs, started by CreateEvaluationJob through run_when_accepted) has already finished in-process. The scenario consequently never evaluates its status assertion, its S3-output assertion, its batch-delete assertion or its purge assertions — the check is killed with "Check timed out after 60.0s" having produced no verdict on any of them. Hypothesis: the terminal status is gated on an emulator-chosen settle span rather than on the run having been recorded, so a client whose next poll falls outside that span sees InProgress on one read and is never given a later read inside the window; neither the model nor the recording states any span, so the requirement is only that a job whose run has been performed reports the terminal status that run ended in.

Why: a client driving the documented evaluation-job lifecycle (submit, poll to a terminal status, read the results out of the output prefix, batch-delete, confirm the purge) cannot complete it against this emulator — it hangs in its poll loop. Every downstream behaviour of the family is unreachable as a result: whether results objects are written under the configured prefix, whether BatchDeleteEvaluationJob echoes the bare job id and returns an empty errors list, and whether GetEvaluationJob/ListEvaluationJobs stop reporting a purged job are all unverified because no read ever gets past InProgress.

Fix: the evaluation-job lifecycle in this service's state — EvaluationJobRecord's status materialisation (settle / record_run / the completed_due_at span) and the acceptance-time run that writes back its outcome — so that a job whose run has been recorded reports that run's terminal status on the next read, instead of a client having to catch an emulator-chosen window. GetEvaluationJob's handler is the surface that must report it.

Traces: bedrock.e2e-evaluation-job-runs-and-is-purged (the only diagnostic the suite carries for it is the budget kill; no assertion in the check was reached).

## Evidence
Expected (AWS, as the check encodes it): CreateEvaluationJob → 202 + jobArn; GetEvaluationJob polled until status in (Completed, Failed, Stopped) reports Completed; s3.list_objects_v2 under the configured eval-output/ prefix has KeyCount > 0; BatchDeleteEvaluationJob returns errors == [] and evaluationJobs carrying the bare job id (the last ARN segment); GetEvaluationJob then answers ResourceNotFoundException and ListEvaluationJobs no longer lists the jobArn.

Actual (emulator): the check is terminated by the suite with "Check timed out after 60.0s" without reaching its first assertion. The read taken immediately after the accepted create reports the non-terminal InProgress status, and the completion is only materialised from a stored due instant on a later call (state/limits.rs: EVALUATION_JOB_COMPLETE_AFTER; state/resource_records.rs: EvaluationJobRecord::settle), so the polling client's observation never shows a terminal status and no further observation lands inside the budget. Status, output-object, batch-delete and purge behaviour are all left unverified.

## Steps to Reproduce
1. Create an S3 bucket and an IAM role trusted by bedrock.amazonaws.com with s3:PutObject/GetObject/ListBucket on that bucket and bedrock:InvokeModel.
2. CreateEvaluationJob with evaluationConfig.automated.datasetMetricConfigs = [{taskType: QuestionAndAnswer, dataset: {name: Builtin.BoolQ}, metricNames: [Builtin.Accuracy]}], inferenceConfig.models = [{bedrockModel: {modelIdentifier: arn:aws:bedrock:<region>::foundation-model/amazon.nova-lite-v1:0}}], outputDataConfig.s3Uri = s3://<bucket>/eval-output/ — the call answers 202 with a jobArn.
3. Call GetEvaluationJob(jobIdentifier=<jobArn>) immediately and keep polling it the way a client does (AWS's own cadence for this job family is a poll every ~60s): the first read reports InProgress and the scenario never observes a terminal status, so the check is killed at the 60s budget before any assertion runs.
4. Replay bedrock.e2e-evaluation-job-runs-and-is-purged to confirm: it must reach its Completed assertion, find objects under eval-output/, batch-delete without errors and then see ResourceNotFoundException from GetEvaluationJob.
