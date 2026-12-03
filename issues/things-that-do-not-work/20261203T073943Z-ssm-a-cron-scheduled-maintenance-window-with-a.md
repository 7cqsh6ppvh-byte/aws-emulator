Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ssm.maintenance-window-execution-task-invocation-lifecycle
Issue-Shape-Id: com.amazonaws.ssm#AmazonSSM
Issue-Key: ssm.maintenance-window-execution-task-invocation-lifecycle|_poll_until#9|Timeout|time.sleep(interval_s)
Issue-Commit: 32a84f6563fb23d935f65003e0d1e6c575124928

# ssm: a cron-scheduled maintenance window with a targetless LAMBDA task never produces a WindowExecution, so the execution/task/invocation records and their LAMBDA typing are unobservable

> _Note: this issue was identified against the code base at commit `32a84f6563fb23d935f65003e0d1e6c575124928`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeMaintenanceWindowExecutions

## Description
Cause 1 of 1: a maintenance window whose Schedule is a recurring cron expression and whose only registered task is a targetless LAMBDA task never yields a WindowExecution, so the whole linked record chain (WindowExecution -> task execution -> task invocation) can never be read. Failing check: ssm.maintenance-window-execution-task-invocation-lifecycle (verdict mismatch, 'Check timed out after 60.0s' while the check was still polling DescribeMaintenanceWindowExecutions for its first execution).

AWS: Smithy (com.amazonaws.ssm#AmazonSSM): DescribeMaintenanceWindowExecutions(WindowId required, pattern ^mw-[0-9a-f]{17}$) returns WindowExecutions (MaintenanceWindowExecutionList) — one item per fire of the window's Schedule — and GetMaintenanceWindowExecution returns WindowExecutionId, Status (MaintenanceWindowExecutionStatus) and TaskIds. GetMaintenanceWindowExecutionTask(WindowExecutionId, TaskId) returns WindowExecutionId, TaskExecutionId, TaskArn, ServiceRole and Type (MaintenanceWindowTaskType, here LAMBDA). DescribeMaintenanceWindowExecutionTaskInvocations(WindowExecutionId, TaskId) returns WindowExecutionTaskInvocationIdentities, each carrying WindowExecutionId, TaskExecutionId and InvocationId, and GetMaintenanceWindowExecutionTaskInvocation(WindowExecutionId, TaskId, InvocationId) returns those same three ids plus TaskType = LAMBDA. Recorded behavior for the scheduling itself: an enabled window with Schedule 'cron(0/1 * * * ? *)', Duration=1, Cutoff=0, AllowUnassociatedTargets=true and a single LAMBDA task registered with TaskInvocationParameters.Lambda.Payload fires on the next cron minute without any registered targets, invokes the function once, and the three Get*/Describe* calls above then agree on the WindowExecutionId/TaskExecutionId/InvocationId triple and report Type/TaskType LAMBDA.

Emulator: DescribeMaintenanceWindowExecutions(WindowId) keeps answering an empty WindowExecutions list for the whole time the check is allowed to poll (it polls every 15s and is killed at the suite's 60s budget), so no WindowExecutionId is ever available and GetMaintenanceWindowExecutionTask / DescribeMaintenanceWindowExecutionTaskInvocations / GetMaintenanceWindowExecutionTaskInvocation are never reachable at all. Nothing in the chain — the id linkage or the LAMBDA task typing — can be observed. Hypothesis: the window scheduler does not fire recurring cron schedules, and/or does not fire a window whose only task is targetless (no RegisterTargetWithMaintenanceWindow target), which is legal for LAMBDA/STEP_FUNCTIONS/AUTOMATION tasks.

Why: a client that registers a Lambda task on a recurring window and waits for its execution history (a scheduled housekeeping job, an operator dashboard, a CI gate that asserts the window ran) hangs forever on an empty list, and code that correlates an invocation back to its window execution has no ids to correlate with.

Fix: the SSM maintenance-window scheduler/execution engine — the component that evaluates Schedule/ScheduleTimezone/ScheduleOffset against the clock and records a WindowExecution plus its task-execution and task-invocation records must fire a recurring cron schedule and must run a targetless LAMBDA task, recording a task execution with Type=LAMBDA and TaskArn equal to the registered function ARN and one invocation whose WindowExecutionId/TaskExecutionId/InvocationId are the ids the Get* serializers return (TaskType=LAMBDA).

Context (neither covers this check; the suite does not mark it owned, and no open issue carries its replay key): open issue 20261127T125407Z-ssm-2-causes-a-maintenance-window-s-schedule.md reports a window Schedule producing no WindowExecution for AUTOMATION/RUN_COMMAND checks, and open issue 20261129T214534Z-ssm-3-causes-a-maintenance-window-execution-is.md reports the content/timing/ordering of execution records that ARE produced for one-off at() windows. This instance is filed so this check is re-replayed with them.

Traces: ssm.maintenance-window-execution-task-invocation-lifecycle.

## Evidence
Check ssm.maintenance-window-execution-task-invocation-lifecycle — verdict: mismatch, 'Check timed out after 60.0s'.

Expected (AWS): after CreateMaintenanceWindow(Schedule='cron(0/1 * * * ? *)', Duration=1, Cutoff=0, AllowUnassociatedTargets=true) and RegisterTaskWithMaintenanceWindow(TaskArn=<SSM*-prefixed function ARN>, TaskType='LAMBDA', Priority=1, TaskInvocationParameters={'Lambda': {'Payload': b'{"probe": "sim2real"}'}}), DescribeMaintenanceWindowExecutions(WindowId) returns at least one item; GetMaintenanceWindowExecution(WindowExecutionId) returns that same WindowExecutionId with exactly one entry in TaskIds and a terminal Status in {SUCCESS, FAILED, TIMED_OUT, CANCELLED}; GetMaintenanceWindowExecutionTask(WindowExecutionId, TaskId) returns WindowExecutionId == the execution id, TaskExecutionId == the task id, Type == 'LAMBDA', TaskArn == the registered function ARN; DescribeMaintenanceWindowExecutionTaskInvocations returns >= 1 identity whose WindowExecutionId/TaskExecutionId match; GetMaintenanceWindowExecutionTaskInvocation returns those ids plus TaskType == 'LAMBDA'.

Actual (emulator): DescribeMaintenanceWindowExecutions(WindowId) returns WindowExecutions = [] on every poll, so the check never obtains a WindowExecutionId and is killed at the 60s budget before any of the assertions above can run. The specific window id, function name and ids are per-run values and are not requirements; the requirement is that a due recurring schedule produces the execution and that the three records link by id and report LAMBDA.

## Steps to Reproduce
1. iam:CreateRole with a lambda.amazonaws.com trust policy and attach arn:aws:iam::aws:policy/service-role/AWSLambdaBasicExecutionRole.
2. lambda:CreateFunction with a name beginning with the literal 'SSM' (the managed maintenance-window role scopes lambda:InvokeFunction to function:SSM*), Runtime python3.12, a trivial handler returning {'ok': True}.
3. ssm:CreateMaintenanceWindow(Name=..., Schedule='cron(0/1 * * * ? *)', Duration=1, Cutoff=0, AllowUnassociatedTargets=true).
4. ssm:RegisterTaskWithMaintenanceWindow(WindowId, TaskArn=<function ARN>, TaskType='LAMBDA', Priority=1, TaskInvocationParameters={'Lambda': {'Payload': b'{"probe": "sim2real"}'}}) — no targets registered.
5. Poll ssm:DescribeMaintenanceWindowExecutions(WindowId).
   Expected: an item appears after the next cron minute.
   Emulator: WindowExecutions stays [] indefinitely.
6. (Unreachable on the emulator) GetMaintenanceWindowExecution -> TaskIds[0]; GetMaintenanceWindowExecutionTask -> Type='LAMBDA', TaskArn=<function ARN>; DescribeMaintenanceWindowExecutionTaskInvocations -> InvocationId; GetMaintenanceWindowExecutionTaskInvocation -> TaskType='LAMBDA' with the same three ids.
