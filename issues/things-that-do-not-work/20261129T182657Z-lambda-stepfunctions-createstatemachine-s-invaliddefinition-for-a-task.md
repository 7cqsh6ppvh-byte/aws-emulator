Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: lambda__stepfunctions.lambda-task-resource-naming-the-function-by-name-rejected
Issue-Key: lambda__stepfunctions.lambda-task-resource-naming-the-function-by-name-rejected|run#13|AssertionError|assert (code, message) == ("InvalidDefinition", expected_message), (
Issue-Commit: 351d2c907a2c3341531f1f53ecd485ad66a3a01f

# lambda__stepfunctions: CreateStateMachine's InvalidDefinition for a Task Resource that is not an ARN reports INVALID_RESOURCE and echoes the value instead of AWS's SCHEMA_VALIDATION_FAILED 'Value is not a valid resource ARN'

> _Note: this issue was identified against the code base at commit `351d2c907a2c3341531f1f53ecd485ad66a3a01f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateStateMachine

## Description
Cause 1 of 1: the refusal message for a non-ARN Task Resource carries the wrong diagnosis token and an emulator-authored sentence.

AWS:      Smithy (com.amazonaws.states#AWSStepFunctions): CreateStateMachine declares InvalidDefinition, documented "The provided Amazon States Language definition is not valid" (errorKind client, httpError 400). As recorded, a definition whose Task state names a Lambda function by NAME rather than by ARN is refused with Error.Code InvalidDefinition and Error.Message
  Invalid State Machine Definition: 'SCHEMA_VALIDATION_FAILED: Value is not a valid resource ARN at /States/<StateName>/Resource'
The fixed text is "Invalid State Machine Definition: 'SCHEMA_VALIDATION_FAILED: Value is not a valid resource ARN at " ... "'"; the ONLY variable part is the JSON path of the offending field, derived from the submitted definition (/States/Add/Resource for a state named Add). AWS does not echo the offending value in this message, and it classifies the fault as a schema violation (SCHEMA_VALIDATION_FAILED), the same token it uses for every ASL schema breach.

Emulator: the same request is refused with the right code, InvalidDefinition, but the message reads
  Invalid State Machine Definition: 'INVALID_RESOURCE: The value of the 'Resource' field is invalid: '<function name>' at /States/Add/Resource'
— a different diagnosis token (INVALID_RESOURCE instead of SCHEMA_VALIDATION_FAILED), an emulator-authored sentence in place of AWS's fixed "Value is not a valid resource ARN", and the submitted value echoed into the message. The JSON-path suffix is correct.

Why:      the diagnosis token is the machine-readable part of this message: deployment tooling, CI assertions and error-classification code (CDK/SAM validation gates, sfn-local-style definition tests, log scrapers) branch on SCHEMA_VALIDATION_FAILED and on the documented sentence. A client is told the state machine failed for a reason AWS never reports, so a definition-linting gate that passes here fails on AWS (and vice versa), and the extra echoed value can leak the submitted resource string into logs where AWS emits none.

Fix:      the ASL definition validator's Resource-field rule and its message rendering behind the CreateStateMachine handler — classify a non-ARN Resource as SCHEMA_VALIDATION_FAILED and render AWS's fixed sentence with only the offending field's JSON path interpolated.

RELATED, NOT COVERING: open issues 20261127T221043Z-lambda-stepfunctions-5-net-new-causes-four-definition.md and 20261129T080000Z-stepfunctions-definition-validation-remainder-three.md concern other CreateStateMachine definition rules and carry none of this check's ids; the replay report does not mark this check as owned by either.

Traces:   lambda__stepfunctions.lambda-task-resource-naming-the-function-by-name-rejected.

## Evidence
Failing check (verdict mismatch) lambda__stepfunctions.lambda-task-resource-naming-the-function-by-name-rejected:

  File "check_lambda__stepfunctions_lambda_task_resource_naming_the_function_by_name_rejected.py", line 193, in run
    assert (code, message) == ("InvalidDefinition", expected_message), (
  AssertionError: a function name as Resource should be InvalidDefinition "Invalid State Machine Definition: 'SCHEMA_VALIDATION_FAILED: Value is not a valid resource ARN at /States/Add/Resource'"; got 'InvalidDefinition' "Invalid State Machine Definition: 'INVALID_RESOURCE: The value of the 'Resource' field is invalid: 'sim2real-xsvc-fn-44dd8b1fe014' at /States/Add/Resource'"

Expected (AWS): HTTP 400, Error.Code InvalidDefinition, Error.Message "Invalid State Machine Definition: 'SCHEMA_VALIDATION_FAILED: Value is not a valid resource ARN at /States/<StateName>/Resource'" — fixed text plus the offending field's JSON path only.
Actual (emulator): HTTP 400, Error.Code InvalidDefinition, Error.Message "Invalid State Machine Definition: 'INVALID_RESOURCE: The value of the 'Resource' field is invalid: '<the submitted function name>' at /States/Add/Resource'". The function name in the recording is a per-run value; the requirement is the token SCHEMA_VALIDATION_FAILED, the sentence "Value is not a valid resource ARN", and that no value is echoed.

## Steps to Reproduce
1. Build and boot the emulator from this checkout.
2. iam CreateRole trusted by states.amazonaws.com (any role the emulator accepts for CreateStateMachine).
3. Create any Lambda function and note its NAME (not its ARN).
4. states CreateStateMachine --name m --role-arn <role> --definition '{"StartAt":"Add","States":{"Add":{"Type":"Task","Resource":"<function name>","End":true}}}'.
5. Read Error.Code and Error.Message of the refusal. Against AWS: InvalidDefinition with "Invalid State Machine Definition: 'SCHEMA_VALIDATION_FAILED: Value is not a valid resource ARN at /States/Add/Resource'". Against the emulator: InvalidDefinition with "Invalid State Machine Definition: 'INVALID_RESOURCE: The value of the 'Resource' field is invalid: '<function name>' at /States/Add/Resource'".
6. Or replay the check id in trace_ids.
