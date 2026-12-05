Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: codepipeline.stop-completed-execution-rejected
Issue-Shape-Id: com.amazonaws.codepipeline#CodePipeline_20150709
Issue-Key: codepipeline.stop-completed-execution-rejected|_poll_until#6|Timeout|time.sleep(interval_s)
Issue-Commit: e49aac77b0b4535f54865f884a177c4a6632a72b

# codepipeline: the StopPipelineExecution terminal-state differential never reaches a verdict — the check exhausts its 60 s cap waiting for an execution to settle (Succeeded) or for an abandon-stop to land on Stopped

> _Note: this issue was identified against the code base at commit `e49aac77b0b4535f54865f884a177c4a6632a72b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StopPipelineExecution

## Description
One net-new root cause (Cause 1 of 1).

AWS: Smithy (codepipeline-2015-07-09) models StopPipelineExecution with input {pipelineName (required), pipelineExecutionId (required, uuid pattern), abandon (boolean, default false), reason (length 0..200)} and the errors ConflictException(409), DuplicatedStopRequestException(400), PipelineExecutionNotStoppableException(400), PipelineNotFoundException(400), ValidationException(400). PipelineExecutionNotStoppableException is documented "Unable to stop the pipeline execution. The execution might already be in a Stopped state, or it might no longer be in progress." PipelineExecutionStatus is the enum {Cancelled, InProgress, Stopped, Stopping, Succeeded, Superseded, Failed}, and the `abandon` member is documented as stopping the execution "by abandoning, rather than finishing, in-progress actions". So on AWS: (a) a custom-action (Custom/Build) job that is acknowledged and reported with PutJobSuccessResult drives its stage and then the whole execution to the terminal status Succeeded, observable through GetPipelineExecution; (b) StopPipelineExecution against that Succeeded execution is REFUSED with error code PipelineExecutionNotStoppableException and the message whose fixed text is "The pipeline execution with ID '<pipelineExecutionId>' in '<pipelineName>' can't be stopped now. Either it does not exist in the pipeline, or the pipeline execution has no action executions in progress." — the two variable parts being the pipelineExecutionId and the pipelineName taken verbatim from the request — and the execution's status is left unchanged at Succeeded; (c) StopPipelineExecution with abandon=true against a genuinely InProgress execution is accepted (200) and that execution reaches the terminal status Stopped within a bounded time, observable through GetPipelineExecution.

Emulator: the check never reaches any of those assertions. It is killed at the harness cap — "Error: Check timed out after 60.0s" — so the emulator leaves one of the check's bounded waits unsatisfied for the entire budget. The waits in play are all on the emulator's execution lifecycle, each polled through GetPipelineExecution / PollForJobs / ListActionExecutions at a 3 s interval: the source-stage-complete wait before the held Inbound transition is re-enabled, the PollForJobs wait for the Custom/Build job, the wait for the job-success-driven execution to reach Succeeded|Failed, the PollForJobs wait for the second (control) execution's job, and the wait for the abandon-stopped control execution to reach Stopped|Succeeded|Failed. No verdict at all is produced for the stop-refusal wording, the no-effect-on-terminal-status rule, or the abandon-stop positive control.

Hypothesis (neither the model nor the recording states which wait stalls, and the harness reports only the cap): the earlier steps of this check — disabling/enabling an Inbound stage transition, registering a Custom/Build action type, and driving one job to success — are shared with codepipeline checks that pass in this same run, so the stall is most likely in the stop-specific tail: either the job-success-driven execution never settles out of InProgress into Succeeded, or the abandon=true stop is accepted but the execution is parked in Stopping (or left InProgress) and never transitions to the terminal Stopped the enum and the operation's semantics require.

Why: a client that stops executions cannot rely on either side of this contract. It cannot distinguish "already finished, refuse" from "in progress, stop it": the refusal of an un-stoppable (Succeeded) execution is never observable, and a stop it DID issue with abandon=true never becomes visible as Stopped, so job workers, release tooling and anything that waits for a terminal status after a stop hang forever or conclude the stop was lost. Because the execution also never settles, the guarantee that a rejected stop does not mutate a terminal status is untestable.

Fix: the codepipeline execution-lifecycle state machine and the StopPipelineExecution handler — the transition that retires an execution whose last action reported PutJobSuccessResult into the terminal Succeeded, and the transition that carries a stop (abandon=true) through Stopping to the terminal Stopped — together with the handler's stoppability precondition that must refuse a terminal execution as PipelineExecutionNotStoppableException with AWS's wording above and leave its status untouched. Related already-filed work that does NOT cover this: open issue 20261022T172625Z-codebuild-codepipeline-ecr-ci-chain-pipeline-executions-never.md (pipeline executions never terminal, filed under codebuild__codepipeline__ecr); fixed issues 20261130T200904Z-codepipeline-execution-lifecycle-a-duplicate-stoppipelineexecution-is-refused.md and 20261031T033058Z-codepipeline-3-net-new-root-causes-a-terminated.md addressed stop-refusal classification, not this stall — this check fails on a timeout, not on a refusal, so it is not a reopening of either.

Traces: behavioral check codepipeline.stop-completed-execution-rejected (mismatch, "Check timed out after 60.0s").

## Evidence
Suite: simparity-behavioral-aws-v1, service heading `### codepipeline`.

Failing check: [mismatch] codepipeline.stop-completed-execution-rejected
Error: Check timed out after 60.0s

Expected (AWS, per the check and the Smithy model):
  1. GetPipelineExecution(pipelineName, pipelineExecutionId) -> pipelineExecution.status == "Succeeded" after the single Custom/Build job is acknowledged and reported with PutJobSuccessResult.
  2. StopPipelineExecution(pipelineName, pipelineExecutionId, abandon=true, reason=...) on that Succeeded execution -> HTTP 400, Error.Code == "PipelineExecutionNotStoppableException", Error.Message == "The pipeline execution with ID '<pipelineExecutionId>' in '<pipelineName>' can't be stopped now. Either it does not exist in the pipeline, or the pipeline execution has no action executions in progress." (fixed text as quoted; '<pipelineExecutionId>' and '<pipelineName>' are the request's values).
  3. GetPipelineExecution afterwards -> status still "Succeeded" (the refused stop has no effect).
  4. Positive control: StartPipelineExecution, wait until PollForJobs returns the Custom/Build job, StopPipelineExecution(abandon=true) -> 200, then GetPipelineExecution reaches terminal status "Stopped".

Actual (emulator): none of steps 1-4 produce an observation. The check is terminated at the 60 s harness cap while polling the emulator's execution lifecycle (GetPipelineExecution / PollForJobs at 3 s intervals, inner budgets of 60-90 s), so the emulator never advances the execution to a terminal status within the budget and the stop refusal, its no-effect guarantee and the abandon-stop control are all unobserved. 164/165 other codepipeline checks pass in the same run, so the emulator is serving; this one lifecycle path does not settle.

## Steps to Reproduce
1. Create a versioned S3 artifact bucket with a source.zip object and an IAM pipeline role that can read it.
2. codepipeline CreateCustomActionType(category="Build", owner=Custom, provider=<unique>, version="1", inputArtifactDetails={min 1,max 1}, outputArtifactDetails={min 0,max 0}).
3. CreatePipeline with stage Source (AWS/S3 source action, PollForSourceChanges=false, outputArtifacts=[SourceOutput]) and stage Build (the Custom/Build action above, inputArtifacts=[SourceOutput], runOrder 1).
4. DisableStageTransition(stageName="Build", transitionType="Inbound"), StartPipelineExecution to get done_exec_id, wait until both that execution and the CreatePipeline auto-started one show Source/Succeeded via ListActionExecutions, then EnableStageTransition.
5. PollForJobs(actionTypeId=Custom/Build) -> AcknowledgeJob(jobId, nonce) -> PutJobSuccessResult(jobId).
6. Poll GetPipelineExecution(pipelineName, done_exec_id) and expect status "Succeeded". (Emulator: this never settles within the budget.)
7. Call StopPipelineExecution(pipelineName, done_exec_id, abandon=true, reason="rejected") and expect HTTP 400 PipelineExecutionNotStoppableException with the exact message above, then re-read GetPipelineExecution and expect status still "Succeeded".
8. Positive control: StartPipelineExecution -> poll PollForJobs until the job appears -> StopPipelineExecution(abandon=true) -> poll GetPipelineExecution and expect terminal status "Stopped".
Observed: the whole check is killed at 60 s without reaching step 7's verdict.
