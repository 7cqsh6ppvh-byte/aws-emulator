Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: iam__ssm__stepfunctions.maintenance-window-task-starts-ssm-prefixed-state-machine-under-managed-window-policy iam__ssm__stepfunctions.register-step-functions-task-without-pass-role-rejected
Issue-Key: iam__ssm__stepfunctions.maintenance-window-task-starts-ssm-prefixed-state-machine-under-managed-window-policy|_poll#19|Timeout|time.sleep(pause)
Issue-Key: iam__ssm__stepfunctions.register-step-functions-task-without-pass-role-rejected|_refused_with#24|AssertionError|raise AssertionError(f"the registration was expected to be refused, it returned {accepted!r}")
Issue-Commit: a24aa969c7ede1b0812774a0cc80ce835cb01596

# iam__ssm__stepfunctions: 2 causes — a window's ssm-prefixed Step Functions task never starts, and the task registers without iam:PassRole

> _Note: this issue was identified against the code base at commit `a24aa969c7ede1b0812774a0cc80ce835cb01596`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
RegisterTaskWithMaintenanceWindow

## Description
Cause 1 of 2: a maintenance-window Step Functions task running under the managed window policy never starts the state machine.
AWS: a due window whose service role carries the managed maintenance-window policy starts the `ssm`-prefixed state machine its task names, and the window execution and the state-machine execution are both observable.
Emulator: the scenario makes no progress and is cut at the harness cap, with no window execution and no state-machine execution.
Why: the documented 'managed policy is sufficient for an ssm-prefixed state machine' behaviour cannot be relied on, and nothing the window was scheduled to run runs.
Fix: the maintenance-window scheduler's StepFunctions task invoker and the role it assumes (services/service-com-amazonaws-ssm-amazonssm/src/maintenance_window/…).
Traces: iam__ssm__stepfunctions.maintenance-window-task-starts-ssm-prefixed-state-machine-under-managed-window-policy.

Cause 2 of 2: RegisterTaskWithMaintenanceWindow accepts a Step Functions task when the caller lacks iam:PassRole on the service role.
AWS: the registration is refused with AccessDeniedException naming iam:PassRole and the role; no task is created.
Emulator: returns 200 with a WindowTaskId.
Why: a caller can attach a role it has no right to pass — the refusal that bounds privilege escalation is missing.
Fix: the PassRole check in ops/register_task_with_maintenance_window.rs.
Traces: iam__ssm__stepfunctions.register-step-functions-task-without-pass-role-rejected.

## Evidence
Cause 1: 'Check timed out after 60.0s' with no window execution observed.
Cause 2: 'the registration was expected to be refused, it returned {WindowTaskId: 3ec3fd0c-…, HTTPStatusCode: 200}'.

## Steps to Reproduce
1. Create a state machine named with the ssm- prefix, a window service role holding only AmazonSSMMaintenanceWindowRole, a due window and a target; register the STEP_FUNCTIONS task and poll for the window and state-machine executions.
2. As a principal with no iam:PassRole on that service role, call RegisterTaskWithMaintenanceWindow for the same task.

## Resolution
Cause 2 is fixed and its recorded unit passes: a register or an update that hands Systems Manager a `ServiceRoleArn` is now decided against `iam:PassRole` on that role and refused `AccessDeniedException` when IAM does not allow the pass (services/service-com-amazonaws-ssm-amazonssm/src/state/identity_authorization.rs, ops/register_task_with_maintenance_window.rs, ops/update_maintenance_window_task.rs; driven by tests/all/maintenance_window_task_pass_role.rs).

Cause 1's invoker is fixed: a dispatched STEP_FUNCTIONS task now starts the state machine its `TaskArn` names, through Step Functions itself, as a session of the role the task runs as, and the invocation reports the execution the serving service minted (src/state/maintenance_window_dispatch.rs; driven end to end across Systems Manager, Step Functions, IAM and STS by core/router/tests/all/ssm_maintenance_window_starts_its_state_machine.rs, the AWS-managed maintenance-window policy included).

Its recorded unit is still cut at the replay harness's 60 s cap, for a reason this issue does not own: the unit waits first for the window's own schedule to open a run, and this emulator opens a run exactly at the occurrence the stored schedule names, so a window whose first occurrence stands further away than that cap cannot be observed running inside it. That latency is cause 1 of the still-open issues/things-that-do-not-work/20261127T125407Z-ssm-2-causes-a-maintenance-window-s-schedule.md ("a window with a due Schedule never produces an execution"), which owns the scheduler; this unit is expected to pass once that issue lands.
