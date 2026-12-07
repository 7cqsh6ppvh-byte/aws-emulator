Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: stepfunctions.jsonata-task-error-two-levels-deep-propagates-through-map-and-parallel
Issue-Shape-Id: com.amazonaws.sfn#AWSStepFunctions
Issue-Key: stepfunctions.jsonata-task-error-two-levels-deep-propagates-through-map-and-parallel|run#21|AssertionError|assert order == sorted(order), (
Issue-Commit: 5bbd4696cb628681756f58b14d1b6a36bf0e6123

# stepfunctions: 2 causes — a JSONata Task failure two containers deep writes the aborted sibling Parallel branch's events out of order (after the Map's terminal events, and ActivityStarted before its own ActivityScheduled), and the failing Task gets no TaskStateAborted

> _Note: this issue was identified against the code base at commit `5bbd4696cb628681756f58b14d1b6a36bf0e6123`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetExecutionHistory

## Description
Two root causes in the Step Functions interpreter's abort-propagation bookkeeping when a Task fails two containers deep (a Task inside an INLINE Map inside a Parallel branch, with a second branch holding an in-flight, claimed Activity Task). They are separate work items; both must be closed before this issue is submitted. The execution's terminal status, error and cause are already correct here (status FAILED, error States.QueryEvaluationError, and the cause naming the failing Task's own entered-event id all matched) — what diverges is the history the engine writes.

Cause 1 of 2: the aborted sibling Parallel branch's Task events are written out of order, after the failing branch's terminal events.
AWS: GetExecutionHistory returns the execution's events with monotonically increasing ids, in the order they occurred (Smithy: GetExecutionHistory -> HistoryEvent{id, previousEventId, type}; HistoryEventType includes EvaluationFailed, MapIterationFailed, TaskStateAborted, MapStateFailed, ParallelStateFailed, ActivityScheduled, ActivityStarted). When a JSONata field of a Task inside a Map inside a Parallel branch fails to evaluate, the chain climbs in order: EvaluationFailed, then the Map iteration and the failing Task are torn down (MapIterationFailed and the TaskStateAborted of the in-flight tasks), then MapStateFailed, then ParallelStateFailed and ExecutionFailed — i.e. the sibling branch's in-flight Task is aborted BEFORE the containers above it report failure. Two invariants follow from id ordering alone: a state's TaskStateEntered/ActivityScheduled precede its own ActivityStarted, and no event of a branch can be recorded after the event that failed the enclosing Parallel.
Emulator: the recorded id-ordered history is ['ExecutionStarted', 'ParallelStateEntered', 'ParallelStateStarted', 'MapStateEntered', 'MapStateStarted', 'MapIterationStarted', 'WaitStateEntered', 'ActivityStarted', 'WaitStateExited', 'TaskStateEntered', 'EvaluationFailed', 'MapIterationFailed', 'MapStateFailed', 'TaskStateEntered', 'ActivityScheduled', 'TaskStateAborted', 'ParallelStateFailed', 'ExecutionFailed']. The sibling branch's TaskStateEntered and ActivityScheduled carry ids LARGER than MapStateFailed of the other branch, while that same branch's ActivityStarted carries a much smaller id — so ActivityStarted precedes its own ActivityScheduled, and the required chain EvaluationFailed -> MapIterationFailed -> TaskStateAborted -> MapStateFailed -> ExecutionFailed is not ordered (TaskStateAborted lands after MapStateFailed).
Why: a client that walks the history by id to reconstruct what ran — a console-style timeline, an alarm on which state aborted, or any consumer that pairs ActivityScheduled with its ActivityStarted/TaskStateAborted — reads a sequence AWS can never produce: a task started before it was scheduled, and work belonging to a cancelled branch recorded after the branch tree already failed. Causality cannot be recovered from the ids.
Fix: the Parallel/Map executor's branch cancellation and history-event id assignment in the Step Functions execution engine — branch events must be appended (and their ids allocated) at the moment they occur, with the sibling branch's abort recorded before the enclosing Map/Parallel report failure, rather than the branch's events being appended when a sequentially-run branch is finally visited. Related but not covering: open issue 20261127T221043Z-lambda-stepfunctions-5-net-new-causes-four-definition.md records, as its Cause 5, that a Parallel does not schedule all branches before any returns (filed under the lambda__stepfunctions heading, on Lambda-branch TaskScheduled ordering); it says nothing about abort propagation ordering or about an ActivityStarted preceding its own ActivityScheduled. Open issue 20261129T145743Z-stepfunctions-8-causes-activity-tasks-inside-map-parallel.md covers activity tasks inside Map/Parallel never being handed out — here the task WAS handed out (ActivityStarted is present), so that cause does not apply.
Traces: stepfunctions.jsonata-task-error-two-levels-deep-propagates-through-map-and-parallel.

Cause 2 of 2: the Task whose JSONata field failed is never reported aborted.
AWS: when the nested Task's field evaluation fails, both that Task and the sibling branch's in-flight Task are torn down, so the history carries a TaskStateAborted for each of them (two in total for this shape) — the failing Task's own TaskStateAborted alongside the sibling branch's.
Emulator: the history above carries exactly one TaskStateAborted (the sibling branch's); the failing Task inside the Map iteration gets EvaluationFailed and nothing else. (The check's assertion on the TaskStateAborted count is not reached — it fails earlier on the ordering of Cause 1 — but the full history it prints shows the single occurrence.)
Why: a client reconciling which tasks were cancelled from the history under-counts them: the state that actually caused the failure looks like it was never torn down, so cleanup/compensation driven off TaskStateAborted skips it.
Fix: the Task-state teardown path in the Step Functions execution engine — emit TaskStateAborted for the Task being abandoned, including the one whose own field evaluation failed.
Traces: stepfunctions.jsonata-task-error-two-levels-deep-propagates-through-map-and-parallel.

## Evidence
Failing check stepfunctions.jsonata-task-error-two-levels-deep-propagates-through-map-and-parallel:

AssertionError: the propagation chain must appear in order EvaluationFailed, MapIterationFailed, TaskStateAborted, MapStateFailed, ExecutionFailed; full history was ['ExecutionStarted', 'ParallelStateEntered', 'ParallelStateStarted', 'MapStateEntered', 'MapStateStarted', 'MapIterationStarted', 'WaitStateEntered', 'ActivityStarted', 'WaitStateExited', 'TaskStateEntered', 'EvaluationFailed', 'MapIterationFailed', 'MapStateFailed', 'TaskStateEntered', 'ActivityScheduled', 'TaskStateAborted', 'ParallelStateFailed', 'ExecutionFailed']

Expected (AWS): the first occurrences of EvaluationFailed, MapIterationFailed, TaskStateAborted, MapStateFailed, ExecutionFailed appear in that relative order in the id-sorted history; every state's ActivityScheduled precedes its own ActivityStarted; and TaskStateAborted appears twice (the failing Task inside the Map iteration, and the sibling branch's claimed Activity Task).
Actual (emulator): TaskStateAborted first occurs after MapStateFailed; the sibling branch's TaskStateEntered and ActivityScheduled are recorded after MapStateFailed although its ActivityStarted was recorded eight events earlier; TaskStateAborted occurs once.

The passing part of the same check, for contrast: DescribeExecution returned status FAILED, error States.QueryEvaluationError, and cause "An error occurred while executing the state 'BadTask' (entered at the event id #<id>). The JSONata expression '<expr>' specified for the field 'Arguments' threw an error during evaluation. D3030: Unable to cast value to a number: \"<value>\"" — the event id, expression and value come from the request and the execution; only the fixed text and the field name are the requirement. State-machine/activity/execution ARNs, names and event ids in this recording are per-run values.

## Steps to Reproduce
1. CreateActivity.
2. CreateStateMachine (STANDARD, QueryLanguage JSONata) with a single Parallel state 'Fan' holding two branches:
   - branch A: an INLINE Map (Items [1]) whose ItemProcessor is Wait (5 s) -> Task 'BadTask' with Resource arn:aws:states:::aws-sdk:sts:getCallerIdentity and Arguments "{% $number('not-a-number') %}";
   - branch B: a single Task on the activity ARN.
3. StartExecution with input {}.
4. Poll GetActivityTask on the activity ARN until the branch-B task token is handed out, so that task is genuinely claimed and in flight.
5. Wait for the execution to become terminal, then page GetExecutionHistory and sort the events by id.
AWS: the first occurrences run EvaluationFailed -> MapIterationFailed -> TaskStateAborted -> MapStateFailed -> ExecutionFailed, branch B's ActivityScheduled precedes its ActivityStarted, and TaskStateAborted appears twice.
Emulator: branch B's TaskStateEntered/ActivityScheduled/TaskStateAborted are appended after MapStateFailed, its ActivityStarted precedes its own ActivityScheduled, and only one TaskStateAborted is written.
Or replay the check id in trace_ids.
