Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ssm.maintenance-window-execution-listed-cancelled-after-cancel-mid-run
Issue-Shape-Id: com.amazonaws.ssm#AmazonSSM
Issue-Key: ssm.maintenance-window-execution-listed-cancelled-after-cancel-mid-run|run#20|AssertionError|assert never == [], f"the queued second task started {len(never)} runbook run(s) after the cancel"
Issue-Commit: 1a9ff27f41ce31e6501df9f2c634905f51cd2986

# ssm: CancelMaintenanceWindowExecution leaves the cancelled run's queued task in the dispatch queue — a not-yet-started task still starts its Automation execution after the cancel

> _Note: this issue was identified against the code base at commit `1a9ff27f41ce31e6501df9f2c634905f51cd2986`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CancelMaintenanceWindowExecution

## Description
Cause 1 of 1: cancelling a maintenance window execution mid-run does not withhold the tasks still queued in that execution — a queued, lower-priority task starts its runbook after the cancel has been accepted.
AWS: Smithy com.amazonaws.ssm CancelMaintenanceWindowExecution(WindowExecutionId required, length 36, UUID pattern) answers 200 echoing the same WindowExecutionId, with modelled errors DoesNotExistException (400/404) and InternalServerError; it stops an in-progress maintenance window execution and cancels the tasks in that window that have not already started running. Concretely, for a window with two registered AUTOMATION tasks at different Priority values whose Priority 1 task is still running when the cancel lands: DescribeMaintenanceWindowExecutions(WindowId=<w>) ends the run with Status 'CANCELLED', and the task that had not started is either not listed by DescribeMaintenanceWindowExecutionTasks or is listed Status 'CANCELLED' — in neither case does DescribeMaintenanceWindowExecutionTaskInvocations report an ExecutionId for it, because no Automation execution is ever started for it. An identical, uncancelled window firing at the same at() instant runs both tasks and ends 'SUCCESS'.
Emulator: the cancel is honoured at the execution level — the run is listed CANCELLED — but the queued second task is nevertheless dispatched: one Automation (runbook) execution is started for it after CancelMaintenanceWindowExecution returned. Observed: `the queued second task started 1 runbook run(s) after the cancel`.
Why: the cancel is the operator's emergency stop. A client that cancels an in-flight window to keep the remaining tasks off production gets the opposite — the window reports CANCELLED while the work it was supposed to withhold runs anyway, recorded under an execution nobody inspects for new activity. Aborted patch/change windows therefore still mutate targets, and the window history misreports what happened.
Fix: the ssm maintenance-window executor's cancellation path — on CancelMaintenanceWindowExecution, mark the execution CANCELLED and drop every not-yet-started task of that execution from the dispatch queue (reporting it CANCELLED, or not listing it, with no invocation ExecutionId) instead of letting the scheduler continue through the remaining priorities. Open issue 20261130T095817Z-ssm-cancelmaintenancewindowexecution-does-not-stop-the-cancelled-run.md describes this same behaviour but carries no replay key for this check, so the check is unowned and the defect is still live at this commit; open issue 20261129T214534Z-ssm-3-causes-a-maintenance-window-execution-is.md covers window-execution status/timing defects and not the post-cancel dispatch of queued tasks.
Traces: ssm.maintenance-window-execution-listed-cancelled-after-cancel-mid-run.

## Evidence
Expected (AWS): after ssm.CancelMaintenanceWindowExecution(WindowExecutionId=<run>) lands while the long first task is still running, DescribeMaintenanceWindowExecutions(WindowId=<w>) reads Status 'CANCELLED' and the queued second task is either unlisted or Status 'CANCELLED', with DescribeMaintenanceWindowExecutionTaskInvocations(WindowExecutionId=<run>, TaskId=<the queued task>) reporting no invocation carrying an ExecutionId.
Actual (emulator): `[mismatch] ssm.maintenance-window-execution-listed-cancelled-after-cancel-mid-run — File "check_ssm_maintenance_window_execution_listed_cancelled_after_cancel_mid_run.py", line 174, in run / AssertionError: the queued second task started 1 runbook run(s) after the cancel`. The earlier assertions passed: the execution was IN_PROGRESS with its first task's runbook running when the cancel was issued, CancelMaintenanceWindowExecution echoed the same WindowExecutionId, and the execution was then listed 'CANCELLED' — only the suppression of the queued task is missing, and one ExecutionId appears under its TaskExecutionId.

## Steps to Reproduce
1. iam.CreateRole trusted by ssm.amazonaws.com (the maintenance-window service role).
2. ssm.CreateDocument twice, DocumentType='Automation', schemaVersion '0.3': a 'slow' runbook with one aws:sleep step of PT45S and a 'quick' runbook with aws:sleep PT1S.
3. ssm.CreateMaintenanceWindow(Schedule='at(<a fixed instant ~150 s out>)', ScheduleTimezone='UTC', Duration=1, Cutoff=0, AllowUnassociatedTargets=True) twice at the SAME instant (a target window and an uncancelled twin); in each, ssm.RegisterTaskWithMaintenanceWindow(TaskType='AUTOMATION', TaskArn=<slow>, Priority=1, ServiceRoleArn=<role>, TaskInvocationParameters={'Automation':{'DocumentVersion':'$DEFAULT'}}) and the same with TaskArn=<quick>, Priority=2.
4. Poll ssm.DescribeMaintenanceWindowExecutions(WindowId=<target>) until Status='IN_PROGRESS' and the slow task's invocation reports an ExecutionId.
5. ssm.CancelMaintenanceWindowExecution(WindowExecutionId=<that run>).
6. Poll until the execution is terminal (observed 'CANCELLED'), then ssm.DescribeMaintenanceWindowExecutionTasks(WindowExecutionId=<run>) and DescribeMaintenanceWindowExecutionTaskInvocations for the QUICK task's TaskExecutionId — observed: one invocation with an ExecutionId, i.e. the queued task ran after the cancel; expected: no invocation/ExecutionId and the task unlisted or Status 'CANCELLED'.
7. The twin window (never cancelled) ends 'SUCCESS' with both tasks SUCCESS, confirming the queued task only has to be withheld on the cancelled run.
