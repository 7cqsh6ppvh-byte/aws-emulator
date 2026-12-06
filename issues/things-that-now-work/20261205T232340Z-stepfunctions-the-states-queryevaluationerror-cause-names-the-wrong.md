Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: stepfunctions.jsonata-task-error-two-levels-deep-propagates-through-map-and-parallel
Issue-Shape-Id: com.amazonaws.sfn#AWSStepFunctions
Issue-Key: stepfunctions.jsonata-task-error-two-levels-deep-propagates-through-map-and-parallel|run#18|AssertionError|assert desc.get("cause") == expected_cause, (
Issue-Commit: 11317d2b98ea2aadb619127d62064d6261538a34

# stepfunctions: the States.QueryEvaluationError cause names the wrong event id — it cites an earlier event instead of the failing Task's own StateEntered event id

> _Note: this issue was identified against the code base at commit `11317d2b98ea2aadb619127d62064d6261538a34`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeExecution

## Description
One root cause in how the Step Functions interpreter formats the `cause` of a States.QueryEvaluationError raised while evaluating a JSONata field of a Task nested two containers deep (a Task inside an INLINE Map inside a Parallel branch).

Cause 1 of 1: the cause's "(entered at the event id #N)" clause does not carry the failing state's own StateEntered event id.
AWS: DescribeExecution returns `cause` (Smithy: DescribeExecution.output.cause -> SensitiveCause, @length max 32768; error member alongside it is States.QueryEvaluationError, set by the interpreter, not a modeled API error). For a JSONata evaluation failure AWS words the cause as the fixed text "An error occurred while executing the state '<StateName>' (entered at the event id #<id>). The JSONata expression '<expression>' specified for the field '<FieldName>' threw an error during evaluation. <JSONata error code>: <JSONata error text>". Its fixed text is that sentence frame; its variable parts come from the request and the execution: <StateName> is the failing state's name from the definition, <id> is the id of THAT state's own StateEntered event in this execution's history (the TaskStateEntered the interpreter wrote when it entered the state), <expression> and <FieldName> are the definition's expression and the field it was given for, and the trailing code/text is the JSONata engine's own diagnostic. The binding of <id> to the failing state's own entered event is the requirement — it is what lets a client join the cause back to the history event that began the failing state. Recorded behavior confirms it: the recording's cause cites exactly the id of the failing Task's TaskStateEntered event.
Emulator: for a Task 'BadTask' whose TaskStateEntered event carries id 12 in the emulator's own GetExecutionHistory output, DescribeExecution returns status FAILED, error States.QueryEvaluationError (both correct) and cause "An error occurred while executing the state 'BadTask' (entered at the event id #9). The JSONata expression '$number('not-a-number')' specified for the field 'Arguments' threw an error during evaluation. D3030: Unable to cast value to a number: \"not-a-number\"" — every other part of the sentence matches, but the cited event id is an earlier event's id, not the failing state's own StateEntered id. Hypothesis: the error formatter captures a counter/id from before the state's StateEntered event was appended (e.g. the previous event id, or the id in force when the enclosing Map iteration / preceding Wait state was recorded), so inside nested containers the two drift apart.
Why: the id in this cause is the only pointer from a failed execution's summary back into its history. A client that reads DescribeExecution and then looks up event #N in GetExecutionHistory to report which state failed lands on an unrelated event (here a Wait/iteration event of the enclosing Map), so automated triage, console-style drill-down and log correlation attribute the JSONata failure to the wrong state — while the message still looks well-formed, so the error is silent.
Fix: the JSONata field-evaluation error path of the Step Functions execution engine — the component that builds the States.QueryEvaluationError cause must take the event id from the StateEntered event it actually wrote for the failing state (the same id GetExecutionHistory reports for it), not from an ambient/previous event counter; nested Map/Parallel containers must not shift it.
Traces: stepfunctions.jsonata-task-error-two-levels-deep-propagates-through-map-and-parallel.

Related but not covering: open issue 20261204T101347Z-stepfunctions-2-causes-a-jsonata-task-failure-two.md was filed from this same check and covers the HISTORY it writes for this shape (branch events out of order; the failing Task gets no TaskStateAborted); it explicitly records the cause's event id as MATCHING at that time, so it does not cover this divergence. Open issue 20261127T221043Z-stepfunctions-10-causes-the-jsonata-evaluator-is-missing.md covers missing JSONata library functions — $number here evaluates and reports D3030 correctly, so that cause does not apply.

## Evidence
Failing check stepfunctions.jsonata-task-error-two-levels-deep-propagates-through-map-and-parallel (verdict: mismatch):

AssertionError: the cause must name BadTask's own entered-event id (#12); got 'An error occurred while executing the state \'BadTask\' (entered at the event id #9). The JSONata expression \'$number(\'not-a-number\')\' specified for the field \'Arguments\' threw an error during evaluation. D3030: Unable to cast value to a number: "not-a-number"'

Expected (AWS): DescribeExecution.cause == "An error occurred while executing the state 'BadTask' (entered at the event id #<id of BadTask's own TaskStateEntered event>). The JSONata expression '<the Arguments expression from the definition>' specified for the field 'Arguments' threw an error during evaluation. D3030: Unable to cast value to a number: \"<the offending value>\"". Fixed text: the whole sentence frame ("An error occurred while executing the state ... (entered at the event id #...). The JSONata expression ... specified for the field ... threw an error during evaluation."). Values from the request/state: the state name, the event id, the expression, the field name, and the JSONata code/text.
Actual (emulator): identical sentence except the event id, which was #9 while the emulator's own history reported BadTask's TaskStateEntered as id 12 (off by three events in this shape).

Status and error code were correct in the same response (status FAILED, error States.QueryEvaluationError). The specific numbers 12 and 9, the generated state-machine/activity/execution names and ARNs, and the wall-clock timestamps in this recording are per-run values; the requirement is only that the cited id equals the failing state's own StateEntered event id.

## Steps to Reproduce
1. CreateActivity.
2. CreateStateMachine (STANDARD, "QueryLanguage": "JSONata") with one Parallel state 'Fan' holding two branches:
   - branch A: an INLINE Map (Items [1]) whose ItemProcessor is Wait (5 s) -> Task 'BadTask' with Resource arn:aws:states:::aws-sdk:sts:getCallerIdentity and "Arguments": "{% $number('not-a-number') %}";
   - branch B: a single Task whose Resource is the activity ARN.
3. StartExecution with input {}.
4. Poll GetActivityTask until branch B's token is handed out (so the sibling task is in flight).
5. Poll DescribeExecution until the execution is terminal; page GetExecutionHistory and sort events by id.
6. Take the id of the event whose stateEnteredEventDetails.name == 'BadTask' and compare it with the "#N" in DescribeExecution's cause.
AWS: the two ids are equal.
Emulator: the cause cites a smaller, earlier event id (here #9 against BadTask's entered id 12).
Or replay the check id in trace_ids.
