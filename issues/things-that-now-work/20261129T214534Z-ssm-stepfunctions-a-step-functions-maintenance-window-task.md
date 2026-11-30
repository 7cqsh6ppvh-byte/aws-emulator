Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ssm__stepfunctions.maintenance-window-step-functions-task-resolves-pseudo-parameters
Issue-Key: ssm__stepfunctions.maintenance-window-step-functions-task-resolves-pseudo-parameters|run#38|AssertionError|assert not mismatched, (
Issue-Commit: 1f919f2c030811cb872c41bdb99b3ca406bfb203

# ssm__stepfunctions: a STEP_FUNCTIONS maintenance-window task passes its Input through verbatim — the {{WINDOW_ID}}/{{WINDOW_TASK_ID}}/{{WINDOW_EXECUTION_ID}}/{{TASK_EXECUTION_ID}}/{{INVOCATION_ID}} pseudo parameters are never resolved

> _Note: this issue was identified against the code base at commit `1f919f2c030811cb872c41bdb99b3ca406bfb203`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
RegisterTaskWithMaintenanceWindow

## Description
Cause 1 of 1: the maintenance-window task invocation does start the state machine and does deliver the registered Input, but it delivers the input template literally — every maintenance-window pseudo parameter arrives as its own placeholder text.
AWS: Smithy: RegisterTaskWithMaintenanceWindow.TaskInvocationParameters.StepFunctions is MaintenanceWindowStepFunctionsParameters with Input (length 0..4096, sensitive) and Name (1..80); the model itself says nothing about substitution, so for the substitution rule this is recorded behavior plus the Systems Manager user guide on maintenance-window pseudo parameters. When SSM runs a window task it rewrites the registered Input before handing it to the target, replacing each {{...}} pseudo parameter with the live id for that invocation: {{WINDOW_ID}} -> the mw-… window id, {{WINDOW_TASK_ID}} -> the registered WindowTaskId, {{WINDOW_EXECUTION_ID}} -> the WindowExecutionId of the run, {{TASK_EXECUTION_ID}} -> the task execution id inside that run, {{INVOCATION_ID}} -> the invocation id. The state machine therefore sees real ids, and its Pass output echoes them.
Emulator: the input the execution receives still holds the literal placeholders. The started execution's input carried exactly the registered keys ['invocation', 'taskExecution', 'window', 'windowExecution', 'windowTask'] and every one of those five values was still the unexpanded '{{INVOCATION_ID}}' / '{{TASK_EXECUTION_ID}}' / '{{WINDOW_ID}}' / '{{WINDOW_EXECUTION_ID}}' / '{{WINDOW_TASK_ID}}' template text — no substitution step runs at all, for any of the five.
Why: a state machine (or any window target) that correlates its run back to the window invocation that started it — writing the WindowExecutionId into its own record, looking the invocation up to report status, keying idempotency on the invocation id — receives an unusable constant instead of an id. Every invocation looks identical, correlation and idempotency both break, and a target that parses the value as an id (pattern-checked mw-… or a UUID) fails outright. This is the whole point of registering a templated Input.
Fix: the maintenance-window task-invocation component in the ssm crate — the step that materialises an invocation and dispatches it to the target — must expand the pseudo parameters in the registered TaskInvocationParameters (StepFunctions.Input, and the same template rule applies to the other task types' parameters) against the ids of the invocation being dispatched, before the target is called; the registered template itself must stay unchanged when read back through GetMaintenanceWindowTask.
Traces: ssm__stepfunctions.maintenance-window-step-functions-task-resolves-pseudo-parameters.

Related but not covering it: the open issues for this service heading, 20261127T125407Z-ssm-stepfunctions-3-causes-a-window-s-step.md (a window's Step Functions task never runs; non-JSON input and a Lambda block wrongly accepted) and 20261129T115232Z-ssm-stepfunctions-a-maintenance-window-step-functions-task.md (the invocation is reported without ExecutionId), are about the task not running and about the invocation record's ExecutionId. Here the task does run and does start the machine; what is wrong is the content of the input it delivers.

## Evidence
Registered StepFunctions Input template (verbatim from the check): {"window": "{{WINDOW_ID}}", "windowTask": "{{WINDOW_TASK_ID}}", "windowExecution": "{{WINDOW_EXECUTION_ID}}", "taskExecution": "{{TASK_EXECUTION_ID}}", "invocation": "{{INVOCATION_ID}}"}.

Expected: DescribeExecution(input) on the started execution holds the live ids — window = the mw-<17 hex> WindowId of the window, windowTask = the WindowTaskId returned by RegisterTaskWithMaintenanceWindow, windowExecution = the run's WindowExecutionId (36-char UUID), taskExecution = that run's task execution id, invocation = the invocation id; the Pass state echoes them. The ids themselves are per-run values; the requirement is that each placeholder is replaced by the corresponding live id.

Actual: "pseudo parameters ['invocation', 'taskExecution', 'window', 'windowExecution', 'windowTask'] were not resolved to the live ids; input keys were ['invocation', 'taskExecution', 'window', 'windowExecution', 'windowTask'], still-literal placeholders ['invocation', 'taskExecution', 'window', 'windowExecution', 'windowTask']" — all five values delivered as the literal {{...}} text. No error, no non-2xx: the divergence is purely in the delivered payload.

## Steps to Reproduce
1. CreateStateMachine with a single Pass state that echoes its input (role trusting states.amazonaws.com).
2. CreateMaintenanceWindow with a one-off at() Schedule a couple of minutes out, Duration=1, Cutoff=0, AllowUnassociatedTargets=true.
3. RegisterTaskWithMaintenanceWindow: TaskType=STEP_FUNCTIONS, TaskArn=<stateMachineArn>, ServiceRoleArn=<window role trusting ssm.amazonaws.com>, Priority=1, TaskInvocationParameters={"StepFunctions": {"Input": "{\"window\":\"{{WINDOW_ID}}\",\"windowTask\":\"{{WINDOW_TASK_ID}}\",\"windowExecution\":\"{{WINDOW_EXECUTION_ID}}\",\"taskExecution\":\"{{TASK_EXECUTION_ID}}\",\"invocation\":\"{{INVOCATION_ID}}\"}"}}.
4. Poll DescribeMaintenanceWindowExecutions(WindowId) until the execution is terminal, then ListExecutions(stateMachineArn) and DescribeExecution(executionArn).
5. json.loads(DescribeExecution['input']) — every value is still its {{...}} placeholder instead of the live id.
