Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: swf.unhandled-decision-blocks-complete-on-cancel-and-schedule-failures
Issue-Shape-Id: com.amazonaws.swf#SimpleWorkflowService
Issue-Key: swf.unhandled-decision-blocks-complete-on-cancel-and-schedule-failures|_expect_error#22|AssertionError|raise AssertionError(f"expected {(code, message)!r} but the call succeeded: {result!r}")
Issue-Commit: ba29284dc861f1c5bf9ad7290df868d00db1931e

# swf: RespondDecisionTaskCompleted accepts ScheduleActivityTask batched with CompleteWorkflowExecution — 200/empty instead of ValidationException 'Specified decision is incompatible with close decision: <decisionType>'

> _Note: this issue was identified against the code base at commit `ba29284dc861f1c5bf9ad7290df868d00db1931e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
RespondDecisionTaskCompleted

## Description
One net-new cause in the synchronous decision-list validation of RespondDecisionTaskCompleted.

Cause 1 of 1: a decision list that batches a ScheduleActivityTask decision with a close decision (CompleteWorkflowExecution) is accepted and applied instead of being refused whole, synchronously, as an incompatible decision pairing. Failing check: swf.unhandled-decision-blocks-complete-on-cancel-and-schedule-failures.

AWS: a close decision (CompleteWorkflowExecution / FailWorkflowExecution / CancelWorkflowExecution / ContinueAsNewWorkflowExecution) may not be batched in the same decision list with a decision that schedules new work. When a decider sends ScheduleActivityTask together with CompleteWorkflowExecution in one RespondDecisionTaskCompleted call, SWF refuses the CALL — nothing in the batch is applied — with error code `ValidationException` (HTTP 400) and the message `Specified decision is incompatible with close decision: ScheduleActivityTask`. In that message the fixed text is `Specified decision is incompatible with close decision: ` and the single variable part is the `decisionType` of the offending non-close decision, taken from the request (here `ScheduleActivityTask`). The refused call does not complete the decision task and does not release its token, so the task later times out (DecisionTaskTimedOut, timeoutType START_TO_CLOSE) and SWF reschedules a fresh decision task, with the execution left OPEN; sent ALONE on that fresh task, the same ScheduleActivityTask naming an unregistered activity type is accepted and records ScheduleActivityTaskFailed(cause=ACTIVITY_TYPE_DOES_NOT_EXIST, activityId/activityType from the decision). Smithy: RespondDecisionTaskCompleted models only OperationNotPermittedFault and UnknownResourceFault, so this refusal is a request-validation fault of the awsJson1.0 frontend and is recorded behavior only; the recorded response carries Error.Code `ValidationException` and exactly the message above.

Emulator: the batched call answered HTTP 200 with an empty JSON body ({'ResponseMetadata': {'HTTPStatusCode': 200, ... 'content-length': '2'}}), i.e. no error at all, and the batch was applied.

Why: a decider that accidentally (or conditionally) batches a schedule with a close relies on SWF rejecting the whole call so it can re-decide with a corrected list — the pairing is one of the few decision errors AWS reports synchronously rather than as a history event. Against the emulator the call succeeds, so the run is closed (or work is scheduled on a closing run) and the decider never sees the fault; every subsequent assertion about the timed-out/rescheduled decision task and the later ScheduleActivityTaskFailed(ACTIVITY_TYPE_DOES_NOT_EXIST) is unreachable.

Fix: the decision-list validation of RespondDecisionTaskCompleted — i.e. a pre-application pass over `decisions` in services/service-com-amazonaws-swf-simpleworkflowservice/src/ops/respond_decision_task_completed.rs, before any event is appended — must detect a close decision co-occurring with a work-scheduling decision and return the ValidationException above, leaving the run and its decision task untouched (token not consumed, task left to time out).

Note: this check's id also appears on the open issue 20261127T121936Z-swf-decisions-that-aws-fails-are-applied-silently.md, whose Cause 1 is the RequestCancelActivityTask/UNHANDLED_DECISION phase of the same check (a HISTORY divergence, asserted in _poll_open_decision_tasks). That phase is no longer where the check stops; the failure has moved to this later, distinct phase — a missing SYNCHRONOUS refusal in _assert_schedule_unregistered_conflicts_with_close — so closing that issue does not close this one.

Traces: swf.unhandled-decision-blocks-complete-on-cancel-and-schedule-failures.

## Evidence
Cause 1:
- swf.unhandled-decision-blocks-complete-on-cancel-and-schedule-failures — check_swf_unhandled_decision_blocks_complete_on_cancel_and_schedule_failures.py line 175, in _assert_schedule_unregistered_conflicts_with_close -> _expect_error(...) -> line 263: AssertionError: expected ('ValidationException', 'Specified decision is incompatible with close decision: ScheduleActivityTask') but the call succeeded: {'ResponseMetadata': {'HTTPStatusCode': 200, 'HTTPHeaders': {'content-type': 'application/x-amz-json-1.0', 'content-length': '2', ...}, 'RetryAttempts': 0}}

Expected (AWS), for RespondDecisionTaskCompleted(taskToken=<the open decision task>, decisions=[{ScheduleActivityTask, activityId=<fresh id>, activityType=<never-registered name/version>}, {CompleteWorkflowExecution, result=<text>}]):
  HTTP 400, Error.Code = 'ValidationException',
  Error.Message = 'Specified decision is incompatible with close decision: ScheduleActivityTask'
    (fixed text 'Specified decision is incompatible with close decision: ' + the request's offending decisionType),
  nothing from the batch applied; DescribeWorkflowExecution still OPEN; the spent-but-uncompleted decision task times out (DecisionTaskTimedOut.timeoutType == 'START_TO_CLOSE') and a fresh decision task is handed out; that same ScheduleActivityTask sent alone then records ScheduleActivityTaskFailed{cause='ACTIVITY_TYPE_DOES_NOT_EXIST', activityId=<the decision's activityId>, activityType=<the decision's activityType>} with no ActivityTaskScheduled.

Actual (emulator): HTTP 200 with an empty body (content-length 2) — no ValidationException, no error code, no message; the incompatible batch was accepted.

## Steps to Reproduce
1. RegisterDomain D (workflowExecutionRetentionPeriodInDays=1) and RegisterWorkflowType T with defaultTaskList=TL, defaultTaskStartToCloseTimeout=10, defaultExecutionStartToCloseTimeout=300, defaultChildPolicy=TERMINATE.
2. StartWorkflowExecution(domain=D, workflowId=W, workflowType=T, taskList=TL).
3. PollForDecisionTask(domain=D, taskList=TL) to get a taskToken.
4. RespondDecisionTaskCompleted(taskToken=<that token>, decisions=[{"decisionType":"ScheduleActivityTask","scheduleActivityTaskDecisionAttributes":{"activityId":"a-1","activityType":{"name":"<never-registered>","version":"1.0"}}}, {"decisionType":"CompleteWorkflowExecution","completeWorkflowExecutionDecisionAttributes":{"result":"closed-after-schedule-refused"}}]).
   AWS: HTTP 400 ValidationException 'Specified decision is incompatible with close decision: ScheduleActivityTask' and nothing applied.
   Emulator: HTTP 200 with an empty body; the batch is accepted.
5. (AWS continuation, currently unreachable against the emulator) DescribeWorkflowExecution(domain=D, execution=W) still reports OPEN; PollForDecisionTask(domain=D, taskList=TL) eventually yields a task whose new events contain DecisionTaskTimedOut{timeoutType='START_TO_CLOSE'}; RespondDecisionTaskCompleted on that fresh token with the ScheduleActivityTask decision ALONE records ScheduleActivityTaskFailed{cause='ACTIVITY_TYPE_DOES_NOT_EXIST'} and no ActivityTaskScheduled; the run then closes cleanly with CompleteWorkflowExecution.
