Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: codepipeline.stop-pipeline-execution-duplicate-request-rejected codepipeline.list-action-executions-order-matches-stage-sequence
Issue-Shape-Id: com.amazonaws.codepipeline#CodePipeline_20150709
Issue-Key: codepipeline.stop-pipeline-execution-duplicate-request-rejected|run#13|AssertionError|assert code == "PipelineExecutionNotStoppableException", f"expected PipelineExecutionNotStoppableException, got code={code!r}"
Issue-Key: codepipeline.list-action-executions-order-matches-stage-sequence|run#16|Timeout|time.sleep(3)
Issue-Commit: d7cb387e87bf4c6063b5978e32f9c0454b811cfd

# CodePipeline execution lifecycle: a duplicate StopPipelineExecution is refused as DuplicatedStopRequestException instead of PipelineExecutionNotStoppableException, and a two-action Approval stage never sequences its runOrder actions (2 causes)

> _Note: this issue was identified against the code base at commit `d7cb387e87bf4c6063b5978e32f9c0454b811cfd`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StopPipelineExecution, ListActionExecutions

## Description
Two net-new root causes in the CodePipeline pipeline-execution engine. Both are grounded in failing behavioral checks listed under the suite's `### codepipeline` heading. Neither is covered by an open issue: the closest open items are 20261119T210011Z-codepipeline-createpipeline-refuses-a-well-formed-v2-codecommit.md (CreatePipeline refusal of a V2 declaration) and 20261128T063848Z-codepipeline-built-in-action-type-catalog-diverges-from.md (the action-type catalog and GetPipelineState entityUrl), and neither touches the stop lifecycle or intra-stage action sequencing.

Cause 1 of 2: a second StopPipelineExecution on an execution the first stop already resolved is refused with the wrong error class.
Failing check ids: codepipeline.stop-pipeline-execution-duplicate-request-rejected
AWS: Smithy (com.amazonaws.codepipeline, StopPipelineExecution) models BOTH DuplicatedStopRequestException and PipelineExecutionNotStoppableException, each HTTP 400. The model distinguishes them by state: DuplicatedStopRequestException is documented "The pipeline execution is already in a Stopping state. If you already chose to stop and wait, you cannot make that request again...", while PipelineExecutionNotStoppableException is documented "Unable to stop the pipeline execution. The execution might already be in a Stopped state, or it might no longer be in progress." The recorded behavior is that when the only in-flight action is a custom-source job that was acknowledged but never completed, the first stop (abandon=false) resolves the execution straight to Stopped — it does not linger in Stopping — so a second stop fired immediately afterwards lands on an execution that is no longer in progress and is refused PipelineExecutionNotStoppableException, HTTP 400, with the message whose fixed text is "The pipeline execution with ID '<pipelineExecutionId>' in '<pipelineName>' can't be stopped now. Either it does not exist in the pipeline, or the pipeline execution has no action executions in progress." — the only variable parts are the pipelineExecutionId and pipelineName taken verbatim from the request; everything else is fixed text. GetPipelineExecution then reports status 'Stopped'.
Emulator: the second StopPipelineExecution is refused with error code 'DuplicatedStopRequestException' instead of 'PipelineExecutionNotStoppableException'. That is the Stopping-state refusal, so the emulator is keeping the execution parked in Stopping after the first stop rather than resolving it to Stopped once no action execution remains in progress, and then classifies the duplicate off that stale state. (The check asserts the code first, so the emulator's accompanying message was not captured; the message must be the fixed text above with the request's id and name substituted.)
Why: a client that distinguishes the two refusals gets the opposite answer. DuplicatedStopRequestException tells a caller "a stop is still in flight, keep waiting or escalate to abandon=true"; PipelineExecutionNotStoppableException tells it "this execution is already terminal, stop retrying". Against the emulator, stop-and-wait retry loops and release tooling that polls until the execution is no longer stoppable loop forever or needlessly escalate to abandon=true, and any execution that was stopped while only an unfinished job was outstanding is reported as perpetually Stopping instead of Stopped.
Fix: StopPipelineExecution's handler plus the execution state machine it drives — the transition that must settle an execution from Stopping to Stopped when no action execution is in progress, and the stoppability classification that chooses between DuplicatedStopRequestException and PipelineExecutionNotStoppableException (and the message template for the latter).
Traces: codepipeline.stop-pipeline-execution-duplicate-request-rejected — asserted 'PipelineExecutionNotStoppableException', emulator answered code='DuplicatedStopRequestException'.

Cause 2 of 2: a stage holding two Manual Approval actions at different runOrder values never progresses, so the execution and ListActionExecutions never settle.
Failing check ids: codepipeline.list-action-executions-order-matches-stage-sequence
AWS: Smithy (ListActionExecutions) returns actionExecutionDetails, paginated on nextToken, and is modeled with no ordering trait, so the ordering requirement is recorded behavior only: AWS returns one record per action execution of the filtered pipelineExecutionId, chronologically monotonic by startTime (ascending or descending, not alphabetical by actionName). The recorded execution behavior is that within a single stage, actions run in runOrder order — a runOrder=2 Manual Approval action only becomes InProgress after the runOrder=1 Manual Approval action in the same stage has been approved via PutApprovalResult — and each action exposes an approval token while InProgress. With a Source action plus two Approval actions, three action-execution records exist for the execution.
Emulator: the check does not complete at all; the suite reports "Check timed out after 60.0s" with no AWS call having raised. The check's only unbounded work is its wait loops: Source/SourceAction reaching Succeeded, then Approve/ZebraApprove (runOrder=1) reaching InProgress, then Approve/AlphaApprove (runOrder=2) reaching InProgress after the first approval, then AlphaApprove reaching a terminal status, then ListActionExecutions reporting three records. One of these states is never reached, so the emulator leaves the two-action Approval stage stuck rather than advancing through its runOrder steps and recording the resulting action executions. Hypothesis: the emulator's stage scheduler does not advance to the next runOrder group inside a stage after PutApprovalResult settles the previous group (or never puts a Manual Approval action into InProgress with a token), so GetPipelineState and ListActionExecutions never reach the three-record, chronologically ordered state. This is NOT a runner-side failure: no tool, TLS, name-resolution or account-specific value is involved — every state the check waits on is one the emulator serves.
Why: a client cannot model an approval gate. A stage with sequenced manual approvals never advances past its first runOrder group, so pipelines that use staged approvals hang indefinitely instead of completing, and ListActionExecutions — the API release tooling and auditors use to reconstruct what ran and in what order — never reports the stage's action executions at all.
Fix: the pipeline-execution engine in the codepipeline service: the stage scheduler's advance from one runOrder group to the next within a stage, the Manual Approval action lifecycle (becoming InProgress with an approval token, and settling on PutApprovalResult), and the action-execution records ListActionExecutions reads, which must be emitted per action execution and ordered monotonically by startTime rather than by actionName.
Traces: codepipeline.list-action-executions-order-matches-stage-sequence — the check times out at the harness's 60s cap; the pipeline is Source/SourceAction (S3) then stage 'Approve' with ZebraApprove (runOrder=1) and AlphaApprove (runOrder=2), both Approval/AWS/Manual/1.

## Evidence
Suite run: 210/218 passed; codepipeline 163/165 with 2 failures, both unowned and both net-new.

Cause 1 — codepipeline.stop-pipeline-execution-duplicate-request-rejected (mismatch):
  File "check_codepipeline_stop_pipeline_execution_duplicate_request_rejected.py", line 50, in run
    assert code == "PipelineExecutionNotStoppableException", f"expected PipelineExecutionNotStoppableException, got code={code!r}"
  AssertionError: expected PipelineExecutionNotStoppableException, got code='DuplicatedStopRequestException'
Expected (AWS): HTTP 400, code PipelineExecutionNotStoppableException, message "The pipeline execution with ID '<pipelineExecutionId>' in '<pipelineName>' can't be stopped now. Either it does not exist in the pipeline, or the pipeline execution has no action executions in progress." (fixed text; <pipelineExecutionId>/<pipelineName> come from the request), and GetPipelineExecution status 'Stopped'.
Actual (emulator): HTTP 400, code DuplicatedStopRequestException — the Stopping-state refusal, i.e. the execution never left Stopping.
Smithy evidence: StopPipelineExecution errors = ConflictException(409), DuplicatedStopRequestException(400), PipelineExecutionNotStoppableException(400), PipelineNotFoundException(400), ValidationException(400); the two 400s' docs separate "already in a Stopping state" from "might already be in a Stopped state, or it might no longer be in progress".

Cause 2 — codepipeline.list-action-executions-order-matches-stage-sequence (mismatch):
  Error: Check timed out after 60.0s
The check creates one pipeline: stage 'Source' with SourceAction (Source/AWS/S3/1, runOrder=1) and stage 'Approve' with ZebraApprove (Approval/AWS/Manual/1, runOrder=1) and AlphaApprove (Approval/AWS/Manual/1, runOrder=2). It then waits for SourceAction=Succeeded, ZebraApprove=InProgress, PutApprovalResult(Approved), AlphaApprove=InProgress, PutApprovalResult(Approved), AlphaApprove terminal, and finally polls ListActionExecutions(filter={pipelineExecutionId}) for exactly 3 actionExecutionDetails whose startTimes are monotonic and whose actionName order is NOT the alphabetical order (expected chronological order: SourceAction, ZebraApprove, AlphaApprove). None of those post-conditions is reached inside the cap; the emulator never raised an API error, it simply never advances the stage.
Smithy evidence: ListActionExecutions output actionExecutionDetails: ActionExecutionDetailList, paginated {inputToken: nextToken, items: actionExecutionDetails, pageSize: maxResults}; no ordering trait, so chronological ordering is recorded behavior only.

## Steps to Reproduce
Cause 1 (StopPipelineExecution duplicate refusal):
1. Create an S3 artifact bucket and a CodePipeline service role, register a custom Source action type, and create a pipeline whose first stage uses that custom source and whose second stage is a Manual Approval.
2. StartPipelineExecution; note the pipelineExecutionId.
3. PollForJobs for the custom action type and AcknowledgeJob the returned job, but never PutJobSuccessResult/PutJobFailureResult — the source action is genuinely InProgress.
4. StopPipelineExecution(pipelineName, pipelineExecutionId, reason="first stop") with abandon unset (false). It succeeds.
5. Immediately call StopPipelineExecution(pipelineName, pipelineExecutionId, reason="second stop") again, with no intervening poll.
   Expected: HTTP 400 PipelineExecutionNotStoppableException, message "The pipeline execution with ID '<id>' in '<name>' can't be stopped now. Either it does not exist in the pipeline, or the pipeline execution has no action executions in progress."
   Actual: HTTP 400 DuplicatedStopRequestException.
6. GetPipelineExecution for the same id and observe the status: AWS reports 'Stopped'; the emulator's error class indicates it is still Stopping.

Cause 2 (two-action Approval stage never sequences):
1. Create an S3 artifact bucket and a versioned source bucket containing source.zip, plus a CodePipeline service role.
2. CreatePipeline with stage 'Source' = [SourceAction: Source/AWS/S3/1, configuration {S3Bucket, S3ObjectKey=source.zip, PollForSourceChanges="false"}, outputArtifacts [SourceOutput], runOrder 1] and stage 'Approve' = [ZebraApprove: Approval/AWS/Manual/1, runOrder 1; AlphaApprove: Approval/AWS/Manual/1, runOrder 2]. The names are deliberately anti-alphabetical.
3. StartPipelineExecution and poll GetPipelineState until Source/SourceAction is Succeeded.
4. Poll GetPipelineState until Approve/ZebraApprove is InProgress and carries an approval token; PutApprovalResult(Approved) with it.
5. Poll GetPipelineState until Approve/AlphaApprove is InProgress and carries a token; PutApprovalResult(Approved) with it; then poll until AlphaApprove is Succeeded or Failed.
   Actual: one of steps 4-5 never reaches its state — the stage does not advance from runOrder 1 to runOrder 2 — and the check is killed at the 60s cap.
6. Call ListActionExecutions(pipelineName, filter={pipelineExecutionId}) and expect exactly 3 actionExecutionDetails, startTimes monotonic, actionName order = [SourceAction, ZebraApprove, AlphaApprove] (or its reverse) and NOT alphabetical.
