Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: stepfunctions.create-express-state-machine-sqs-wait-for-task-token-rejected stepfunctions.jsonata-variable-scope-nested-map-parallel-boundaries stepfunctions.test-state-rejects-invalid-arns-and-unknown-integration stepfunctions.sfn-static-variable-validation-field-and-syntax-rejections stepfunctions.sfn-undefined-variable-is-error-not-warning-in-jsonpath-fields stepfunctions.jsonata-malformed-string-and-arguments-schema-validation-messages stepfunctions.jsonata-fail-error-and-cause-each-get-their-own-diagnostic
Issue-Shape-Id: com.amazonaws.sfn#AWSStepFunctions
Issue-Key: stepfunctions.create-express-state-machine-sqs-wait-for-task-token-rejected|run#14|AssertionError|assert express_err == expected, (
Issue-Key: stepfunctions.jsonata-variable-scope-nested-map-parallel-boundaries|_create_error#3|AssertionError|raise AssertionError(f"CreateStateMachine accepted a definition it rejects: {arn!r}")
Issue-Key: stepfunctions.test-state-rejects-invalid-arns-and-unknown-integration|run#11|AssertionError|assert message == (
Issue-Key: stepfunctions.sfn-static-variable-validation-field-and-syntax-rejections|_only_diagnostic#2|AssertionError|assert resp["result"] == "FAIL", f"expected FAIL, got {resp!r}"
Issue-Key: stepfunctions.sfn-undefined-variable-is-error-not-warning-in-jsonpath-fields|_undefined_variable_tuples#6|AssertionError|assert message.startswith(prefix) and suffix in message, (
Issue-Key: stepfunctions.jsonata-malformed-string-and-arguments-schema-validation-messages|run#5|AssertionError|assert _diag_fail(sfn, plain_string) == [
Issue-Key: stepfunctions.jsonata-fail-error-and-cause-each-get-their-own-diagnostic|run#6|AssertionError|assert diags == [("ERROR", "SCHEMA_VALIDATION_FAILED", "/States/F/Error", _UNCLOSED)], (

# stepfunctions: the definition-validation remainder — four causes and three sentences whose recorded values no report at hand carries

## Resolution

Cause 3 is closed outright. A `Task` state's `Resource` that identifies its work in none of
the forms the Amazon States Language defines for one is a defect of the language's SCHEMA,
so it is reported under that diagnosis token with the one FIXED sentence the service states
such a value by — `SCHEMA_VALIDATION_FAILED: Value is not a valid resource ARN at
/States/<state>/Resource` — which quotes nothing of the submitted document; the recorded
sentence was read off a report of the same rule at `CreateStateMachine`
(`issues/things-that-do-not-work/20261129T182657Z-lambda-stepfunctions-createstatemachine-s-invaliddefinition-for-a-task.md`,
which quotes the whole recorded message), and this report's `TestState` unit — which
compares the WHOLE message — replays clean on it, as does cause 1's EXPRESS unit.

What is NOT closed is recorded on its own, with the units that still diverge and with what
each one needs, in
`issues/things-that-do-not-work/20261205T000000Z-stepfunctions-definition-validation-remainder-four.md`:
causes 2 and 4, and the three diagnostic sentences. Four candidate wordings for the
"no JSONata expression" sentence, each taken from a sentence family a recording of this API
confirms, were tried against the recorded units and all four diverge, so that sentence is
still not derivable from anything at hand.

## Description
This is the remainder of
`issues/things-that-now-work/20261124T090000Z-stepfunctions-definition-validation-remainder-two.md`,
recorded on its own so none of it is hidden by that report being closed. Of its five
causes, cause 2 is closed outright — the `Parameters` of an optimized integration are now
judged against the invoked operation's own input members, and both the near-miss and the
far-miss refusal replay clean — and cause 4's code, status and location are now AWS's. What
follows is every unit that still diverges.

Each one's remaining work needs a value no report carries and the replay withholds: the
recorded definition, or the recorded sentence. A fixer should start by reading the recorded
unit. Note what DOES leak: a recorded value reaches a fixer only through an assertion whose
own message interpolates it (`f"expected message {expected!r}"`), which is how cause 2 of
the parent report was closed — the four below are asserted with messages that print only
what the emulator answered.

Cause 1 of 4: the EXPRESS `.waitForTaskToken` refusal still differs from the recorded one.
AWS: `CreateStateMachine` of an EXPRESS state machine whose `Task` asks for the callback
pattern is refused `InvalidDefinition` with
`Invalid State Machine Definition: 'SCHEMA_VALIDATION_FAILED: Express state machine does not support '.waitForTaskToken' service integration at /States/<state>/Resource'`
and then a SECOND subject the recorded message is truncated before.
Emulator: that code, that status and exactly that one subject
(`tests/all/definition_static_rules.rs` pins the rule over four integrations). The parent
report had already probed every shape of the definition it could think of; since then the
walk has gained two more rules over a `Task` state — a `Resource` whose form names no task
(`INVALID_RESOURCE`) and a `Parameters` field naming no member of the invoked API — and
neither fires for the recorded definition, so the second subject is about something else
again.
Fix: read the recorded definition and the whole recorded message.
Traces: stepfunctions.create-express-state-machine-sqs-wait-for-task-token-rejected

Cause 2 of 4: the nested Map/Parallel variable-scope definition is still created.
AWS: the definition is refused at `CreateStateMachine`.
Emulator: it is created. What the parent report ruled out still holds: the create-time
analysis reads the scope boundary the run reads (a `Map` processor in `DISTRIBUTED` mode
inherits no variables), and a JSONata read of a variable the scope may not hold is the
WARNING a recorded suite pins (`tests/all/jsonata_variable_scope.rs`: such a definition IS
created and fails at run time with `States.QueryEvaluationError` — including the row where
nothing in the definition assigns the name at all, which rules out "a read nothing could
resolve is an error"). So what AWS refuses this definition for is a rule about the
Map/Parallel nesting itself, and the report quotes neither the definition nor the refusal.
Fix: read the recorded definition and identify the rule it breaks.
Traces: stepfunctions.jsonata-variable-scope-nested-map-parallel-boundaries

Cause 3 of 4: `TestState`'s `INVALID_RESOURCE` sentence is this service's own.
AWS: `TestState` over a `Task` state whose `Resource` is `not-an-arn` is refused
`InvalidDefinition` under the diagnostic the model documents (`INVALID_RESOURCE`: "The
value of a Task-state resource field is invalid"), at `/States/<state>/Resource`, with
AWS's own sentence.
Emulator: that code, that status and that location — the `Resource` is judged in the
definition walk now, before the missing-role precondition, and `tests/all/task_resource_forms.rs`
pins the forms the language defines for a task over a table — but the sentence is this
service's own (`The value of the 'Resource' field is invalid: '<text>' is the ARN of no
service integration, no activity and no function`), worded from the model's own
description of the code because no recording of AWS's is at hand.
Fix: read the recorded sentence off the unit (`run#11` compares the whole message).
Traces: stepfunctions.test-state-rejects-invalid-arns-and-unknown-integration

Cause 4 of 4: `ValidateStateMachineDefinition`'s static variable validation reports
nothing.
AWS: `result` is `FAIL`, with ONE diagnostic, for a definition whose static variable
validation fails (a bad field or syntax).
Emulator: `{'result': 'OK', 'diagnostics': []}` — so nothing in the walk judges what that
definition breaks. What is already judged, and so is not it: every block of assignments the
language declares (a state's own, a catcher's and a `Choice` rule's) is an object whose
names the language admits and whose reference fields hold a path
(`tests/all/assignment_block_positions.rs` is the table), a variable read at a field the
language RESOLVES a path at is an `UNDEFINED_VARIABLE` error, and `Assign` written at a
state type that does not declare it is reported as the unsupported field it is.
Fix: read the recorded definition.
Traces: stepfunctions.sfn-static-variable-validation-field-and-syntax-rejections

Beside those four stand three diagnostic SENTENCES of
`ValidateStateMachineDefinition` whose severity, code and location already match the
recorded ones and whose wording does not: the `UNDEFINED_VARIABLE` message for a `*Path`
member (recorded as having a shape of its own, which the reference-field form `The variable
'$<name>' is not defined.` is not), and the one sentence this service states every value
that is no JSONata expression by (`'<text>' is not a JSONata expression: an expression is
the whole value of the field, opened with '{%' and closed with '%}'`) — for a text carrying
the marks without being one expression, and for a literal string at a member whose value
the language evaluates. The model documents that a client must not rely on the wording,
order or count of these diagnostics, which is why the parent report's fix declined them
rather than guessing; they are recorded here so the wording can be taken off the recorded
units when one is at hand.
Traces: stepfunctions.sfn-undefined-variable-is-error-not-warning-in-jsonpath-fields,
stepfunctions.jsonata-malformed-string-and-arguments-schema-validation-messages,
stepfunctions.jsonata-fail-error-and-cause-each-get-their-own-diagnostic

## Evidence
1) `expected {'Code': 'InvalidDefinition', 'Status': 400, 'Message': "Invalid State Machine Definition: 'SCHEMA_VALIDATION_FAILED: Express state machine does not support '.waitForTaskToken' service integrati…"}`.
2) `CreateStateMachine accepted a definition it rejects: 'arn:aws:states:…:stateMachine:…sfnvarscope-sm-…'`.
3) `unexpected invalid-resource-ARN message: "Invalid State Machine Definition: 'INVALID_RESOURCE: The value of the 'Resource' field is invalid: 'not-an-arn' …'"`.
4) `expected FAIL, got {'result': 'OK', 'diagnostics': [], 'truncated': False}`.
5) `UNDEFINED_VARIABLE message has an unexpected shape: "The variable '$waitSeconds' is not defined."`; `plain-string Condition diagnostics: [('ERROR', 'SCHEMA_VALIDATION_FAILED', '/States/Route/Choices[0]/Condition', …)]`; `a bad Error alone must produce exactly one diagnostic naming /States/F/Error`.

## Steps to Reproduce
1. CreateStateMachine type=EXPRESS with the recorded `sqs:sendMessage.waitForTaskToken` definition and compare the whole refusal.
2. CreateStateMachine with the recorded nested Map/Parallel variable-scope definition.
3. TestState with `"Resource": "not-an-arn"` and no roleArn, and compare the whole message.
4. ValidateStateMachineDefinition on the recorded static-variable definition.
5. ValidateStateMachineDefinition on a `SecondsPath` naming an unassigned variable, on the recorded plain-string `Condition` and `Arguments`, and on a `Fail` state whose `Error` opens an expression it never closes.
