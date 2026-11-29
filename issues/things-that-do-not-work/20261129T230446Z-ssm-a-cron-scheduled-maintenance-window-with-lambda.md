Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ssm.cancel-maintenance-window-execution-reaches-a-task-already-in-progress
Issue-Shape-Id: com.amazonaws.ssm#AmazonSSM
Issue-Key: ssm.cancel-maintenance-window-execution-reaches-a-task-already-in-progress|_poll_until#11|Timeout|time.sleep(interval_s)
Issue-Commit: dcb0807f5237a994ea8358a0bc9b0b1710b627de

# ssm: a cron-scheduled maintenance window with LAMBDA tasks never reaches an observable running task, so CancelMaintenanceWindowExecution can never be exercised (check exhausts its budget)

> _Note: this issue was identified against the code base at commit `dcb0807f5237a994ea8358a0bc9b0b1710b627de`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CancelMaintenanceWindowExecution

## Description
Cause 1 of 1: a maintenance window whose Schedule is a recurring cron expression and whose registered tasks are LAMBDA invocations never presents a window execution with a task in a running (PENDING/IN_PROGRESS) state, so the whole cancel-while-running path of the maintenance-window engine is unreachable and the exercising check never reaches a verdict — it runs out its budget with no observable state change.
Failing check: ssm.cancel-maintenance-window-execution-reaches-a-task-already-in-progress.

AWS: Smithy: CancelMaintenanceWindowExecution takes WindowExecutionId (required, length 36, pattern ^[0-9a-fA-F]{8}\-[0-9a-fA-F]{4}\-[0-9a-fA-F]{4}\-[0-9a-fA-F]{4}\-[0-9a-fA-F]{12}$), returns WindowExecutionId, and models DoesNotExistException (client, HTTP 400) and InternalServerError (server, HTTP 500). DescribeMaintenanceWindowExecutions(WindowId required, pattern ^mw-[0-9a-f]{17}$) returns WindowExecutions whose Status carries MaintenanceWindowExecutionStatus (PENDING | IN_PROGRESS | SUCCESS | FAILED | TIMED_OUT | CANCELLING | CANCELLED | SKIPPED_OVERLAPPING); DescribeMaintenanceWindowExecutionTasks/GetMaintenanceWindowExecutionTask and DescribeMaintenanceWindowExecutionTaskInvocations expose the same per-task/per-invocation statuses. Recorded behavior only for the timing: on AWS a cron(0/1 * * * ? *) window fires, its priority-1 LAMBDA task that sleeps ~45 s is observable as Status IN_PROGRESS through GetMaintenanceWindowExecutionTask while it runs, CancelMaintenanceWindowExecution then drives that task and the priority-2 task queued behind it to CANCELLED (the lower-priority function is never invoked, so no invocation record shows SUCCESS or IN_PROGRESS), and the window execution itself ends CANCELLED.
Emulator: the sequence never becomes observable. The replayed check's only detail is 'Error: Check timed out after 60.0s': within its budget the emulator never surfaces a window execution for the cron schedule and/or never reports its priority-1 task as IN_PROGRESS (its inner polls are: first execution id, then the task id, then a task status of IN_PROGRESS), so cancel_maintenance_window_execution is never even issued and the CANCELLING/CANCELLED transitions of a live execution and of a task queued behind it are never produced.
Why: a client that waits for a window execution to appear on a recurring schedule, polls for a running task and then cancels it (an operator aborting a patch/automation window, or any wait loop keyed on IN_PROGRESS) hangs indefinitely: the state it waits for is never published, and CancelMaintenanceWindowExecution can therefore never be shown to stop work in flight. Scheduled maintenance-window work is both unobservable and uncancellable.
Fix: the SSM maintenance-window scheduling/execution engine — the component that evaluates a window's cron Schedule into WindowExecutions and drives each registered task (here TaskType=LAMBDA, dispatched in Priority order) through PENDING/IN_PROGRESS to a terminal status, plus the CancelMaintenanceWindowExecution handler which must transition a live execution to CANCELLING/CANCELLED and mark both the in-flight task and the tasks still queued behind it CANCELLED without invoking them.
Related but not covering this check: open issue 20261127T125407Z-ssm-2-causes-a-maintenance-window-s-schedule.md (a window's Schedule producing no WindowExecution and missing NextExecutionTime) and open issue 20261129T214534Z-ssm-3-causes-a-maintenance-window-execution-is.md (Cause 2: window tasks occupy no real time, so IN_PROGRESS/CANCELLING/CANCELLED/TIMED_OUT are unreachable) describe adjacent defects; neither carries this check's replay key, and this check additionally covers the LAMBDA task type, Priority ordering and the cancel-propagation to the queued lower-priority task.
Traces: ssm.cancel-maintenance-window-execution-reaches-a-task-already-in-progress.

## Evidence
Expected (AWS): after CreateMaintenanceWindow(Schedule='cron(0/1 * * * ? *)', Duration=2, Cutoff=0, AllowUnassociatedTargets=true) and two RegisterTaskWithMaintenanceWindow calls (TaskType=LAMBDA, Priority=1 pointing at a function that sleeps 45 s, Priority=2 at a fast function), DescribeMaintenanceWindowExecutions(WindowId) yields an execution; DescribeMaintenanceWindowExecutionTasks/GetMaintenanceWindowExecutionTask report the priority-1 task Status='IN_PROGRESS'; CancelMaintenanceWindowExecution(WindowExecutionId) then leaves that task Status='CANCELLED', the priority-2 task (if present) Status='CANCELLED' with no invocation in SUCCESS/IN_PROGRESS, and GetMaintenanceWindowExecution(WindowExecutionId) Status='CANCELLED'.
Actual (emulator): none of those states is reached — the replay reports only 'Error: Check timed out after 60.0s', i.e. the check's polls for (1) the first WindowExecutionId, (2) the priority-1 TaskExecutionId and (3) that task's IN_PROGRESS status never satisfy their predicate, so CancelMaintenanceWindowExecution is never issued. The 60 s figure is this run's harness budget, not a requirement; the requirement is that a scheduled window's task becomes observable as IN_PROGRESS and is cancellable.

## Steps to Reproduce
1. Clone the repo and run the behavioral suite; replay ssm.cancel-maintenance-window-execution-reaches-a-task-already-in-progress.
2. Directly: create an IAM role trusted by lambda.amazonaws.com with AWSLambdaBasicExecutionRole; create two Lambda functions whose names start with 'SSM' — a slow one whose handler sleeps 45 s and a fast one that returns immediately.
3. CreateMaintenanceWindow(Name=..., Schedule='cron(0/1 * * * ? *)', Duration=2, Cutoff=0, AllowUnassociatedTargets=true).
4. RegisterTaskWithMaintenanceWindow twice: TaskType=LAMBDA/Priority=1 -> slow function, TaskType=LAMBDA/Priority=2 -> fast function, both with TaskInvocationParameters.Lambda.Payload='{}'.
5. Poll DescribeMaintenanceWindowExecutions(WindowId) for an execution, then DescribeMaintenanceWindowExecutionTasks(WindowExecutionId) for the slow task's TaskExecutionId, then GetMaintenanceWindowExecutionTask until Status='IN_PROGRESS' — the emulator never gets there.
6. If it did: CancelMaintenanceWindowExecution(WindowExecutionId) and re-read the task statuses, the priority-2 task's invocations and GetMaintenanceWindowExecution — all three must report CANCELLED.
