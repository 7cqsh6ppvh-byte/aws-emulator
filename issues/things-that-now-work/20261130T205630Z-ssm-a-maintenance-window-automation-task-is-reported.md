Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ssm.maintenance-window-execution-listed-cancelled-after-cancel-mid-run
Issue-Shape-Id: com.amazonaws.ssm#AmazonSSM
Issue-Key: ssm.maintenance-window-execution-listed-cancelled-after-cancel-mid-run|run#26|AssertionError|assert status == "Success", f"the twin's runbook run ended {status!r}, expected Success"
Issue-Commit: e5456a73fe6c15b2c3614654f6e8f5aea9953757

# ssm: a maintenance-window AUTOMATION task is reported SUCCESS while the automation execution it started is still InProgress

> _Note: this issue was identified against the code base at commit `e5456a73fe6c15b2c3614654f6e8f5aea9953757`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetAutomationExecution

## Description
One root cause, filed from one failing behavioral check.

Cause 1 of 1: a maintenance window AUTOMATION task's completion is not driven by the automation execution it starts, and that execution never settles. Failing check: ssm.maintenance-window-execution-listed-cancelled-after-cancel-mid-run.

AWS: Smithy (com.amazonaws.ssm): GetAutomationExecution returns AutomationExecution.AutomationExecutionStatus, an AutomationExecutionStatus enum whose values include Pending, InProgress, Waiting, Success, TimedOut, Cancelling, Cancelled, Failed, Exited. DescribeMaintenanceWindowExecutions returns WindowExecutions whose Status is a MaintenanceWindowExecutionStatus (PENDING, IN_PROGRESS, SUCCESS, FAILED, TIMED_OUT, CANCELLING, CANCELLED, SKIPPED_OVERLAPPING), and DescribeMaintenanceWindowExecutionTaskInvocations reports, per invocation, the ExecutionId of the automation execution the task started. In AWS a window execution registered with TaskType=AUTOMATION is a wrapper over those automation executions: the invocation, the task and the window execution only become terminal once the automation execution they started is terminal, and the window execution is SUCCESS only when every task's automation run completed successfully. For a runbook whose single mainStep is `aws:sleep` with a Duration of PT1S or PT45S, GetAutomationExecution on the started execution reports AutomationExecutionStatus "Success" once that duration has elapsed (recorded behavior for the runbook body; the terminal value is modelled by the enum above).

Emulator: the window execution is listed SUCCESS by DescribeMaintenanceWindowExecutions, DescribeMaintenanceWindowExecutionTasks lists both of its registered tasks with Status SUCCESS, and DescribeMaintenanceWindowExecutionTaskInvocations gives exactly one ExecutionId per task — but GetAutomationExecution on that ExecutionId answers AutomationExecution.AutomationExecutionStatus = "InProgress". So a terminal SUCCESS is published over an automation run that has not ended, and the aws:sleep automation execution itself never advances past InProgress to Success no matter how long it is polled. The check asserts AutomationExecutionStatus == "Success" and reads 'InProgress'.

Why: a client that uses a maintenance window to drive runbooks (the documented AUTOMATION task type) and then reads the result of what ran gets two wrong answers from the same flow. It is told the window and its tasks succeeded, so it treats the work as done, while the automation execution it is pointed at is still InProgress — any poll loop on GetAutomationExecution for that id (the normal way to collect a runbook's StepExecutions, Outputs or failure message) never terminates and burns its whole budget, and any logic that gates on the automation's terminal status (retry, alarm, rollback) never fires. Conversely a window reported SUCCESS over unfinished work makes the window status useless as a completion signal.

Fix: the maintenance-window task runner and the automation engine it dispatches into. The AUTOMATION invocation must be completed by the automation execution it started — the invocation's and task's status must be derived from that execution's AutomationExecutionStatus, and the window execution's status aggregated from its tasks — and the automation engine must settle an `aws:sleep` step so the execution reaches a terminal AutomationExecutionStatus (Success for a completed sleep) instead of resting on InProgress.

Note: the open issue 20261129T214534Z-ssm-3-causes-a-maintenance-window-execution-is.md is adjacent (window execution always SUCCESS regardless of its tasks, tasks not occupying real time) but does not carry this check's replay key; here the window DID reach IN_PROGRESS, the cancel DID yield CANCELLED, and the divergence is specifically the SUCCESS-over-InProgress automation run reached through DescribeMaintenanceWindowExecutionTaskInvocations.ExecutionId.

Traces: ssm.maintenance-window-execution-listed-cancelled-after-cancel-mid-run.

## Evidence
Failing check: ssm.maintenance-window-execution-listed-cancelled-after-cancel-mid-run [mismatch]

Replay output:
  File "check_ssm_maintenance_window_execution_listed_cancelled_after_cancel_mid_run.py", line 194, in run
    assert status == "Success", f"the twin's runbook run ended {status!r}, expected Success"
  AssertionError: the twin's runbook run ended 'InProgress', expected Success

Expected (AWS): for the un-cancelled twin window fired at the same at() instant —
  DescribeMaintenanceWindowExecutions -> WindowExecutions[0].Status == "SUCCESS"
  DescribeMaintenanceWindowExecutionTasks -> both registered tasks Status == "SUCCESS"
  DescribeMaintenanceWindowExecutionTaskInvocations -> one ExecutionId per task
  GetAutomationExecution(ExecutionId) -> AutomationExecution.AutomationExecutionStatus == "Success"
    (runbook = single mainStep aws:sleep, Duration PT45S for the priority-1 task and PT1S for the priority-2 task)

Actual (emulator): the window execution and both of its tasks are listed SUCCESS and each task reports exactly one ExecutionId, but GetAutomationExecution on that id answers AutomationExecutionStatus "InProgress" — a terminal window SUCCESS published over a non-terminal automation execution, and an aws:sleep execution that never reaches a terminal AutomationExecutionStatus.

All earlier assertions of the check passed (the target window reached IN_PROGRESS with a started run, CancelMaintenanceWindowExecution answered for that WindowExecutionId, the cancelled window was listed CANCELLED and its queued second task started nothing), so the divergence is isolated to the automation execution a window AUTOMATION task starts and the statuses published over it.

## Steps to Reproduce
1. CreateDocument two Automation documents (schemaVersion 0.3) whose single mainStep is {"action": "aws:sleep", "inputs": {"Duration": "PT45S"}} and {"...": "PT1S"} respectively.
2. CreateRole for ssm.amazonaws.com allowing ssm:StartAutomationExecution/GetAutomationExecution/StopAutomationExecution.
3. CreateMaintenanceWindow with Schedule=at(<now+150s, truncated to the minute>), Duration=1, Cutoff=0, AllowUnassociatedTargets=true.
4. RegisterTaskWithMaintenanceWindow twice on that window: TaskType=AUTOMATION, ServiceRoleArn=<role>, TaskInvocationParameters={"Automation":{"DocumentVersion":"$DEFAULT"}}, Priority=1 with the PT45S runbook and Priority=2 with the PT1S runbook.
5. Poll DescribeMaintenanceWindowExecutions(WindowId) until the single WindowExecution is terminal; it is listed SUCCESS.
6. DescribeMaintenanceWindowExecutionTasks(WindowExecutionId) — both tasks are SUCCESS. DescribeMaintenanceWindowExecutionTaskInvocations(WindowExecutionId, TaskId) — one ExecutionId per task.
7. GetAutomationExecution(AutomationExecutionId=<that ExecutionId>) — AutomationExecutionStatus is "InProgress" instead of "Success", and stays InProgress on further polls.

Replay: run_behavioral_suite and re-run check ssm.maintenance-window-execution-listed-cancelled-after-cancel-mid-run.
