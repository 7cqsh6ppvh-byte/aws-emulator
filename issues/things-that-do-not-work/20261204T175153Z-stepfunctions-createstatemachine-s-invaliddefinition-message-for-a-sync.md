Issue-Severity: LOW
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: stepfunctions.create-express-state-machine-ecs-run-task-sync-rejected
Issue-Shape-Id: com.amazonaws.sfn#AWSStepFunctions
Issue-Key: stepfunctions.create-express-state-machine-ecs-run-task-sync-rejected|run#14|AssertionError|assert express_err == expected, (
Issue-Commit: 41a37a33275e51a59c8990b41953ba07fd79f05e

# stepfunctions: CreateStateMachine's InvalidDefinition message for a '.sync' integration in an EXPRESS machine has a doubled space before 'at /States/...'

> _Note: this issue was identified against the code base at commit `41a37a33275e51a59c8990b41953ba07fd79f05e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateStateMachine

## Description
Cause 1 of 1: CreateStateMachine correctly refuses an EXPRESS state machine whose Task uses a `.sync` service integration, with the right error code and status, but the message body carries two spaces where AWS has one, so the message does not match AWS's text. Failing check: stepfunctions.create-express-state-machine-ecs-run-task-sync-rejected.

AWS: Smithy (com-amazonaws-sfn-awsstepfunctions): CreateStateMachine models InvalidDefinition as a client error with httpError 400 (defaulted). The model does not carry the message text, so the wording is recorded behavior only: AWS answers HTTP 400, Code `InvalidDefinition`, Message `Invalid State Machine Definition: 'SCHEMA_VALIDATION_FAILED: Express state machine does not support '.sync' service integration at /States/<state name>/Resource'`. Its fixed text is `Invalid State Machine Definition: 'SCHEMA_VALIDATION_FAILED: Express state machine does not support '.sync' service integration at /States/` and the trailing `/Resource'`; the single variable part is the offending state's name, taken from the request's definition (the field path pointing at that state's Resource member). There is exactly one space between `integration` and `at`.

Emulator: the status (400) and the code (`InvalidDefinition`) are right and the EXPRESS-specific nature of the refusal is right (the identical definition as STANDARD is accepted), but the message is `Invalid State Machine Definition: 'SCHEMA_VALIDATION_FAILED: Express state machine does not support '.sync' service integration  at /States/RunTask/Resource'` — two spaces between `integration` and `at`. The defect is in how the fixed clause and the appended field path are joined: the path is concatenated with its own leading space onto a clause that already ends in one.

Why: any client that matches, asserts on, or logs-and-diffs this refusal message — a CI test pinning AWS's wording, an IaC provider classifying definition errors by message, a support tool parsing the field path out of the message — sees a message AWS never emits. It also makes the emulator's message non-identical for every validation error that appends a `/States/<state>/...` field path this way, so the discrepancy is not confined to this one definition.

Fix: the CreateStateMachine definition-validation path's message construction for SCHEMA_VALIDATION_FAILED errors in the Step Functions handler — join the fixed clause and the field path with exactly one space, so the rendered message is `... does not support '.sync' service integration at /States/<state name>/Resource'`.

Traces: stepfunctions.create-express-state-machine-ecs-run-task-sync-rejected.

## Evidence
Expected (AWS): {'Code': 'InvalidDefinition', 'Status': 400, 'Message': "Invalid State Machine Definition: 'SCHEMA_VALIDATION_FAILED: Express state machine does not support '.sync' service integration at /States/RunTask/Resource'"} — one space before `at`, and `RunTask` is the offending state's name from the submitted definition.
Actual (emulator): {'Code': 'InvalidDefinition', 'Status': 400, 'Message': "Invalid State Machine Definition: 'SCHEMA_VALIDATION_FAILED: Express state machine does not support '.sync' service integration  at /States/RunTask/Resource'"} — two spaces before `at`.
Assertion from the replay: `AssertionError: CreateStateMachine of an EXPRESS machine using ecs:runTask.sync: expected {...'integration at /States/RunTask/Resource'...}, got {...'integration  at /States/RunTask/Resource'...}` at check line 165.

## Steps to Reproduce
1. CreateRole for states.amazonaws.com (with events:PutRule/PutTargets/DescribeRule on rule/StepFunctionsGetEventsForECSTaskRule, so the STANDARD positive control can be created).
2. Build the definition {"StartAt":"RunTask","States":{"RunTask":{"Type":"Task","Resource":"arn:aws:states:::ecs:runTask.sync","Parameters":{"Cluster":<cluster arn>,"TaskDefinition":<taskdef arn>},"End":true}}}.
3. CreateStateMachine with type=STANDARD and that definition — it succeeds (positive control).
4. CreateStateMachine with type=EXPRESS and the same definition — it is refused 400 InvalidDefinition, but compare Error.Message character-for-character: it contains "service integration  at /States/RunTask/Resource" with a doubled space instead of "service integration at /States/RunTask/Resource".
5. Re-replay the check in trace_ids to confirm.
