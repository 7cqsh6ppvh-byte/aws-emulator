Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: events__ssm.maintenance-window-automation-task-invocation-events-report-complete events__ssm.maintenance-window-run-command-invocation-events-report-success events__ssm.maintenance-window-task-execution-emits-state-change-events
Issue-Key: events__ssm.maintenance-window-automation-task-invocation-events-report-complete|run#38|KeyError|automation = ssm.get_automation_execution(AutomationExecutionId=calls[0]["ExecutionId"])[
Issue-Key: events__ssm.maintenance-window-run-command-invocation-events-report-success|run#52|KeyError|output = ssm.get_command_invocation(CommandId=calls[0]["ExecutionId"], InstanceId=instance_id)
Issue-Key: events__ssm.maintenance-window-task-execution-emits-state-change-events|run#47|AssertionError|raise AssertionError(
Issue-Commit: 7daa1952af02a52d37a8f5d3548632d01db36f56

# events__ssm: 2 causes — maintenance-window task invocations are reported without ExecutionId (AUTOMATION and RUN_COMMAND), and a window task execution publishes no 'Maintenance Window Task Execution State-change Notification'

> _Note: this issue was identified against the code base at commit `7daa1952af02a52d37a8f5d3548632d01db36f56`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeMaintenanceWindowExecutionTaskInvocations

## Description
Two net-new causes in the SSM maintenance-window executor, both reached only now that windows do run (the earlier-stage failure "the window never finished a run" is what open issue 20261127T115057Z-events-ssm-4-causes-parameter-store-policies-are.md cause 3 is keyed on; these three checks now get past it and fail further along).

Cause 1 of 2: DescribeMaintenanceWindowExecutionTaskInvocations omits the modeled ExecutionId member, for both AUTOMATION and RUN_COMMAND task types.
AWS: Smithy com.amazonaws.ssm MaintenanceWindowExecutionTaskInvocationIdentity.ExecutionId (target MaintenanceWindowExecutionTaskExecutionId) — "The ID of the action performed in the service that actually handled the task invocation. If the task type is RUN_COMMAND, this value is the command ID." On a finished invocation the identity carries WindowExecutionId, TaskExecutionId, InvocationId, TaskType, Status and ExecutionId; for an AUTOMATION invocation ExecutionId is the Automation execution id accepted by GetAutomationExecution(AutomationExecutionId=...), and for a RUN_COMMAND invocation it is the command id accepted by GetCommandInvocation(CommandId=..., InstanceId=...).
Emulator: the invocation identity is served without the ExecutionId key at all — the sibling members are present and correct (the assertion that the invocation reads exactly one ('AUTOMATION','SUCCESS') passes), but reading calls[0]['ExecutionId'] raises KeyError: 'ExecutionId' in both checks.
Why: nothing links a maintenance-window invocation to the action that actually ran it, so a client cannot fetch the Automation execution's steps/outputs or the command invocation's stdout/stderr for work the window performed — the standard drill-down from window history to the executed action is impossible, and SDKs that read the member get a missing-key failure rather than an id.
Fix: the ssm maintenance-window execution state (record the handling action's id — the Automation execution id for AUTOMATION, the command id for RUN_COMMAND — on each task invocation as it runs) and the DescribeMaintenanceWindowExecutionTaskInvocations response serializer. Open issue 20261129T115232Z-ssm-stepfunctions-a-maintenance-window-step-functions-task.md records the same omission for the STEP_FUNCTIONS task type under the heading ssm__stepfunctions; it does not carry these two checks or the AUTOMATION/RUN_COMMAND task types.
Traces: events__ssm.maintenance-window-automation-task-invocation-events-report-complete, events__ssm.maintenance-window-run-command-invocation-events-report-success.

Cause 2 of 2: a maintenance-window task execution publishes no task-execution state-change event.
AWS: recorded/documented behavior only (these events are not in the Smithy model) — a maintenance window task execution publishes events to the default bus on source 'aws.ssm' with detail-type 'Maintenance Window Task Execution State-change Notification', whose detail reports the task execution's status drawn from {IN_PROGRESS, SUCCESS, FAILED, TIMED_OUT, CANCELLING, CANCELLED} and names the window-execution-id and task-execution-id that DescribeMaintenanceWindowExecutions / DescribeMaintenanceWindowExecutionTasks report for the same run, so a rule patterned on that source and detail-type delivers at least the terminal SUCCESS event to its target.
Emulator: the window run itself completes (the window execution and its task both read SUCCESS through the API), yet a default-bus rule on {"source":["aws.ssm"],"detail-type":["Maintenance Window Task Execution State-change Notification"]} with an SQS target receives nothing at all for the whole wait — "no SUCCESS task execution event arrived; statuses seen []".
Why: operators alert and automate on window task outcomes through EventBridge; with no event ever published, a failed or timed-out maintenance task is silent and nothing downstream (notification, remediation, ticketing) ever fires, while the API reports the run as having happened.
Fix: the ssm maintenance-window executor's event emission — publish the task-execution state-change notification on every status transition of a window task execution, carrying the same window-execution-id/task-execution-id the describe APIs report.
Traces: events__ssm.maintenance-window-task-execution-emits-state-change-events.

## Evidence
Cause 1 — Expected (AWS): DescribeMaintenanceWindowExecutionTaskInvocations(WindowExecutionId=<run>, TaskId=<task>).WindowExecutionTaskInvocationIdentities[0] carries ExecutionId; for the AUTOMATION task it is accepted by GetAutomationExecution(AutomationExecutionId=<that id>) which reads AutomationExecutionStatus 'Success', and for the RUN_COMMAND task by GetCommandInvocation(CommandId=<that id>, InstanceId=<node>).
Actual (emulator): '[error] events__ssm.maintenance-window-automation-task-invocation-events-report-complete — File "check_...automation_task_invocation_events_report_complete.py", line 166, in run / automation = ssm.get_automation_execution(AutomationExecutionId=calls[0]["ExecutionId"]) / KeyError: 'ExecutionId'' and '[error] events__ssm.maintenance-window-run-command-invocation-events-report-success — File "check_...run_command_invocation_events_report_success.py", line 248, in run / output = ssm.get_command_invocation(CommandId=calls[0]["ExecutionId"], InstanceId=instance_id) / KeyError: 'ExecutionId''. The preceding assertion [(c['TaskType'], c['Status']) for c in calls] == [('AUTOMATION','SUCCESS')] passed, so the invocation is reported — only ExecutionId is absent.

Cause 2 — Expected (AWS): the SQS queue behind the rule holds at least one event with detail-type 'Maintenance Window Task Execution State-change Notification' and detail.status 'SUCCESS', naming the window-execution-id and task-execution-id of the completed run.
Actual (emulator): '[mismatch] events__ssm.maintenance-window-task-execution-emits-state-change-events — File "check_...maintenance_window_task_execution_emits_state_change_events.py", line 253, in run / AssertionError: no SUCCESS task execution event arrived; statuses seen []' — the queue received no event of that detail-type at all, although the window execution finished.

## Steps to Reproduce
1. ssm.CreateDocument(DocumentType='Automation', Content=<a schemaVersion 0.3 doc with one aws:sleep step>) and an IAM role trusted by ssm.amazonaws.com with ssm:StartAutomationExecution / ssm:GetAutomationExecution / iam:PassRole.
2. sqs.CreateQueue; events.PutRule(EventPattern={"source":["aws.ssm"],"detail-type":["Maintenance Window Task Target Invocation State-change Notification"]}) and a second rule for detail-type "Maintenance Window Task Execution State-change Notification"; events.PutTargets with the queue ARN and a queue policy granting events.amazonaws.com sqs:SendMessage.
3. ssm.CreateMaintenanceWindow(Schedule='at(<now+120s>)', ScheduleTimezone='UTC', Duration=1, Cutoff=0, AllowUnassociatedTargets=True); ssm.RegisterTaskWithMaintenanceWindow(TaskType='AUTOMATION', TaskArn=<doc>, ServiceRoleArn=<role>, TaskInvocationParameters={'Automation': {'DocumentVersion': '$DEFAULT'}}).
4. Poll ssm.DescribeMaintenanceWindowExecutions(WindowId=<w>) until Status='SUCCESS', then ssm.DescribeMaintenanceWindowExecutionTasks(WindowExecutionId=<run>) and ssm.DescribeMaintenanceWindowExecutionTaskInvocations(WindowExecutionId=<run>, TaskId=<task>).
5. Read WindowExecutionTaskInvocationIdentities[0]['ExecutionId'] — observed: the key is absent (KeyError). Repeat with TaskType='RUN_COMMAND' against a managed node: ExecutionId (the command id) is absent there too.
6. Long-poll the queue for the 'Maintenance Window Task Execution State-change Notification' rule — observed: no such event ever arrives, for any status.
