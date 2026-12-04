Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: stepfunctions.jsonata-variable-scope-nested-map-parallel-boundaries stepfunctions.sfn-static-variable-validation-field-and-syntax-rejections stepfunctions.sfn-undefined-variable-is-error-not-warning-in-jsonpath-fields stepfunctions.jsonata-malformed-string-and-arguments-schema-validation-messages stepfunctions.jsonata-fail-error-and-cause-each-get-their-own-diagnostic
Issue-Shape-Id: com.amazonaws.sfn#AWSStepFunctions
Issue-Key: stepfunctions.jsonata-variable-scope-nested-map-parallel-boundaries|_create_error#3|AssertionError|raise AssertionError(f"CreateStateMachine accepted a definition it rejects: {arn!r}")
Issue-Key: stepfunctions.sfn-static-variable-validation-field-and-syntax-rejections|_only_diagnostic#2|AssertionError|assert resp["result"] == "FAIL", f"expected FAIL, got {resp!r}"
Issue-Key: stepfunctions.sfn-undefined-variable-is-error-not-warning-in-jsonpath-fields|_undefined_variable_tuples#6|AssertionError|assert message.startswith(prefix) and suffix in message, (
Issue-Key: stepfunctions.jsonata-malformed-string-and-arguments-schema-validation-messages|run#5|AssertionError|assert _diag_fail(sfn, plain_string) == [
Issue-Key: stepfunctions.jsonata-fail-error-and-cause-each-get-their-own-diagnostic|run#6|AssertionError|assert diags == [("ERROR", "SCHEMA_VALIDATION_FAILED", "/States/F/Error", _UNCLOSED)], (

# stepfunctions: the definition-validation remainder — two definitions and three sentences no report at hand carries

## Description
This is the remainder of
`issues/things-that-now-work/20261129T080000Z-stepfunctions-definition-validation-remainder-three.md`,
recorded on its own so none of it is hidden by that report being closed. Of its four
causes, cause 1 and cause 3 are closed — a `Task` state's `Resource` outside the forms the
Amazon States Language defines for one is now the schema defect AWS reports it as
(`SCHEMA_VALIDATION_FAILED: Value is not a valid resource ARN`, the recorded sentence,
quoting nothing of the submitted document), and both units replay clean. What follows is
every unit that still diverges.

EVERY one of them needs a value no report at hand carries and the replay withholds — the
recorded definition, or the recorded sentence. A fixer should start by reading the recorded
unit; re-deriving the rule has now been attempted three times from three reports and is
what produced the three closed causes and nothing else. What DOES leak: a recorded value
reaches a fixer only through an assertion whose own message interpolates it
(`f"expected message {expected!r}"`), which is how cause 3 above was closed — the two
definitions and three sentences below are asserted with messages that print only what the
emulator answered. The OTHER leak, and the one worth trying first: a report of the SAME rule
filed about another unit may quote the whole recorded message, which is where cause 3's
sentence came from.

Cause 1 of 2: the nested Map/Parallel variable-scope definition is still created.
AWS: the definition is refused at `CreateStateMachine`.
Emulator: it is created. What the two parent reports ruled out still holds: the create-time
analysis reads the scope boundary the run reads (a `Map` processor in `DISTRIBUTED` mode
inherits no variables), a JSONata read of a variable the scope may not hold is the WARNING a
recorded suite pins (`tests/all/jsonata_variable_scope.rs`: such a definition IS created and
fails at run time with `States.QueryEvaluationError` — including the row where nothing in
the definition assigns the name at all, which rules out "a read nothing could resolve is an
error"), a read at a field the language RESOLVES a path at is already the
`UNDEFINED_VARIABLE` error, and the fields of a `Choice` rule are read as the paths they
are. So what AWS refuses this definition for is a rule about the Map/Parallel nesting
itself, and no report quotes either the definition or the refusal.
Fix: read the recorded definition and identify the rule it breaks.
Traces: stepfunctions.jsonata-variable-scope-nested-map-parallel-boundaries

Cause 2 of 2: `ValidateStateMachineDefinition`'s static variable validation reports
nothing.
AWS: `result` is `FAIL`, with ONE diagnostic, for a definition whose static variable
validation fails (a bad field or syntax).
Emulator: `{'result': 'OK', 'diagnostics': []}` — so nothing in the walk judges what that
definition breaks. What is already judged, and so is not it: every block of assignments the
language declares (a state's own, a catcher's and a `Choice` rule's) is an object whose
names the language admits — the identifier rule and the reserved `states`
(`crate::state::asl::is_variable_name`) — and whose reference fields hold a path
(`tests/all/assignment_block_positions.rs` is the table); a variable read at a field the
language RESOLVES a path at is an `UNDEFINED_VARIABLE` error; `Assign` written at a state
type that does not declare it is reported as the unsupported field it is; and a JSONata
expression that does not parse is reported where it is written.
Fix: read the recorded definition.
Traces: stepfunctions.sfn-static-variable-validation-field-and-syntax-rejections

Beside those two stand three diagnostic SENTENCES of `ValidateStateMachineDefinition` whose
severity, code and location already match the recorded ones and whose wording does not:

* the `UNDEFINED_VARIABLE` message for a `*Path` member. Recorded as having a shape of its
  own, which the reference-field form `The variable '$<name>' is not defined.` is not — that
  form IS accepted for a payload template's `.$` member. The unit asserts
  `message.startswith(prefix) and suffix in message`, so the recorded sentence has a part
  the check itself does not predict; neither end of it is quoted anywhere.
* the one sentence this service states every value that is no JSONata expression by
  (`'<text>' is not a JSONata expression: an expression is the whole value of the field,
  opened with '{%' and closed with '%}'`), for a text carrying the marks without being one
  expression (a `Fail` state's `Error` that opens an expression it never closes) and for a
  literal string at a member whose value the language evaluates (a `Choice` rule's
  `Condition`). FOUR candidate wordings have now been tried against the recorded units, each
  taken from a sentence family a recording of this API confirms — `Value is not a valid
  JSONata expression` (the family of the recorded `Value is not a valid resource ARN`), `The
  value for the field '<field>' must be a valid JSONata expression` and `… must be a JSONata
  expression` (the family of the recorded `The value for the field '<field>' must be a valid
  JSONPath or a valid intrinsic function call`), and `JSONata expressions must be enclosed in
  {% %}` — and all four diverge, so the recorded sentence is not reachable by derivation and
  the service's own wording was left in place rather than replaced by a fifth guess.

The model documents that a client must not rely on the wording, order or count of these
diagnostics, which is why no wording was guessed into place; they are recorded here so the
wording can be taken off the recorded units when one is at hand.
Traces: stepfunctions.sfn-undefined-variable-is-error-not-warning-in-jsonpath-fields,
stepfunctions.jsonata-malformed-string-and-arguments-schema-validation-messages,
stepfunctions.jsonata-fail-error-and-cause-each-get-their-own-diagnostic

## Evidence
1) `CreateStateMachine accepted a definition it rejects: 'arn:aws:states:…:stateMachine:…sfnvarscope-sm-…'`.
2) `expected FAIL, got {'result': 'OK', 'diagnostics': [], 'truncated': False}`.
3) `UNDEFINED_VARIABLE message has an unexpected shape: "The variable '$waitSeconds' is not defined."`.
4) `plain-string Condition diagnostics: [('ERROR', 'SCHEMA_VALIDATION_FAILED', '/States/Route/Choices[0]/Condition', …)]`.
5) `a bad Error alone must produce exactly one diagnostic naming /States/F/Error: [('ERROR', 'SCHEMA_VALIDATION_FAILED', '/States/F/Error', …)]`.

## Steps to Reproduce
1. CreateStateMachine with the recorded nested Map/Parallel variable-scope definition.
2. ValidateStateMachineDefinition on the recorded static-variable definition.
3. ValidateStateMachineDefinition on a `SecondsPath` naming an unassigned variable, on the
   recorded plain-string `Condition` and `Arguments`, and on a `Fail` state whose `Error`
   opens an expression it never closes.
