Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: bedrock.e2e-evaluation-job-runs-and-is-purged
Issue-Shape-Id: com.amazonaws.bedrock#AmazonBedrockControlPlaneService
Issue-Key: bedrock.e2e-evaluation-job-runs-and-is-purged|_poll_until#12|Timeout|time.sleep(interval_s)
Issue-Commit: 8093f674b9f6600952eeed7e6ae9d5873f2c3bee

# bedrock: the automated evaluation-job lifecycle never reaches a terminal status for a polling client, so the e2e evaluation-job scenario reaches no verdict (times out)

> _Note: this issue was identified against the code base at commit `8093f674b9f6600952eeed7e6ae9d5873f2c3bee`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetEvaluationJob

## Description
Cause 1 of 1: an accepted automated evaluation job is reported `InProgress` to every read a client can make inside the scenario's budget, so the Completed -> S3-results -> BatchDeleteEvaluationJob -> purged progression is never observed and the check ends in a timeout instead of a verdict.

AWS: `CreateEvaluationJob` accepts an automated model-evaluation job (HTTP 202, `jobArn`) and the job then progresses on the service's own clock; `GetEvaluationJob.status` is `EvaluationJobStatus` = one of `Completed | Deleting | Failed | InProgress | Stopped | Stopping` (Smithy: GetEvaluationJob output member `status`, required; shape `EvaluationJobStatus`). AWS's documented contract for the rest of the scenario is: a job that ran reports `Completed` with retrievable result objects under `outputDataConfig.s3Uri`, `BatchDeleteEvaluationJob` accepts a job in `FAILED | COMPLETED | STOPPED` (Smithy: BatchDeleteEvaluationJob doc, "An evaluation job can only be deleted if it has following status FAILED, COMPLETED, and STOPPED") and answers `errors: []` plus an `evaluationJobs` entry whose `jobIdentifier` is the bare job id (the last ARN segment), after which `GetEvaluationJob` answers `ResourceNotFoundException` and `ListEvaluationJobs` no longer lists the job. Recorded behavior only for the timing: AWS publishes no run duration, but the recording reaches all of those states.

Emulator: the create is accepted and the job is stored `InProgress`, and its move to a terminal status is owed only `EVALUATION_JOB_COMPLETE_AFTER` (3 s) later AND is materialised only by a subsequent read of the record — nothing advances the job on its own. Replaying the scenario, every observation available to the client inside the 60 s budget still answers `InProgress`: the check's first `GetEvaluationJob` after the create sees a non-terminal status, and the replay then ends with `Check timed out after 60.0s` without ever reaching the `status == "Completed"` assertion, the `list_objects_v2(Prefix="eval-output/")` assertion on the job's results, the `batch_delete_evaluation_job` assertions (`errors == []`, bare-job-id `jobIdentifier`) or the post-purge `ResourceNotFoundException` / `ListEvaluationJobs` assertions. No part of the lifecycle past acceptance is therefore demonstrated by this emulator.

Why: a client that submits an automated evaluation job and polls `GetEvaluationJob` for a terminal status — the normal way the API is used, and the way every evaluation workflow is written — gets a job that reads `InProgress` for as long as it can afford to wait, so it never collects the job's results from S3, never gets to delete it (a non-terminal job is not deletable), and any orchestration gated on `Completed` stalls. The whole of the job's documented post-acceptance behavior (terminal status, results under the output prefix, deletable/purgeable) is unreachable in practice.

Fix: the evaluation-job lifecycle in the bedrock control-plane state machine and the two handlers that drive it — make an accepted job's progression to its terminal status observable to the first read a client makes after the create (and make the run that writes the results under `outputDataConfig.s3Uri` complete with it) rather than owing it to a span only a much later read materialises; keep `GetEvaluationJob` a reporting call that answers promptly instead of performing the job's run inline.

Traces: bedrock.e2e-evaluation-job-runs-and-is-purged (verdict: mismatch, `Check timed out after 60.0s`). Related but distinct, and not covered by it: the already-open bedrock issue 20261123T235920Z-bedrock-model-invocation-logging-delivers-no-record-to-805db4.md covers model-invocation logging, not evaluation jobs.

## Evidence
Expected (AWS, per the recording the check was written from): CreateEvaluationJob -> 202 with jobArn; GetEvaluationJob eventually reports status "Completed"; s3 list_objects_v2(Bucket=<output bucket>, Prefix="eval-output/") reports KeyCount > 0; BatchDeleteEvaluationJob returns errors == [] and an evaluationJobs entry with jobIdentifier == <bare 12-char job id, the last segment of the job ARN>; subsequent GetEvaluationJob fails with ResourceNotFoundException (HTTP 404) and ListEvaluationJobs no longer carries the jobArn.

Actual (emulator): CreateEvaluationJob is accepted, and GetEvaluationJob keeps answering 200 with status "InProgress" for every read the scenario can make; the check reaches none of the assertions above and the replay reports `Check timed out after 60.0s`. Source of the behavior in the checkout: services/service-com-amazonaws-bedrock-amazonbedrockcontrolplaneservice/src/ops/create_evaluation_job.rs stores the job with status EVALUATION_JOB_STATUS_IN_PROGRESS and completed_due_at = now + EVALUATION_JOB_COMPLETE_AFTER; services/service-com-amazonaws-bedrock-amazonbedrockcontrolplaneservice/src/state/limits.rs defines EVALUATION_JOB_COMPLETE_AFTER = Duration::from_secs(3) and documents that the transition is "materialised from the stored due instant on the next call that touches the record rather than waited on"; services/service-com-amazonaws-bedrock-amazonbedrockcontrolplaneservice/src/ops/get_evaluation_job.rs reports the stored record, and (state/resource_records.rs, EvaluationJobRecord::overdue_run) may additionally perform the job's whole run inline inside that read.

No status code or error code diverges here — the divergence is that no terminal status (and therefore no results, no delete, no purge) is ever observable.

## Steps to Reproduce
1. Replay bedrock.e2e-evaluation-job-runs-and-is-purged against the emulator.
2. Equivalently, by hand: create an S3 bucket and an IAM role Bedrock may assume; call CreateEvaluationJob with evaluationConfig.automated (taskType QuestionAndAnswer, dataset Builtin.BoolQ, metric Builtin.Accuracy), inferenceConfig.models = [{bedrockModel: {modelIdentifier: arn:aws:bedrock:<region>::foundation-model/amazon.nova-lite-v1:0}}] and outputDataConfig.s3Uri = s3://<bucket>/eval-output/.
3. Poll GetEvaluationJob(jobIdentifier=<jobArn>) immediately after the create and again a few seconds later: observe status "InProgress" rather than a terminal status reached on the first read.
4. Attempt the rest of the scenario: list s3://<bucket>/eval-output/ (expect result objects), BatchDeleteEvaluationJob([jobArn]) (expect errors == [] and jobIdentifier == bare job id), then GetEvaluationJob (expect ResourceNotFoundException) and ListEvaluationJobs (expect the job absent). None of these is reachable while the job stays InProgress.
