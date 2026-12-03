Issue-Source: trace-sweep-divergence
Issue-Trace: describe-state-machine-for-execution-arn-length-bound
Issue-Step: task#9
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: describe-state-machine-for-execution-arn-length-bound states-map-run-listings-max-results-bounds
Issue-Shape-Id: com.amazonaws.sfn#AWSStepFunctions
Issue-Key: states|DescribeStateMachineForExecution|4xx->4xx|$.message
Issue-Key: states|ListExecutions|2xx->2xx|$.executions[*].stateMachineArn
Issue-Related: 20261127T165543Z-states-arn-validation-and-response-arn-construction-diverge.md
Issue-Commit: 105ace064c29631bc048cf48ea0af18f3418eaac

# states: Map Run child-execution ARNs and invalid-ARN refusal diverge

> _Note: this issue was identified against the code base at commit `105ace064c29631bc048cf48ea0af18f3418eaac`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeStateMachineForExecution

## Description
Two causes, both on service `states`, both in how the emulator screens and builds Step Functions ARNs: a structurally invalid executionArn is refused with the wrong modelled error and sentence, and the ARNs projected for a Map Run's child executions are built with the wrong resource type and without the Map Run path segment. Related open issue 20261127T165543Z-states-arn-validation-and-response-arn-construction-diverge.md describes neighbouring ARN faults, but the replay report does not mark either cause below as owned by it (its recorded keys cover $.__type for DescribeStateMachineForExecution and $.executions[*].executionArn for ListExecutions only, while these clusters also diverge on $.message and on $.executions[*].stateMachineArn), so both are filed here; a fixer should treat the two issues together.

Both causes must be closed before submitting: re-replay BOTH fixture#step bindings named under Traces, not only the representative.

Cause 1 of 2 — a structurally invalid executionArn is refused as a generic length violation instead of InvalidArn (representative).
AWS: Smithy (services/service-com-amazonaws-sfn-awsstepfunctions/smithy-model/com-amazonaws-sfn-awsstepfunctions.json): DescribeStateMachineForExecution input executionArn -> Arn, required, @length 1..256; declared errors include InvalidArn (client, 400, doc "The provided Amazon Resource Name (ARN) is not valid.") and ExecutionDoesNotExist. Recorded behavior: when the submitted executionArn is not a valid execution ARN (here the region segment is empty, arn:aws:states::<account>:execution:<...>), AWS screens ARN SYNTAX before the @length constraint and answers 400 with __type `com.amazonaws.swf.service.v2.model#InvalidArn` and message `Invalid Arn: 'Resource path not valid: <submitted executionArn>'`. Fixed text of that message: `Invalid Arn: 'Resource path not valid: ` ... `'`; the only variable part is the caller's ARN, reproduced in full from the request.
Emulator: 400 with __type `ValidationException` and the generic constraint sentence `1 validation error detected: Value '<executionArn>' at 'executionArn' failed to satisfy constraint: Member must have length less than or equal to 256` — the length check is evaluated first and the ARN-shape check never runs.
Why: the client gets a different modelled error shape than AWS — code `ValidationException` instead of `InvalidArn` — so SDK error-type matching, catch blocks and retry classification keyed on InvalidArn never fire, and the diagnosis blames length rather than the malformed resource path, which is what a caller must fix.
Fix: the ARN-screening stage of the DescribeStateMachineForExecution handler's input validation — run the ARN-shape/resource-path check ahead of the generic @length constraint check and raise InvalidArn with AWS's "Resource path not valid" sentence.
Traces: describe-state-machine-for-execution-arn-length-bound#task#9.

Cause 2 of 2 — Map Run child executions are listed with the wrong executionArn resource type and a stateMachineArn missing the Map Run segment.
AWS: Smithy: ListExecutions input mapRunArn -> LongArn @length 1..2000; output executions -> ExecutionList of ExecutionListItem, whose executionArn ("The Amazon Resource Name (ARN) that identifies the execution") and stateMachineArn ("The Amazon Resource Name (ARN) of the state machine that ran the execution") are both required. Recorded behavior: ListExecutions called with a mapRunArn returns the Map Run's CHILD workflow executions, and for an EXPRESS Map Run each item carries executionArn `arn:aws:states:<region>:<account>:express:<state-machine-name>/<map-run-id>:<child-execution-name>:<child-execution-id>` — the `express` resource type plus the map-run and child-execution segments — and stateMachineArn `arn:aws:states:<region>:<account>:stateMachine:<state-machine-name>/<map-run-id>`, i.e. the state machine ARN qualified with the Map Run id path segment.
Emulator: builds executionArn `arn:aws:states:<region>:<account>:execution:<state-machine-name>/<id>:<id>` — the `execution` resource type instead of `express`, with one identifier segment fewer — and stateMachineArn as the bare `arn:aws:states:<region>:<account>:stateMachine:<state-machine-name>`, dropping the Map Run path segment entirely.
Why: these ARNs are the handles a client uses for follow-up calls (DescribeExecution, GetExecutionHistory, RedriveExecution) and for correlating child executions back to their Map Run and its state machine. An ARN with the wrong resource type and arity is not resolvable, and a stateMachineArn that omits the Map Run segment makes every child execution of every Map Run look like a direct execution of the parent state machine, so child executions cannot be distinguished or matched against the ARN form CloudWatch/EventBridge records carry.
Fix: the ARN construction used where the ListExecutions handler projects Map Run child executions into ExecutionListItem — select the resource type from the state machine / Map Run type (`express` for an EXPRESS Map Run), emit the full state-machine/map-run/child-execution segment structure for executionArn, and qualify stateMachineArn with the Map Run id segment.
Traces: states-map-run-listings-max-results-bounds#task#9.

Regions, account numbers, generated names and uuids in the ARNs quoted above are per-run values and are not requirements; the resource type, the segment structure, the error code and the fixed sentence text are.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout: emulator_up=true, 108 fixtures, 1146 steps, 1120 passed, 26 mismatched, score 97.7%. Expected = recorded AWS response, actual = emulator.

Cause 1 — DescribeStateMachineForExecution, fixture describe-state-machine-for-execution-arn-length-bound step task#9, expected 400 / actual 400, diverging keys $.__type,$.message (divergence_key service=states|DescribeStateMachineForExecution|status=400->400|keys=$.__type,$.message):
  $.__type: expected 'com.amazonaws.swf.service.v2.model#InvalidArn', got 'ValidationException'
  $.message: expected "Invalid Arn: 'Resource path not valid: arn:aws:states::000000000000:execution:execution-arn-length-probe-...-ez'", got "1 validation error detected: Value 'arn:aws:states::000000000000:execution:execution-arn-length-probe-...-ez' at 'executionArn' failed to satisfy constraint: Member must have length less than or equal to 256"
  cluster affected_count = 1.

Cause 2 — ListExecutions, fixture states-map-run-listings-max-results-bounds step task#9, expected 200 / actual 200, diverging keys $.executions[0].executionArn,$.executions[0].stateMachineArn (divergence_key service=states|ListExecutions|status=200->200|keys=$.executions[0].executionArn,$.executions[0].stateMachineArn):
  $.executions[0].executionArn: expected 'arn:aws:states:us-west-2:000000000000:express:sim2real-probe-sfn-mrpage-dca2bcf9/add01803-87a0-385c-b247-1180b375b8d9:b7a1d1b2-dc1e-3b91-beb4-2d81f947d4a5:cbf600c3-5d96-410d-8183-0ebe6f260f1b', got 'arn:aws:states:us-west-2:000000000000:execution:sim2real-probe-sfn-mrpage-dca2bcf9/8a2964b5-742c-3155-8b62-84bb03f2a29a:cbc858aa-8f07-4af1-b598-851f257bd633'
  $.executions[0].stateMachineArn: expected 'arn:aws:states:us-west-2:000000000000:stateMachine:sim2real-probe-sfn-mrpage-dca2bcf9/add01803-87a0-385c-b247-1180b375b8d9', got 'arn:aws:states:us-west-2:000000000000:stateMachine:sim2real-probe-sfn-mrpage-dca2bcf9'
  (the uuids and the probe name differ per run; the divergence is the `express` vs `execution` resource type, the missing identifier segment, and the missing `/<map-run-id>` segment on stateMachineArn)
  cluster affected_count = 1.

Model evidence (services/service-com-amazonaws-sfn-awsstepfunctions/smithy-model/com-amazonaws-sfn-awsstepfunctions.json): DescribeStateMachineForExecution errors = ExecutionDoesNotExist, InvalidArn, Kms* (all client/400); input executionArn -> Arn required @length 1..256. ListExecutions input mapRunArn -> LongArn @length 1..2000; ExecutionListItem.executionArn and .stateMachineArn -> Arn, both required; ExecutionListItem.mapRunArn/itemCount returned only when mapRunArn was specified in the call.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay trace set simparity-wire-aws-v1.
2. Cause 1: fixture describe-state-machine-for-execution-arn-length-bound, step task#9 — call DescribeStateMachineForExecution with an executionArn that is both over 256 bytes and structurally invalid (empty region segment). Assert 400 with __type com.amazonaws.swf.service.v2.model#InvalidArn and message "Invalid Arn: 'Resource path not valid: <the submitted ARN>'"; observe 400 ValidationException with the "Member must have length less than or equal to 256" sentence.
3. Cause 2: fixture states-map-run-listings-max-results-bounds, step task#9 — call ListExecutions with the mapRunArn of an EXPRESS Map Run and assert, for each executions[] item, that executionArn uses the `express` resource type with the <state-machine-name>/<map-run-id>:<child-execution-name>:<child-execution-id> segment structure and that stateMachineArn is the state machine ARN qualified with /<map-run-id>; observe the `execution` resource type with one segment fewer and an unqualified stateMachineArn.
4. Both steps must replay clean before closing this issue.
