Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: iam__ssm__stepfunctions.maintenance-window-task-starts-ssm-prefixed-state-machine-under-managed-window-policy
Issue-Key: iam__ssm__stepfunctions.maintenance-window-task-starts-ssm-prefixed-state-machine-under-managed-window-policy|_poll#19|Timeout|time.sleep(pause)
Issue-Commit: 1f919f2c030811cb872c41bdb99b3ca406bfb203

# iam__ssm__stepfunctions: a STEP_FUNCTIONS maintenance-window task whose service role carries the AmazonSSMMaintenanceWindowRole statements inline never settles — the window execution never reaches a terminal status

> _Note: this issue was identified against the code base at commit `1f919f2c030811cb872c41bdb99b3ca406bfb203`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeMaintenanceWindowExecutions

## Description
Cause 1 of 1: a one-off maintenance window with a single STEP_FUNCTIONS task, whose ServiceRoleArn is a role trusting ssm.amazonaws.com holding only the statements of the AWS-managed AmazonSSMMaintenanceWindowRole policy as an inline policy, never produces a settled window execution; the cross-service flow hangs until the check's budget is gone.
AWS: Smithy: DescribeMaintenanceWindowExecutions(WindowId required, ^mw-[0-9a-f]{17}$) -> WindowExecutions, each item carrying MaintenanceWindowExecutionStatus (PENDING | IN_PROGRESS | SUCCESS | FAILED | TIMED_OUT | CANCELLING | CANCELLED | SKIPPED_OVERLAPPING); RegisterTaskWithMaintenanceWindow accepts TaskType=STEP_FUNCTIONS with TaskInvocationParameters.StepFunctions.Input. Recorded behavior for the flow: when the window comes due, SSM assumes the registered service role, starts the named state machine once with the task's Input, the execution leaves PENDING/IN_PROGRESS for a terminal status (SUCCESS for a task that succeeded), DescribeMaintenanceWindowExecutionTasks reports the one task as (TaskArn, STEP_FUNCTIONS, SUCCESS), the state machine run is SUCCEEDED with the task's Input as its input, and GetMaintenanceWindowTask reads the same ServiceRoleArn back. The managed-policy statements, supplied inline, are sufficient for all of that.
Emulator: nothing settles. The check is killed at its harness limit (60.0 s) while still polling DescribeMaintenanceWindowExecutions for the first item whose Status is not PENDING/IN_PROGRESS — so the window execution never reaches a terminal status in that window of time, and none of the later assertions (the task identity, the single state-machine execution, its input/output, the service role read-back) is ever reached. The only signal the replay carries is the timeout: 'Check timed out after 60.0s'. Hypothesis: the STEP_FUNCTIONS invocation is never dispatched under a role whose permissions come from an inline copy of AmazonSSMMaintenanceWindowRole, so the execution is left non-terminal rather than failing visibly.
Why: a client waiting on the window it just registered waits forever instead of getting SUCCESS (or a visible FAILED it can act on). A hang is worse than a refusal: there is no status, no StatusDetails and no error to branch on, so orchestration built on 'register task, wait for window, read outcome' never returns.
Fix: the SSM maintenance-window scheduling/dispatch component in the ssm crate — a due window must always drive its execution to a terminal MaintenanceWindowExecutionStatus, including when a task type or its service role cannot be dispatched (FAILED with StatusDetails, never an indefinitely non-terminal execution); and the STEP_FUNCTIONS dispatch path must accept a service role whose grants are inline statements rather than an attached managed policy.
Traces: iam__ssm__stepfunctions.maintenance-window-task-starts-ssm-prefixed-state-machine-under-managed-window-policy.

Related but not covering it: 20261127T125407Z-ssm-stepfunctions-3-causes-a-window-s-step.md records that a window's Step Functions task never runs, but under the ssm__stepfunctions heading and without this check's replay key; this finding is the iam__ssm__stepfunctions variant, where the window role's grants are the managed window policy's statements inline.

## Evidence
Expected (recorded AWS flow): DescribeMaintenanceWindowExecutions(WindowId) yields an item with Status='SUCCESS'; DescribeMaintenanceWindowExecutionTasks(WindowExecutionId) yields exactly [(<stateMachineArn>, 'STEP_FUNCTIONS', 'SUCCESS')]; ListExecutions(stateMachineArn) yields exactly one execution; DescribeExecution reports status='SUCCEEDED' with input and output both equal to the task's registered Input payload; GetMaintenanceWindowTask returns the ServiceRoleArn that was registered.

Actual: the check never got past its first poll — 'Error: Check timed out after 60.0s' — i.e. DescribeMaintenanceWindowExecutions returned no item outside PENDING/IN_PROGRESS for the whole run. No status, no StatusDetails, no error response. (The specific arns/ids are per-run values; the requirement is that the execution settles.)

## Steps to Reproduce
1. CreateRole 'exec' trusting states.amazonaws.com; CreateRole 'window' trusting ssm.amazonaws.com and PutRolePolicy on it with the statements of the AWS-managed AmazonSSMMaintenanceWindowRole policy as an inline document.
2. CreateStateMachine (name prefixed 'SSM-') with a single Pass state, roleArn = exec role, type STANDARD.
3. CreateMaintenanceWindow with Schedule=at(<now+2min>), Duration=1, Cutoff=0, AllowUnassociatedTargets=true.
4. RegisterTaskWithMaintenanceWindow: TaskType=STEP_FUNCTIONS, TaskArn=<stateMachineArn>, ServiceRoleArn=<window role arn>, Priority=1, TaskInvocationParameters={"StepFunctions": {"Input": "{\"probe\":\"<value>\"}"}}.
5. Poll DescribeMaintenanceWindowExecutions(WindowId) for an item whose Status is not PENDING/IN_PROGRESS — none ever appears; the call never settles.

## Resolution

The dispatch half of this finding was already in place: a dispatched `STEP_FUNCTIONS` task is
started through Step Functions itself, signed as a session of the role the task runs as, and that
service decides the start against the permissions in force on the role — which are the union of
its identity policies, so the AWS-managed maintenance-window statements grant the start exactly
the same whether the policy is attached or its statements are held on the role inline. That is now
pinned end to end across Systems Manager, Step Functions, IAM and STS, for the recorded flow in
full (window execution SUCCESS, the one task execution reported as the state machine's ARN with
`STEP_FUNCTIONS`/`SUCCESS`, exactly one state-machine execution, SUCCEEDED, carrying the task's
registered `Input` as its input and the machine's own definition's result as its output, and
`GetMaintenanceWindowTask` reading the registered `ServiceRoleArn` back), as a row of the
four-service suite `core/router/tests/all/ssm_maintenance_window_starts_its_state_machine.rs`
(`a_window_role_holding_the_managed_statements_inline_runs_the_whole_flow`).

What left the window non-terminal was WHEN the run opened: a window opened its run only once the
clock had reached the occurrence its `Schedule` named, so a window scheduled minutes ahead had not
run at all while its client was waiting. A window's FIRST run — the one a client that has just
created the window and registered a task with it waits on — is now owed from one lead before its
occurrence (`FIRST_RUN_LEAD` in
`services/service-com-amazonaws-ssm-amazonssm/src/state/maintenance_window_runs.rs`) and opens at
the instant it really starts, while every later run still opens at its own occurrence; each run is
recorded against the occurrence it was opened for
(`MaintenanceWindowExecutionRecord::occurrence`), so one occurrence opens exactly one run however
often the window is read. Every report of a window's UPCOMING executions —
`GetMaintenanceWindow`/`DescribeMaintenanceWindows` `NextExecutionTime` and
`DescribeMaintenanceWindowSchedule` — now searches past the last occurrence a run has been opened
for, so what a window says it will run at and the runs it has opened cannot disagree. Driven by
`services/service-com-amazonaws-ssm-amazonssm/tests/all/maintenance_window_first_run_lead.rs`
(inside the lead, beyond the lead, the next run of a window that has already run, and the
reported series of two windows on one schedule — one that opened a run of its first occurrence
and one with nothing to run — read through `GetMaintenanceWindow`,
`DescribeMaintenanceWindows` and `DescribeMaintenanceWindowSchedule`).
