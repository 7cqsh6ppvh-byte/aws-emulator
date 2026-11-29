Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ssm__stepfunctions.maintenance-window-step-functions-task-resolves-pseudo-parameters
Issue-Key: ssm__stepfunctions.maintenance-window-step-functions-task-resolves-pseudo-parameters|run#32|KeyError|execution = sfn.describe_execution(executionArn=invocation["ExecutionId"])
Issue-Commit: b2c06221baeea329a8aa8b4ef8e97f1a385dd9ae

# ssm__stepfunctions: a maintenance-window STEP_FUNCTIONS task invocation is reported without ExecutionId, so nothing links the invocation to the execution it started

> _Note: this issue was identified against the code base at commit `b2c06221baeea329a8aa8b4ef8e97f1a385dd9ae`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeMaintenanceWindowExecutionTaskInvocations

## Description
Cause 1 of 1: DescribeMaintenanceWindowExecutionTaskInvocations omits the ExecutionId member from a STEP_FUNCTIONS task invocation.
AWS: Smithy (ssm): DescribeMaintenanceWindowExecutionTaskInvocations answers WindowExecutionTaskInvocationIdentities, a list of MaintenanceWindowExecutionTaskInvocationIdentity whose member ExecutionId (target MaintenanceWindowExecutionTaskExecutionId) is documented "The ID of the action performed in the service that actually handled the task invocation. If the task type is RUN_COMMAND, this value is the command ID." For TaskType STEP_FUNCTIONS that id is the Step Functions execution the window started, and the recording uses it directly as sfn DescribeExecution's executionArn: the execution resolves, belongs to the state machine the task named, and its input is the task's Input with the window pseudo parameters resolved.
Emulator: the invocation identity comes back for the finished window execution with Status SUCCESS, TaskType STEP_FUNCTIONS, WindowExecutionId, TaskExecutionId and InvocationId, but with no ExecutionId member at all — reading it raises KeyError: 'ExecutionId'.
Why: there is no link at all from a window task invocation to what it ran, so a caller cannot read the started execution's status, input or output from the window, and cannot verify that the window's pseudo parameters ({{WINDOW_ID}}, {{WINDOW_TASK_ID}}, {{WINDOW_EXECUTION_ID}}, {{TASK_EXECUTION_ID}}, {{INVOCATION_ID}}) were resolved into the Step Functions input. Every monitoring or audit flow that pivots from a maintenance window to the work it performed dead-ends.
Fix: the maintenance-window task runner must record the started Step Functions execution ARN on the invocation record, and the DescribeMaintenanceWindowExecutionTaskInvocations handler must project it as ExecutionId (the same value belongs on GetMaintenanceWindowExecutionTaskInvocation).
Note: open issue 20261127T125407Z-ssm-stepfunctions-3-causes-a-window-s-step lists this same check under its Cause 1 ("a window's Step Functions task never runs"), but that replay key no longer matches — the window execution now runs and reports SUCCESS, and the failure has moved to the missing ExecutionId, which that issue does not describe. The replay report did not mark this check as OWNED.
Traces: ssm__stepfunctions.maintenance-window-step-functions-task-resolves-pseudo-parameters.

## Evidence
ssm__stepfunctions.maintenance-window-step-functions-task-resolves-pseudo-parameters: the check reaches line 232, `execution = sfn.describe_execution(executionArn=invocation["ExecutionId"])`, and raises KeyError: 'ExecutionId'. The preceding assertions passed, so the emulator had already served: a window execution with Status SUCCESS, DescribeMaintenanceWindowExecutionTasks with exactly one identity whose TaskArn is the state machine and TaskType STEP_FUNCTIONS, and exactly one invocation identity with Status SUCCESS — that identity simply has no ExecutionId key. Expected (Smithy/recorded): WindowExecutionTaskInvocationIdentities[0].ExecutionId carries the Step Functions execution ARN of the run the task started.

## Steps to Reproduce
1. Create an IAM role Step Functions and SSM can use, and a STANDARD state machine (a single Pass state suffices).
2. CreateMaintenanceWindow due immediately (Duration 1, Cutoff 0) and RegisterTaskWithMaintenanceWindow with TaskType=STEP_FUNCTIONS, TaskArn=<state machine arn>, TaskInvocationParameters={"StepFunctions": {"Input": "{\"window\":\"{{WINDOW_ID}}\",\"invocation\":\"{{INVOCATION_ID}}\"}"}}.
3. Poll DescribeMaintenanceWindowExecutions until a SUCCESS execution appears, take its WindowExecutionId, call DescribeMaintenanceWindowExecutionTasks for the TaskExecutionId, then DescribeMaintenanceWindowExecutionTaskInvocations(WindowExecutionId, TaskId=<TaskExecutionId>).
4. Read WindowExecutionTaskInvocationIdentities[0].ExecutionId and pass it to sfn DescribeExecution — the member must be present and resolve to the execution the window started.
