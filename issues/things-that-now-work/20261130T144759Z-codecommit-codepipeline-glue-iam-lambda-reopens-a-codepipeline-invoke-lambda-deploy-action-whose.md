Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: codecommit__codepipeline__glue__iam__lambda.refarch-glue-deploy-reports-success-before-the-glue-run-finishes
Issue-Key: codecommit__codepipeline__glue__iam__lambda.refarch-glue-deploy-reports-success-before-the-glue-run-finishes|run#24|AssertionError|assert deploy['status'] == 'Succeeded', (
Issue-Commit: dd41faa76ee597509e6ab54c72a4b619d071e958

# REOPENS: a CodePipeline Invoke/Lambda Deploy action whose function reported job success still terminates 'Failed', and the action record carries no errorDetails explaining why

> _Note: this issue was identified against the code base at commit `dd41faa76ee597509e6ab54c72a4b619d071e958`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutJobSuccessResult

## Description
REOPENS 20261028T112059Z-codecommit-codepipeline-glue-iam-lambda-codepipeline-codecommit-glue-lambda-e2e-a-lambda-invoke.md: its fix left the call refused. That issue is marked fixed, carries exactly this check id as its only Issue-Trace-Id and exactly this assertion as its Issue-Key, and the check still fails with the identical assertion. This is not described as a new defect.

ONE root cause (Cause 1 of 1). It must be closed before this issue is submitted.

SCOPE / SERVICE-ATTRIBUTION NOTE. The grounding check is listed by the suite under the compound heading codecommit__codepipeline__glue__iam__lambda, which is not a single service token, so the per-service bootstrap gate could not place it by exact equality; it is filed under that compound heading. Every component service (codecommit, codepipeline, glue, iam, lambda) is stood up and answers — 4 of the 5 checks under this heading pass — so this is a fidelity divergence, not a bootstrap gap. The divergence is in the CodePipeline execution engine.

=== Cause 1 of 1: an Invoke/Lambda action whose function calls PutJobSuccessResult is recorded Failed instead of Succeeded ===
Failing check: codecommit__codepipeline__glue__iam__lambda.refarch-glue-deploy-reports-success-before-the-glue-run-finishes (1 check).

AWS: Smithy (services/service-com-amazonaws-codepipeline-codepipeline-20150709/smithy-model/com-amazonaws-codepipeline-codepipeline-20150709.json) — PutJobSuccessResult input {jobId required, @pattern ^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$; currentRevision; continuationToken @length 1-2048; executionDetails; outputVariables}, output Unit (empty, HTTP 200); modelled errors InvalidJobStateException, JobNotFoundException, OutputVariablesSizeExceededException, ValidationException (all client, httpError 400 defaulted). ListActionExecutions input {pipelineName required @length 1-100 @pattern ^[A-Za-z0-9.@\-_]+$, filter, maxResults 1-100, nextToken}, output {actionExecutionDetails, nextToken}, paginated on nextToken. ActionExecutionStatus is InProgress | Abandoned | Succeeded | Failed, and ActionExecutionDetail.output.executionResult (ActionExecutionResult) is where the provider reports externalExecutionId, externalExecutionSummary and errorDetails. Behaviour: for a V2 pipeline whose Source stage is an AWS/CodeCommit source action and whose Deploy stage is an AWS/Invoke/Lambda action, AWS invokes the named function with the `CodePipeline.job` envelope and holds the action InProgress until the job is reported; when the function calls PutJobSuccessResult with the envelope's job id the action execution becomes Succeeded, output.executionResult.externalExecutionId is the invoked function's name, and with no further stages the pipeline execution becomes Succeeded. When a function reports failure instead, the failureDetails.message it supplied is surfaced in that action's errorDetails/externalExecutionSummary.
Emulator: the Source action of the seeded execution does reach Succeeded and resolves output.executionResult.externalExecutionId to the seeded commit id (both earlier assertions pass), so the execution starts and the first stage is correct. The Deploy action then reaches a TERMINAL status of Failed: ListActionExecutions reports status 'Failed' for stageName 'Deploy' where AWS reports 'Succeeded' (`AssertionError: the Deploy action reports 'Failed', expected Succeeded`). Because the action is terminal-Failed rather than stuck InProgress, the engine did run the invoke and did take a job result — and the result it took was a failure. Nothing in the action record names the cause: no output.executionResult.errorDetails and no externalExecutionSummary is exposed, which is itself part of the divergence. Hypothesis (neither the Smithy model nor the recording states which call was refused): one of the two calls the invoked launcher makes — glue:StartJobRun for the job created moments earlier, or codepipeline:PutJobSuccessResult with the job id carried in the `CodePipeline.job` envelope (an envelope job id that does not satisfy the modelled uuid pattern, or a job the engine no longer holds, yielding ValidationException / JobNotFoundException / InvalidJobStateException) — is refused, driving the handler into its PutJobFailureResult branch and the action to Failed.
Why: Invoke/Lambda is the standard "run my own step in the pipeline" action. A client relying on AWS's behavior sees its pipeline go red even though its function reported success, and gets no detail saying why, so the pipeline's red/green signal is inverted for every custom-job action and no CI/CD topology built on them can be exercised. The stronger fidelity claim the check exists to make — that the Deploy action completes BEFORE the Glue run it launched resolves, i.e. that a green pipeline is compatible with an unfinished ETL run — is unreachable because the success path never occurs.
Fix: the CodePipeline execution engine's Invoke/Lambda action executor and the custom-job lifecycle it exposes — the `CodePipeline.job` envelope handed to the invoked function (its id must be a value PutJobSuccessResult/PutJobFailureResult accept per the modelled pattern, and must still be held as an in-flight job when the function answers), the PutJobSuccessResult handler's transition of the owning action execution to Succeeded and of the pipeline execution to Succeeded, and the propagation of a reported failureDetails into ActionExecutionDetail.output.executionResult.errorDetails/externalExecutionSummary so a failed job is diagnosable at all. If the refusal originates in glue StartJobRun or lambda Invoke, it belongs in that handler.
Traces: codecommit__codepipeline__glue__iam__lambda.refarch-glue-deploy-reports-success-before-the-glue-run-finishes.

## Evidence
From one replay of simparity-behavioral-aws-v1 against the emulator built from this checkout: 2929/3827 passed (76.5%), 607 mismatched, 291 errored, 0 skipped, bootstrap_signal false. The check is reported [mismatch]; it is NOT reported blocked by an unimplemented scaffold stub and NOT reported OWNED by any open issue.

  [mismatch] codecommit__codepipeline__glue__iam__lambda.refarch-glue-deploy-reports-success-before-the-glue-run-finishes
    File "run.py", line 461, in <lambda>
      body = calls.in_phase(calls.BODY, lambda: fn(ctx))
    File "check_codecommit__codepipeline__glue__iam__lambda_refarch_glue_deploy_reports_success_before_the_glue_run_finishes.py", line 80, in run
      assert deploy['status'] == 'Succeeded', (
    AssertionError: the Deploy action reports 'Failed', expected Succeeded. The finding is that this stage reports success unconditionally, so a Failed Deploy here means the launcher DID relay the Glue outcome and the operator would have seen the problem in the pipeline

The two preceding assertions PASSED: ListActionExecutions reports stageName 'Source' with status 'Succeeded', and its output.executionResult.externalExecutionId equals the commitId returned by codecommit PutFile. So the pipeline was created, started, and resolved its source; only the Invoke/Lambda Deploy action's verdict diverges.

Expected (AWS): ListActionExecutions reports, for the seeded pipeline execution, stageName 'Deploy' with status 'Succeeded' and output.executionResult.externalExecutionId equal to the invoked launcher function's name; ListPipelineExecutions then reports that execution 'Succeeded'; and deploy.lastUpdateTime precedes the Glue run's CompletedOn.
Actual (emulator): the same action reaches terminal status 'Failed', and no output.executionResult.errorDetails / externalExecutionSummary is exposed to say why, so the check stops at the status assertion and the ordering claim is never reached.

Identity of this failure vs the fixed issue: fixed issue 20261028T112059Z-codecommit-codepipeline-glue-iam-lambda-codepipeline-codecommit-glue-lambda-e2e-a-lambda-invoke.md records Issue-Trace-Ids `codecommit__codepipeline__glue__iam__lambda.refarch-glue-deploy-reports-success-before-the-glue-run-finishes` and Issue-Key `...|run#24|AssertionError|assert deploy['status'] == 'Succeeded', (` — the same check and the same assertion that fails here.

Model grounding (smithy_query, services/service-com-amazonaws-codepipeline-codepipeline-20150709/smithy-model/com-amazonaws-codepipeline-codepipeline-20150709.json): PutJobSuccessResult input {jobId required @pattern ^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$, currentRevision, continuationToken @length 1-2048, executionDetails, outputVariables}, output Unit; errors InvalidJobStateException/JobNotFoundException/OutputVariablesSizeExceededException/ValidationException (client, 400). ListActionExecutions input {pipelineName required, filter, maxResults 1-100, nextToken}, output {actionExecutionDetails, nextToken}. No message text is modelled for these errors, so any quoted wording is recorded behavior only. The pipeline, repository, function, job and execution names and the commit id are per-run values filled from the request and the emulator's state; the status semantics are the requirement.

## Steps to Reproduce
1. git_clone the repo, build and boot the emulator from the checkout, then replay simparity-behavioral-aws-v1.
2. Create a CodeCommit repository and an S3 artifact bucket; put `etl.py` into the bucket.
3. Create a Glue role and a Glue job (Command={Name: glueetl, ScriptLocation: s3://<bucket>/etl.py}).
4. Create a Lambda execution role allowing glue:StartJobRun/GetJobRun/GetJob, codepipeline:PutJobSuccessResult/PutJobFailureResult and iam:PassRole on the Glue role; create a python3.12 launcher whose handler reads event["CodePipeline.job"], calls glue.start_job_run(JobName=<UserParameters.glue_job_name>) and then codepipeline.put_job_success_result(jobId=job["id"]), and on any exception calls put_job_failure_result(jobId=..., failureDetails={type:'JobFailed', message:str(e), externalExecutionId:context.aws_request_id}). Wait for State == Active.
5. CreatePipeline (pipelineType V2, S3 artifactStore) with stage Source = AWS/Source/CodeCommit on branch main (PollForSourceChanges=false, outputArtifacts [src]) and stage Deploy = AWS/Invoke/Lambda with configuration {FunctionName: <launcher>, UserParameters: {"glue_job_name": ...}} and inputArtifacts [src].
6. codecommit PutFile on branch main to seed it, then StartPipelineExecution.
7. Poll ListActionExecutions(pipelineName=<pipeline>) until the Deploy action reaches Succeeded or Failed.
   Expected: status 'Succeeded', output.executionResult.externalExecutionId == the launcher function name, and the pipeline execution 'Succeeded'.
   Observed: status 'Failed', with no output.executionResult.errorDetails or externalExecutionSummary explaining it.
8. Re-replay the check id in trace_ids and confirm it passes. Closing this unblocks the rest of the check body (Glue run terminal state, LogGroupName /aws-glue/jobs, jr_-prefixed run id, and the deploy-completes-before-run-completes ordering); anything that then fails is a separate finding.
