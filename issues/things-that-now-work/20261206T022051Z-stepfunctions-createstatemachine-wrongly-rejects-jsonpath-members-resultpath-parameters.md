Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: stepfunctions.map-iteration-output-over-payload-quota-escapes-sole-named-catcher-rejected stepfunctions.map-iteration-parameters-over-payload-quota-escape-named-data-limit-catch-rejected
Issue-Shape-Id: com.amazonaws.sfn#AWSStepFunctions
Issue-Key: sfn|CreateStateMachine|InvalidDefinition
Issue-Commit: ca5f0d3b83172047e6d59fbfd3abdd064864aa65

# stepfunctions: CreateStateMachine wrongly rejects JSONPath members (ResultPath, Parameters) on ItemProcessor sub-states when the parent Map state declares QueryLanguage: JSONata

> _Note: this issue was identified against the code base at commit `ca5f0d3b83172047e6d59fbfd3abdd064864aa65`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateStateMachine

## Description
One root cause, reached by two behavioral checks.

Cause 1 of 1 — the definition validator propagates a state-level `QueryLanguage` into the states of that state's sub-workflow, then refuses those sub-states' JSONPath-only members.

AWS: `QueryLanguage` is settable at the top level of an ASL definition (where it is the default for every state) or on an INDIVIDUAL state, where it overrides the default for that state only. A Map state's `ItemProcessor` is a sub-workflow with its own `States`; those states take the state machine's top-level query language (JSONPath by default) and are NOT re-languaged by the `QueryLanguage` the enclosing Map state carries. Recorded behavior: a definition whose Map state is `"QueryLanguage": "JSONata"` (using `Items`, `Output`, `Catch[].Output` with `{% %}` expressions) and whose `ItemProcessor.States.Fill` is a plain JSONPath `Pass` state carrying `ResultPath` (first check) or `Parameters` with `.$` members (second check) is ACCEPTED: CreateStateMachine returns 200 with a `stateMachineArn`, and the checks go on to exercise the 256 KiB state payload quota and the `States.DataLimitExceeded` catcher. Smithy: CreateStateMachine takes `definition` (required, length 1..1048576) and models `InvalidDefinition` (client error, HTTP 400) for a definition AWS does reject — AWS does not reject this one.

Emulator: CreateStateMachine refuses the create with HTTP 400, error code `InvalidDefinition`, and message `Invalid State Machine Definition: 'SCHEMA_VALIDATION_FAILED: state '<sub-state name>' is written in 'JSONata', so it must not carry the 'JSONPath' member '<member>' at <definition path>'`. In the two observed cases `<sub-state name>` is the ItemProcessor state, `<member>` is `ResultPath` / `Parameters`, and `<definition path>` is `/States/Expand/ItemProcessor/States/Fill/ResultPath` and `/States/Expand/ItemProcessor/States/Fill/Parameters`. Fixed text of that emulator sentence is everything outside the three substitutions; the state name, member name and JSON path come from the submitted definition. Two separate problems are visible in it: (a) the rejection itself is spurious — AWS accepts the definition; (b) even where a JSONata/JSONPath member clash IS real, AWS's SCHEMA_VALIDATION_FAILED text does not read like this sentence (AWS words a member it will not accept at a location as `Field '<member>' is not supported at <path>`), so the wording is emulator-authored.

Why: a client cannot create any state machine that mixes query languages across a Map boundary — the documented and extremely common migration shape, where a JSONata Map fans out over an unchanged JSONPath inner workflow. The create fails at 400 before anything runs, so every downstream behavior of such a machine (iteration payload quotas, `States.DataLimitExceeded` catchers, Map `Output` evaluation) is unreachable. A client that treats `InvalidDefinition` as "my definition is wrong" will rewrite a definition AWS accepts verbatim.

Fix: the ASL definition validator's query-language resolution for nested workflows — resolve each state's effective query language from its own `QueryLanguage` member falling back to the TOP-LEVEL definition default, never from the enclosing Map/Parallel state, before applying the JSONata/JSONPath member-exclusion rule; and align the SCHEMA_VALIDATION_FAILED sentence with AWS's `Field '<member>' is not supported at <path>` wording for the cases that genuinely are rejections.

Traces: stepfunctions.map-iteration-output-over-payload-quota-escapes-sole-named-catcher-rejected (ResultPath), stepfunctions.map-iteration-parameters-over-payload-quota-escape-named-data-limit-catch-rejected (Parameters).

## Evidence
Check stepfunctions.map-iteration-output-over-payload-quota-escapes-sole-named-catcher-rejected:
  botocore.errorfactory.InvalidDefinition: An error occurred (InvalidDefinition) when calling the CreateStateMachine operation: Invalid State Machine Definition: 'SCHEMA_VALIDATION_FAILED: state 'Fill' is written in 'JSONata', so it must not carry the 'JSONPath' member 'ResultPath' at /States/Expand/ItemProcessor/States/Fill/ResultPath'

Check stepfunctions.map-iteration-parameters-over-payload-quota-escape-named-data-limit-catch-rejected:
  botocore.errorfactory.InvalidDefinition: An error occurred (InvalidDefinition) when calling the CreateStateMachine operation: Invalid State Machine Definition: 'SCHEMA_VALIDATION_FAILED: state 'Fill' is written in 'JSONata', so it must not carry the 'JSONPath' member 'Parameters' at /States/Expand/ItemProcessor/States/Fill/Parameters'

Expected (recorded AWS): CreateStateMachine returns 200 with stateMachineArn for both definitions; the Map state alone is JSONata and its ItemProcessor state remains JSONPath. Offending definition shape (state names are per-check values, the shape is the requirement):
  {"StartAt": "Expand", "States": {"Expand": {"Type": "Map", "QueryLanguage": "JSONata", "Items": "{% $states.input.items %}", "ItemProcessor": {"ProcessorConfig": {"Mode": "INLINE"}, "StartAt": "Fill", "States": {"Fill": {"Type": "Pass", "ResultPath": "$.copy", "End": true}}}, "Output": {...}, "Catch": [{"ErrorEquals": ["States.DataLimitExceeded"], ...}], "Next": "Done"}, ...}}
Actual: HTTP 400 / InvalidDefinition, as quoted above. No state machine is created, so neither check reaches its StartExecution assertions.

## Steps to Reproduce
1. Call CreateStateMachine with type STANDARD or EXPRESS and a definition whose top level declares NO QueryLanguage (so the default is JSONPath), containing one Map state with "QueryLanguage": "JSONata" and JSONata members (Items/Output/Catch[].Output using {% %}).
2. Inside that Map's ItemProcessor, give the single Pass state a JSONPath-only member — "ResultPath": "$.copy" (or "Parameters": {"a.$": "$.s", "b.$": "$.s"}).
3. Observe the response. AWS answers 200 with a stateMachineArn; the emulator answers 400 InvalidDefinition with SCHEMA_VALIDATION_FAILED naming the ItemProcessor state as JSONata.
4. Same call with the inner state's members removed succeeds on the emulator, confirming the parent's QueryLanguage is being inherited by the sub-state.
