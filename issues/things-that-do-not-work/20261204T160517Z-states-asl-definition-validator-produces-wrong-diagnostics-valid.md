Issue-Source: trace-sweep-divergence
Issue-Trace: stepfunctions-validate-choice-state-rule-diagnostics
Issue-Step: task#4
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: stepfunctions-validate-choice-state-rule-diagnostics stepfunctions-validate-task-map-parallel-bound-diagnostics stepfunctions-validate-top-level-field-diagnostics stepfunctions-validate-transition-and-state-name-diagnostics stepfunctions-validate-wait-state-field-diagnostics sfn-invalid-asl-definition-rejected-at-create
Issue-Shape-Id: com.amazonaws.sfn#AWSStepFunctions
Issue-Key: states|ValidateStateMachineDefinition|2xx->2xx|$.diagnostics[*]
Issue-Key: states|ValidateStateMachineDefinition|2xx->2xx|$.result
Issue-Key: states|ValidateStateMachineDefinition|2xx->2xx|$.diagnostics[*].message
Issue-Key: states|CreateStateMachine|4xx->4xx|$.message
Issue-Commit: 5979e6301b54de590540d847394df81d8ceee15f

# states: ASL definition validator produces wrong diagnostics - valid-looking definitions pass, required diagnostics missing, bounds and reachability wrong

> _Note: this issue was identified against the code base at commit `5979e6301b54de590540d847394df81d8ceee15f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ValidateStateMachineDefinition

## Description
Four causes, all on service `states`, all rooted in the same component: the emulator's Amazon States Language (ASL) definition validator. Three surface through ValidateStateMachineDefinition (which answers 200 and reports its verdict in the body) and one through the InvalidDefinition refusal CreateStateMachine builds from the same validator. In every case the emulator's static analysis of the definition is incomplete or wrong: rules it never checks, a numeric bound it states wrongly, a terminal-state rule it never applies, and a reachability walk that reports a reachable state as unreachable. ALL FOUR causes must be closed before submitting; re-replay every fixture#step listed under each cause, not only the representative.

Model reference (services/service-com-amazonaws-sfn-awsstepfunctions/smithy-model/com-amazonaws-sfn-awsstepfunctions.json): ValidateStateMachineDefinitionInput{definition @required @length 1..1048576, type, severity, maxResults @range 0..100}; ValidateStateMachineDefinitionOutput{result @required -> ValidateStateMachineDefinitionResultCode enum [OK, FAIL], diagnostics @required -> list of ValidateStateMachineDefinitionDiagnostic{severity @required [ERROR, WARNING], code @required, message @required, location}, truncated}. The diagnostic shape's own documentation enumerates the error codes, including SCHEMA_VALIDATION_FAILED ("Schema validation reported errors"), MISSING_END_STATE ("The workflow does not have a terminal state") and MISSING_TRANSITION_TARGET ("The value of \"Next\" field doesn't match a known state name"), and states that automated processes "should only rely on the value of the result field value (OK, FAIL)" — which makes the result code in Cause 1 the hardest requirement of the four, while the message/count details in Causes 2-4 are taken from the recorded responses.

Cause 1 of 4 (representative): ValidateStateMachineDefinition answers result=OK with an empty diagnostics list for definitions that violate ASL schema rules, so invalid definitions validate clean.
AWS: a definition that breaks an ASL schema rule is answered 200 with result=FAIL and one diagnostic per violation, severity=ERROR, code=SCHEMA_VALIDATION_FAILED, location pointing at the offending node (the `location` member is documented as "/States/<StateName>/<FieldName>"-form), and a message naming the rule. For a Choice rule carrying more than one comparison operator the recorded message is the fixed text "This object should have only one of the following fields: [" followed by the service's list of comparison-operator field names and "]", with location "/States/<ChoiceStateName>/Choices[<index>]" — the state name and the array index come from the request, the operator list is fixed text owned by the service. The same shape of answer is recorded for Task/Map/Parallel bound fields, top-level fields, transition and state-name rules, and Wait-state fields. Smithy: ValidateStateMachineDefinitionOutput.result is @required and enumerated OK|FAIL; the diagnostic code SCHEMA_VALIDATION_FAILED is documented on ValidateStateMachineDefinitionDiagnostic.
Emulator: 200 with result='OK' and diagnostics empty — $.result expected 'FAIL', got 'OK'; $.diagnostics[0] expected the SCHEMA_VALIDATION_FAILED diagnostic, got None. This is one cluster of 7 steps across 5 fixtures, i.e. the validator misses whole rule families, not one rule.
Why: ValidateStateMachineDefinition exists precisely so authors and CI gates can reject a bad workflow before deploying it. A client that gates on result==OK accepts definitions AWS rejects, and the failure then reappears at CreateStateMachine/StartExecution (or at runtime) with no diagnostic telling the author which field was wrong — the opposite of the operation's purpose.
Fix: the ValidateStateMachineDefinition handler's definition-validation component (the shared ASL schema checker it drives) must implement the ASL schema rule set — mutually-exclusive Choice comparison operators, Task/Map/Parallel bound fields, top-level fields, transition and state-name rules, Wait-state fields — emit one ERROR diagnostic per violation with code SCHEMA_VALIDATION_FAILED, its location, and its message, and set result=FAIL whenever any ERROR diagnostic is present.
Traces: stepfunctions-validate-choice-state-rule-diagnostics#task#4 (representative), and the cluster's other members stepfunctions-validate-choice-state-rule-diagnostics#task#5, stepfunctions-validate-task-map-parallel-bound-diagnostics#task#5, stepfunctions-validate-task-map-parallel-bound-diagnostics#task#9, stepfunctions-validate-top-level-field-diagnostics#task#1, stepfunctions-validate-transition-and-state-name-diagnostics#task#7, stepfunctions-validate-wait-state-field-diagnostics#task#4.

Cause 2 of 4: a range diagnostic states the wrong minimum for a top-level numeric field.
AWS: when a top-level numeric field is below its permitted minimum, the diagnostic message is the fixed text "Minimum value is " followed by that field's actual documented minimum taken from the ASL schema. For the field exercised here the permitted minimum is 0, so the recorded message is "Minimum value is 0". The number in the message is a property of the field's schema, not of the request.
Emulator: the diagnostic is emitted, but $.diagnostics[0].message reads "Minimum value is 1" where the recording has "Minimum value is 0" — the emulator's schema table carries the wrong lower bound for the field.
Why: the message is the only thing telling an author what value is acceptable. Told the minimum is 1, an author rewrites a legitimate 0 away; worse, a validator holding minimum=1 will also FAIL definitions that are valid at 0, so the same wrong bound rejects correct workflows.
Fix: correct the lower bound for this top-level numeric field in the ASL schema table the definition validator consults, so both the accept/reject decision and the "Minimum value is <min>" message derive from the documented minimum.
Traces: stepfunctions-validate-top-level-field-diagnostics#task#3.

Cause 3 of 4: MISSING_END_STATE is never diagnosed, so a workflow with no terminal state validates without that error.
AWS: a definition whose state graph contains no terminal state (no state with "End": true and no Succeed/Fail state reachable) is answered an additional diagnostic with severity=ERROR, code=MISSING_END_STATE and the message "Workflow has no terminal state" — fixed text with no variable part, and no `location` since the condition is a property of the workflow as a whole. Smithy: MISSING_END_STATE is documented on ValidateStateMachineDefinitionDiagnostic as "The workflow does not have a terminal state".
Emulator: the response carries the earlier diagnostics but $.diagnostics[2] is absent entirely (expected {'code': 'MISSING_END_STATE', 'message': 'Workflow has no terminal state', 'severity': 'ERROR'}, got None) — the terminal-state reachability rule is simply not run.
Why: a workflow with no terminal state can never complete; this is one of the few whole-graph errors validation can catch cheaply. Suppressing it lets an author ship a state machine whose executions cannot reach a terminal state, and the author gets no hint from the validation surface.
Fix: add the terminal-state check to the definition validator's whole-graph pass (the same pass that walks transitions), appending the ERROR/MISSING_END_STATE diagnostic when no terminal state exists and folding it into the result code.
Traces: stepfunctions-validate-top-level-field-diagnostics#task#4.

Cause 4 of 4: CreateStateMachine's InvalidDefinition message reports a reachable state as unreachable, adding a MISSING_TRANSITION_TARGET clause AWS does not emit.
AWS: CreateStateMachine refuses an unparseable/invalid ASL definition with 400 InvalidDefinition (Smithy: CreateStateMachine errors include InvalidDefinition, client error, httpError 400, "The provided Amazon States Language definition is not valid"). The message is the fixed text "Invalid State Machine Definition: '" followed by a comma-separated list of the validator's findings, each "<CODE>: <detail> at <location>", then "'". The codes and locations are derived from the definition in the request; the set of findings is whatever the rules actually match. For the recorded definition AWS reports exactly two MISSING_TRANSITION_TARGET findings — the missing "Next" target at /StartAt and the one unreachable state — because the remaining state IS reachable.
Emulator: same 400 and same error class, but $.message carries a third clause, 'MISSING_TRANSITION_TARGET: State "<name>" is not reachable. at /States/<name>', for a state the recorded response does not report. Its reachability walk under-counts the edges that reach a state (Hypothesis: it follows only some transition kinds — e.g. "Next" but not a Choice Default, Catch Next or Map/Parallel branch entry — so states entered by the edges it skips look orphaned).
Why: the refusal message is the author's only diagnosis. A spurious "is not reachable" clause sends the author to edit a state that is correctly wired, and the same faulty walk will mark reachable states unreachable in definitions that are otherwise valid — turning a valid CreateStateMachine into a 400 InvalidDefinition.
Fix: the definition validator's reachability walk (shared by the CreateStateMachine InvalidDefinition path and ValidateStateMachineDefinition) must traverse every transition kind that can enter a state before reporting MISSING_TRANSITION_TARGET "is not reachable", and report one clause per state actually unreachable.
Traces: sfn-invalid-asl-definition-rejected-at-create#task#2.

Not covered by any open issue: the open issue 20261127T165543Z-states-execution-responses-drop-traceheader-and-teststate-retry.md owns the three traceHeader/TestState-inspection clusters in this same replay and carries their replay keys; it says nothing about definition validation, so these four causes are net-new.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout: 108 fixtures replayed, 1146 steps, 1132 passed, 13 mismatched, 1 errored, score 98.8%. Seven divergence clusters, all service=states; three are owned by 20261127T165543Z-states-execution-responses-drop-traceheader-and-teststate-retry.md. The four below are net-new.

Cause 1 — ValidateStateMachineDefinition, expected 200 / actual 200, keys $.result and $.diagnostics[0] (divergence_key service=states|ValidateStateMachineDefinition|status=200->200|keys=$.diagnostics[0],$.result; 7 affected steps):
  $.result: expected 'FAIL', got 'OK'
  $.diagnostics[0]: expected {'code': 'SCHEMA_VALIDATION_FAILED', 'location': '/States/C/Choices[0]', 'message': 'This object should have only one of the following fields: [StringEquals, IsBoolean, StringLessThan, IsNumeric, BooleanEquals, StringLessThanEqualsPath, NumericLessThan, NumericGreaterThan, NumericLessThanPath, StringMatches, TimestampLessThanEqualsPath, NumericEquals, TimestampGreaterThan, StringGreaterThanEqualsPath, TimestampGreaterThanEqualsPath, TimestampLessThanEquals, NumericLessThanEqualsPath, TimestampEquals, BooleanEqualsPath, IsTimestamp, StringLessThanEquals, NumericLessThanEquals, StringLessThanPath, TimestampGreaterThanPath, StringGreaterThan, StringGreaterThanPath, IsString, StringEqualsPath, TimestampEqualsPath, TimestampLessThan, StringGreaterThanEquals, NumericGreaterThanPath, NumericGreaterThanEquals, NumericEqualsPath, TimestampLessThanPath, IsNull, IsPresent, TimestampGreaterThanEquals, NumericGreaterThanEqualsPath]', 'severity': 'ERROR'}, got None
  (the state name 'C' and index [0] in that location are this recording's request values; the operator list and the leading sentence are the service's fixed text)
  Affected steps: stepfunctions-validate-choice-state-rule-diagnostics#task#4, #task#5; stepfunctions-validate-task-map-parallel-bound-diagnostics#task#5, #task#9; stepfunctions-validate-top-level-field-diagnostics#task#1; stepfunctions-validate-transition-and-state-name-diagnostics#task#7; stepfunctions-validate-wait-state-field-diagnostics#task#4.

Cause 2 — ValidateStateMachineDefinition, 200/200, key $.diagnostics[0].message:
  expected 'Minimum value is 0', got 'Minimum value is 1'  (fixed text 'Minimum value is ' + the field's schema minimum)

Cause 3 — ValidateStateMachineDefinition, 200/200, key $.diagnostics[2]:
  expected {'code': 'MISSING_END_STATE', 'message': 'Workflow has no terminal state', 'severity': 'ERROR'}, got None  (message is entirely fixed text)

Cause 4 — CreateStateMachine, expected 400 / actual 400, key $.message:
  expected "Invalid State Machine Definition: 'MISSING_TRANSITION_TARGET: Missing 'Next' target: Bootstrap at /StartAt, MISSING_TRANSITION_TARGET: State \"Normalize\" is not reachable. at /States/Normalize'"
  got      "Invalid State Machine Definition: 'MISSING_TRANSITION_TARGET: Missing 'Next' target: Bootstrap at /StartAt, MISSING_TRANSITION_TARGET: State \"Normalize\" is not reachable. at /States/Normalize, MISSING_TRANSITION_TARGET: State \"TaskSucceeded\" is not reachable. at /States/TaskSucceeded'"
  i.e. one extra 'is not reachable' clause for a state the recording does not report. 'Bootstrap', 'Normalize' and 'TaskSucceeded' are state names from the request; the code, the ' is not reachable. at ' text and the wrapper are fixed.

Model evidence: ValidateStateMachineDefinitionOutput.result is @required -> enum [OK, FAIL] and diagnostics is @required; ValidateStateMachineDefinitionDiagnostic documents the error codes SCHEMA_VALIDATION_FAILED, MISSING_END_STATE and MISSING_TRANSITION_TARGET; CreateStateMachine models InvalidDefinition (client, 400).

## Steps to Reproduce
1. Boot the emulator from this checkout and replay trace set simparity-wire-aws-v1.
2. Cause 1: fixture stepfunctions-validate-choice-state-rule-diagnostics, step task#4 (representative) — ValidateStateMachineDefinition with a definition whose Choice rule carries more than one comparison operator; assert 200 with result='FAIL' and a diagnostics[0] of severity ERROR, code SCHEMA_VALIDATION_FAILED, location '/States/<ChoiceState>/Choices[0]' and the 'should have only one of the following fields' message. Repeat for the cluster's other steps: stepfunctions-validate-choice-state-rule-diagnostics#task#5, stepfunctions-validate-task-map-parallel-bound-diagnostics#task#5 and #task#9, stepfunctions-validate-top-level-field-diagnostics#task#1, stepfunctions-validate-transition-and-state-name-diagnostics#task#7, stepfunctions-validate-wait-state-field-diagnostics#task#4.
3. Cause 2: stepfunctions-validate-top-level-field-diagnostics#task#3 — ValidateStateMachineDefinition with the top-level numeric field below its minimum; assert the diagnostic message states the field's documented minimum (0), not 1.
4. Cause 3: stepfunctions-validate-top-level-field-diagnostics#task#4 — ValidateStateMachineDefinition with a definition having no terminal state; assert a diagnostic with severity ERROR, code MISSING_END_STATE, message 'Workflow has no terminal state' is present alongside the other diagnostics.
5. Cause 4: sfn-invalid-asl-definition-rejected-at-create#task#2 — CreateStateMachine with the recorded invalid definition; assert 400 InvalidDefinition whose message lists exactly the findings AWS reports and does NOT add an 'is not reachable' clause for a state that is reachable.
6. All four causes must replay clean before closing.
