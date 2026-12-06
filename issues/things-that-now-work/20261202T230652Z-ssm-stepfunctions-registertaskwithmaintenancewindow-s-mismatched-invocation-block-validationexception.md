Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ssm__stepfunctions.step-functions-task-with-lambda-invocation-block-rejected
Issue-Key: ssm__stepfunctions.step-functions-task-with-lambda-invocation-block-rejected|run#17|AssertionError|assert alone == _MISMATCH, f"a Lambda entry on a STEP_FUNCTIONS task answered {alone!r}"
Issue-Commit: 19f9cdd389a9c253e154f4656b7e327263d2f009

# ssm__stepfunctions: RegisterTaskWithMaintenanceWindow's mismatched-invocation-block ValidationException message is emulator-authored (model prose) instead of AWS's "Task Invocation Parameters must contain an entry only for the Task Type specified in the Window Task."

> _Note: this issue was identified against the code base at commit `19f9cdd389a9c253e154f4656b7e327263d2f009`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
RegisterTaskWithMaintenanceWindow

## Description
REOPENS 20261127T125407Z-ssm-stepfunctions-3-causes-a-window-s-step.md: its fix left the call refused. That issue's Cause 3 of 3 was exactly this check (it is listed in that file's Issue-Trace-Ids); the registration is now refused, but with a message AWS never sends, so the check still fails on the refusal's rendering rather than on its absence.

Cause 1 of 1: the ValidationException raised for TaskInvocationParameters carrying a block of another task type states the model's documentation prose rather than the service's refusal message.

AWS: RegisterTaskWithMaintenanceWindow refuses a registration whose TaskInvocationParameters carry an entry for a task type other than TaskType with HTTP 400, error code ValidationException, and the message "Task Invocation Parameters must contain an entry only for the Task Type specified in the Window Task." That whole sentence is FIXED text — it is one statement about the structure as a whole and has no variable part: no member name, task type, window id or value from the request is interpolated into it. Smithy: RegisterTaskWithMaintenanceWindow input member TaskInvocationParameters targets MaintenanceWindowTaskInvocationParameters, documented "The parameters that the task should use during execution. Populate only the fields that match the task type. All other fields should be empty"; TaskType is the MaintenanceWindowTaskType enum (AUTOMATION | LAMBDA | RUN_COMMAND | STEP_FUNCTIONS). ValidationException is not in this operation's modeled errors list (DoesNotExistException, FeatureNotAvailableException, IdempotentParameterMismatch, InternalServerError, ResourceLimitExceededException), so the code/status/message for this refusal are recorded behavior only, as the replayed check asserts them.

Emulator: refuses with the right code (ValidationException) but the message "Populate only the fields that match the task type. All other fields should be empty." — the member's documentation sentence, lower-cased-into-a-message, not the service's refusal text. The refusal is raised for both shapes of the violation the check exercises (a Lambda entry alone on a STEP_FUNCTIONS task, and a Lambda entry beside the matching StepFunctions one), so both answer the wrong message.

Why: a client that branches on the refusal text — matching the documented "Task Invocation Parameters must contain an entry only for the Task Type specified in the Window Task." sentence to tell a mis-typed invocation block apart from the other ValidationExceptions this write raises (for example "The Input parameter for Step Functions must be valid JSON.") — never matches, so the mis-typed-block case is reported to operators and to IaC tooling as an unrecognised validation failure. Because the first assertion fails, the rest of the check never ran: the emulator's handling of the accepted StepFunctions-only registration (that the refusals left no task on the window, and that GetMaintenanceWindowTask/DescribeMaintenanceWindowTasks report the stored TaskType, TaskArn and TaskInvocationParameters) is unverified here.

Fix: the refusal-message constant for this rule in the maintenance-window invocation-parameter validation, shared by the register and the update (both writes read the same violation function, so changing it in one place keeps them agreeing). The JSON-document refusals in the same function are not in scope.

Traces: ssm__stepfunctions.step-functions-task-with-lambda-invocation-block-rejected.

## Evidence
Check ssm__stepfunctions.step-functions-task-with-lambda-invocation-block-rejected, first assertion:

  AssertionError: a Lambda entry on a STEP_FUNCTIONS task answered ('ValidationException', 'Populate only the fields that match the task type. All other fields should be empty.')

Expected (AWS): code 'ValidationException', message 'Task Invocation Parameters must contain an entry only for the Task Type specified in the Window Task.' (HTTP 400).
Actual (emulator): code 'ValidationException' (correct), message 'Populate only the fields that match the task type. All other fields should be empty.'

Fixed text vs values: the expected message is entirely fixed text; nothing in it comes from the request or from state. The emulator's text is the model's documentation sentence for TaskInvocationParameters.

Source of the emulator's text: services/service-com-amazonaws-ssm-amazonssm/src/state/maintenance_window_task_parameters.rs lines 121-122 (const MISMATCHED_BLOCK), returned at line 150 by invocation_parameters_violation, raised as a 400 ValidationException from services/service-com-amazonaws-ssm-amazonssm/src/ops/register_task_with_maintenance_window.rs lines 321-330. The crate's own unit test at lines 290-309 of the state file pins the diverging wording.

## Steps to Reproduce
1. iam CreateRole with a states.amazonaws.com trust policy; sfn CreateStateMachine with a trivial {"StartAt":"Stop","States":{"Stop":{"Type":"Succeed"}}} definition and that role.
2. ssm CreateMaintenanceWindow (any schedule, Duration=3, Cutoff=1, AllowUnassociatedTargets=false).
3. ssm RegisterTaskWithMaintenanceWindow with WindowId from step 2, TaskArn = the state machine ARN, TaskType="STEP_FUNCTIONS", Priority=3 and TaskInvocationParameters={"Lambda": {"Payload": "{\"scope\":\"quarterly\"}"}}.
   Observe: 400 ValidationException with message 'Populate only the fields that match the task type. All other fields should be empty.'
   Expected: 400 ValidationException with message 'Task Invocation Parameters must contain an entry only for the Task Type specified in the Window Task.'
4. Repeat step 3 with TaskInvocationParameters={"StepFunctions": {"Input": "{\"scope\":\"quarterly\"}", "Name": "quarterly-audit"}, "Lambda": {"Payload": "..."}} — same expected message.
5. Then register with only the StepFunctions entry and confirm DescribeMaintenanceWindowTasks lists exactly that one task and GetMaintenanceWindowTask round-trips TaskType/TaskArn/TaskInvocationParameters (not reached today).
