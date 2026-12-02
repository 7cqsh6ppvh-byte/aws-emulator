Issue-Source: trace-sweep-divergence
Issue-Trace: describe-map-run-arn-length-bounds
Issue-Step: task#2
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: describe-map-run-arn-length-bounds states-delete-state-machine-arn-length-bounds states-delete-state-machine-version-arn-length-bounds
Issue-Shape-Id: com.amazonaws.sfn#AWSStepFunctions
Issue-Key: states|DescribeMapRun|4xx->4xx|$.__type
Issue-Key: states|DescribeMapRun|4xx->4xx|$.message
Issue-Key: states|DeleteStateMachine|4xx->4xx|$.__type
Issue-Key: states|DeleteStateMachine|4xx->4xx|$.message
Issue-Key: states|DeleteStateMachineVersion|4xx->4xx|$.__type
Issue-Key: states|DeleteStateMachineVersion|4xx->4xx|$.message
Issue-Commit: ca82a4b0a421af6fa4822ddba069aca197eb4ac6

# states: over-length ARN inputs refused InvalidArn instead of the coral ValidationException length constraint

> _Note: this issue was identified against the code base at commit `ca82a4b0a421af6fa4822ddba069aca197eb4ac6`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeMapRun

## Description
Three causes, all on service `states`, all the same fault in one place: when an ARN-typed input member is submitted LONGER than its modelled @length maximum, AWS rejects the request in the generic constraint-validation stage with the coral ValidationException and the standard "1 validation error detected" sentence, while the emulator skips that stage and lets the handler's ARN parser refuse the value with InvalidArn and an "Invalid Arn: 'Invalid ARN prefix: ...'" sentence. The three causes are three distinct operations/members with their own fixture step; the constraint-ordering stage is shared, but each operation's refusal carries its own member name and its own limit, so each must be re-replayed.

NOTE on neighbouring issues: the open issue 20261201T060224Z-states-map-run-child-execution-arns-and-invalid.md also concerns states ARN handling, but its recorded keys cover DescribeStateMachineForExecution $.__type/$.message and ListExecutions $.executions[*] ARNs only, and the replay report marks none of the three clusters below as owned by it. The issue 20261127T165543Z-states-arn-validation-and-response-arn-construction-diverge.md is RESOLVED and therefore covers nothing here. All three causes are filed here and all three must be closed before submitting: re-replay EVERY fixture#step binding named under Traces, not only the representative.

General rule for all three causes. AWS's refusal for an over-length member is 400 with __type `com.amazon.coral.validate#ValidationException` and message `1 validation error detected: Value '<submitted value>' at '<memberName>' failed to satisfy constraint: Member must have length less than or equal to <the member's @length max>`. Fixed text: `1 validation error detected: Value '`, `' at '`, `' failed to satisfy constraint: Member must have length less than or equal to `. Variable parts: the caller's submitted value (echoed in full, not truncated), the input member's wire name, and the member's modelled maximum. The emulator instead answers 400 with __type `InvalidArn` (bare, with no namespace prefix) and message `Invalid Arn: '<parser diagnosis>: <submitted value>'`. The probe strings in the recordings ('qqqq…', 'vvvv…', 'map-run-reference-qqqq…') are per-run filler and are not part of the requirement; the error code, the member name, the limit and the fixed sentence text are.

Cause 1 of 3 (representative) — DescribeMapRun with an over-length mapRunArn.
AWS: Smithy (services/service-com-amazonaws-sfn-awsstepfunctions/smithy-model/com-amazonaws-sfn-awsstepfunctions.json): DescribeMapRun input mapRunArn -> LongArn, required, @length 1..2000; declared errors InvalidArn (client, 400) and ResourceNotFound (client, 404) — ValidationException is NOT declared on this operation, it is the service-framework constraint error. Recorded behavior: a mapRunArn longer than 2000 is answered 400 with __type `com.amazon.coral.validate#ValidationException` and the "1 validation error detected: Value '<mapRunArn>' …" sentence; the recorded message in the replay detail is captured truncated past the echoed value, so the member name and limit in it are taken from the model (`mapRunArn`, 2000). The ARN parser never runs — length is screened first.
Emulator: 400 with __type `InvalidArn` and an ARN-parse message, i.e. the handler's ARN screen runs before (instead of) the @length constraint check.
Why: a client gets a different modelled error than AWS — InvalidArn rather than ValidationException — so SDK error-type matching, catch blocks and retry classification keyed on the constraint error never fire, and the diagnosis blames ARN syntax rather than the length bound the caller actually violated.
Fix: the input-validation stage of the DescribeMapRun handler — evaluate the member's @length constraint and raise the coral ValidationException before the handler's ARN-shape screen.
Traces: describe-map-run-arn-length-bounds#task#2.

Cause 2 of 3 — DeleteStateMachine with an over-length stateMachineArn.
AWS: Smithy: DeleteStateMachine input stateMachineArn -> Arn, required, @length 1..256; declared errors InvalidArn (client, 400) and ValidationException (client, 400). Recorded behavior: a stateMachineArn longer than 256 is answered 400 with __type `com.amazon.coral.validate#ValidationException` and message `1 validation error detected: Value '<stateMachineArn>' at 'stateMachineArn' failed to satisfy constraint: Member must have length less than or equal to 256`.
Emulator: 400 with __type `InvalidArn` and message `Invalid Arn: 'Invalid ARN prefix: <stateMachineArn>'`.
Why: as above — wrong error code for the condition, and the message blames the ARN prefix instead of naming the member and its 256-byte maximum, which is what the caller must fix.
Fix: the input-validation stage of the DeleteStateMachine handler — run the @length check on stateMachineArn ahead of the ARN-prefix screen.
Traces: states-delete-state-machine-arn-length-bounds#task#6.

Cause 3 of 3 — DeleteStateMachineVersion with an over-length stateMachineVersionArn.
AWS: Smithy: DeleteStateMachineVersion input stateMachineVersionArn -> LongArn, required, @length 1..2000; declared errors ConflictException (409), InvalidArn (400) and ValidationException (400). Recorded behavior: a stateMachineVersionArn longer than 2000 is answered 400 with __type `com.amazon.coral.validate#ValidationException` and the "1 validation error detected: Value '<stateMachineVersionArn>' at 'stateMachineVersionArn' failed to satisfy constraint: Member must have length less than or equal to 2000" sentence; the recorded message in the replay detail is captured truncated past the echoed value, so the member name and limit are taken from the model.
Emulator: 400 with __type `InvalidArn` and an ARN-parse message.
Why: as above.
Fix: the input-validation stage of the DeleteStateMachineVersion handler — same ordering correction; if the three handlers share a validation helper, the ordering fix belongs there and must be applied to all ARN-typed members of the service.
Traces: states-delete-state-machine-version-arn-length-bounds#task#5.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout: emulator_up=true, 108 fixtures replayed, 1146 steps, 1123 passed, 23 mismatched, 0 blocked/errored, score 98.0%. Expected = recorded AWS response, actual = emulator. None of the three clusters below carries a stub_path or an owned_by entry.

Cause 1 — DescribeMapRun, fixture describe-map-run-arn-length-bounds step task#2, expected 400 / actual 400, diverging keys $.__type,$.message (divergence_key service=states|DescribeMapRun|status=400->400|keys=$.__type,$.message), affected_count=1:
  $.__type: expected 'com.amazon.coral.validate#ValidationException', got 'InvalidArn'
  $.message: expected "1 validation error detected: Value 'map-run-reference-qqqq…' …" (recorded detail truncated past the echoed value; per the model the clause is "at 'mapRunArn' failed to satisfy constraint: Member must have length less than or equal to 2000"), got the emulator's ARN-parse sentence.

Cause 2 — DeleteStateMachine, fixture states-delete-state-machine-arn-length-bounds step task#6, expected 400 / actual 400, diverging keys $.__type,$.message (divergence_key service=states|DeleteStateMachine|status=400->400|keys=$.__type,$.message), affected_count=1:
  $.__type: expected 'com.amazon.coral.validate#ValidationException', got 'InvalidArn'
  $.message: expected "1 validation error detected: Value 'qqqq…' at 'stateMachineArn' failed to satisfy constraint: Member must have length less than or equal to 256", got "Invalid Arn: 'Invalid ARN prefix: qqqq…'"

Cause 3 — DeleteStateMachineVersion, fixture states-delete-state-machine-version-arn-length-bounds step task#5, expected 400 / actual 400, diverging keys $.__type,$.message (divergence_key service=states|DeleteStateMachineVersion|status=400->400|keys=$.__type,$.message), affected_count=1:
  $.__type: expected 'com.amazon.coral.validate#ValidationException', got 'InvalidArn'
  $.message: expected "1 validation error detected: Value 'vvvv…' …" (recorded detail truncated past the echoed value; per the model the clause is "at 'stateMachineVersionArn' failed to satisfy constraint: Member must have length less than or equal to 2000"), got the emulator's ARN-parse sentence.

Model evidence (services/service-com-amazonaws-sfn-awsstepfunctions/smithy-model/com-amazonaws-sfn-awsstepfunctions.json): DescribeMapRun.mapRunArn -> LongArn required @length 1..2000, errors InvalidArn/ResourceNotFound; DeleteStateMachine.stateMachineArn -> Arn required @length 1..256, errors InvalidArn/ValidationException; DeleteStateMachineVersion.stateMachineVersionArn -> LongArn required @length 1..2000, errors ConflictException/InvalidArn/ValidationException.

Hypothesis (neither model nor recording states it): AWS applies the framework-level @length constraint check to every ARN-typed member before the operation handler parses the ARN, which is why a value that is both over-length and not ARN-shaped is reported as a length violation rather than as a bad ARN.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay trace set simparity-wire-aws-v1.
2. Cause 1: fixture describe-map-run-arn-length-bounds, step task#2 — call DescribeMapRun with a mapRunArn longer than the member's 2000-byte maximum. Assert 400 with __type com.amazon.coral.validate#ValidationException and message "1 validation error detected: Value '<submitted value>' at 'mapRunArn' failed to satisfy constraint: Member must have length less than or equal to 2000"; observe 400 with __type InvalidArn and an ARN-parse message instead.
3. Cause 2: fixture states-delete-state-machine-arn-length-bounds, step task#6 — call DeleteStateMachine with a stateMachineArn longer than 256 bytes. Assert 400 com.amazon.coral.validate#ValidationException with "… at 'stateMachineArn' failed to satisfy constraint: Member must have length less than or equal to 256"; observe 400 InvalidArn "Invalid Arn: 'Invalid ARN prefix: <submitted value>'".
4. Cause 3: fixture states-delete-state-machine-version-arn-length-bounds, step task#5 — call DeleteStateMachineVersion with a stateMachineVersionArn longer than 2000 bytes. Assert 400 com.amazon.coral.validate#ValidationException with "… at 'stateMachineVersionArn' failed to satisfy constraint: Member must have length less than or equal to 2000"; observe 400 InvalidArn.
5. All three fixture steps must replay clean before closing this issue.
