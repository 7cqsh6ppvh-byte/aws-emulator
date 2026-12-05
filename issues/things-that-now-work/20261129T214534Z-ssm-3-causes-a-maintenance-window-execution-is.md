Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ssm.maintenance-window-execution-failed-when-its-automation-task-fails ssm.maintenance-window-execution-with-a-failing-task-ends-failed ssm.maintenance-window-execution-listed-cancelled-after-cancel-mid-run ssm.maintenance-window-execution-task-invocation-times-out ssm.maintenance-window-executions-list-newest-first
Issue-Shape-Id: com.amazonaws.ssm#AmazonSSM
Issue-Key: ssm.maintenance-window-execution-failed-when-its-automation-task-fails|run#13|AssertionError|assert broken_run.get("Status") == "FAILED", (
Issue-Key: ssm.maintenance-window-execution-with-a-failing-task-ends-failed|run#18|AssertionError|assert got["Status"] == "FAILED", (
Issue-Key: ssm.maintenance-window-execution-listed-cancelled-after-cancel-mid-run|run#11|AssertionError|assert running["Status"] == "IN_PROGRESS", (
Issue-Key: ssm.maintenance-window-execution-task-invocation-times-out|run#24|AssertionError|assert duration_s > _TASK_TIMEOUT_SECONDS, (
Issue-Key: ssm.maintenance-window-executions-list-newest-first|run#18|AssertionError|assert starts == sorted(starts, reverse=True), (
Issue-Commit: 1f919f2c030811cb872c41bdb99b3ca406bfb203

# ssm: 3 causes — a maintenance window execution is always SUCCESS regardless of its tasks, its tasks never occupy real time (so an in-flight task cannot be observed or cancelled and TimeoutSeconds is never reached), and DescribeMaintenanceWindowExecutions lists oldest-first

> _Note: this issue was identified against the code base at commit `1f919f2c030811cb872c41bdb99b3ca406bfb203`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetMaintenanceWindowExecution

## Description
The emulator stands up maintenance windows and does produce WindowExecutions, but the execution record it produces is a fixed-shaped stub: it is born and completed in the same instant with a hard-coded terminal status, and the list is returned in insertion order. Three independent causes, each with its own failing checks.

Cause 1 of 3: a window execution's Status is always SUCCESS, never derived from the outcome of its tasks.
AWS: Smithy: GetMaintenanceWindowExecution.Status targets MaintenanceWindowExecutionStatus, enum values PENDING | IN_PROGRESS | SUCCESS | FAILED | TIMED_OUT | CANCELLING | CANCELLED | SKIPPED_OVERLAPPING; the same enum is carried by each item of DescribeMaintenanceWindowExecutions.WindowExecutions (MaintenanceWindowExecutionList), and GetMaintenanceWindowExecution additionally returns StatusDetails (length 0..250) explaining a non-SUCCESS status. AWS rolls the invocation outcomes up: a window whose registered task fails — here an AUTOMATION task whose aws:executeScript runbook raises — ends FAILED, with StatusDetails naming the failure; SUCCESS is reserved for a window all of whose task invocations succeeded.
Emulator: both the listed item and GetMaintenanceWindowExecution report Status 'SUCCESS' for a window whose only task raised. Observed listing item: {'WindowId': 'mw-…', 'WindowExecutionId': '…', 'Status': 'SUCCESS', 'StartTime': …, 'EndTime': …} — no StatusDetails, no FAILED anywhere, and the task's failure leaves no trace in the rollup. The emulator never emits FAILED/TIMED_OUT for a window execution at all.
Why: a client that gates on window outcome (an operator dashboard, a CI step that waits for the window and asserts SUCCESS, an alarm on FAILED windows) sees every patch/automation window as healthy. Failures of the work the window exists to run are silently reported as successes, which is the worst possible direction for this signal.
Fix: the SSM maintenance-window execution engine — the component that records a WindowExecution and its task executions/invocations must roll the per-invocation statuses up into the WindowExecution status (and populate StatusDetails for non-SUCCESS), instead of writing a constant SUCCESS; GetMaintenanceWindowExecution and DescribeMaintenanceWindowExecutions then serialize that stored status.
Traces: ssm.maintenance-window-execution-failed-when-its-automation-task-fails ('the window whose runbook raises should be listed FAILED, got … Status: SUCCESS'), ssm.maintenance-window-execution-with-a-failing-task-ends-failed ('GetMaintenanceWindowExecution reported SUCCESS for a window one of whose tasks raised, expected FAILED').

Cause 2 of 3: a window execution's task invocations do not occupy any real time — the execution reaches a terminal status within seconds of starting, so an in-flight task is never observable as IN_PROGRESS and never runs long enough to be cancelled or to hit its TimeoutSeconds.
AWS: recorded behavior only (the model states no duration). On AWS a registered task actually runs: a window whose first task sleeps ~45 s is observable through DescribeMaintenanceWindowExecutions as Status IN_PROGRESS while it runs, which is what makes CancelMaintenanceWindowExecution (Smithy: CancelMaintenanceWindowExecution, input WindowExecutionId, errors DoesNotExistException 400, InternalServerError 500) meaningful — it drives the execution to CANCELLING and then CANCELLED. Likewise an invocation registered with TimeoutSeconds=30 whose work outlasts that budget runs past 30 s and is then cut off, so the invocation's own StartTime/EndTime span exceeds the timeout.
Emulator: the execution is SUCCESS before any of this can be observed. Recorded: 'the window ended before its 45 s first task could be cancelled: {… Status: SUCCESS, StartTime 21:24:00, EndTime 21:24:18}', and for the timeout case the invocation's measured duration was 3.0 s against a 30 s TimeoutSeconds. The invocation records are synthesised with a token duration rather than reflecting the task actually running, so IN_PROGRESS, CANCELLING, CANCELLED and TIMED_OUT are unreachable states.
Why: a client cannot cancel a running window (there is never a running window to cancel), cannot distinguish a task that completed from one that was cut off at its timeout, and cannot build any progress UI or wait loop on IN_PROGRESS. Code that polls for IN_PROGRESS before acting hangs or takes the wrong branch.
Fix: the maintenance-window execution engine must drive invocations through the real task execution (so an invocation's StartTime/EndTime bracket the work, PENDING/IN_PROGRESS are published while it runs, TimeoutSeconds is enforced against elapsed time, and CancelMaintenanceWindowExecution transitions a live execution to CANCELLING/CANCELLED) rather than writing a pre-completed execution record.
Traces: ssm.maintenance-window-execution-listed-cancelled-after-cancel-mid-run, ssm.maintenance-window-execution-task-invocation-times-out ('expected the invocation to have run past its 30s TimeoutSeconds before completing, measured duration=3.0s').

Cause 3 of 3: DescribeMaintenanceWindowExecutions returns the window's executions oldest-first.
AWS: Smithy: DescribeMaintenanceWindowExecutions (input WindowId required, pattern ^mw-[0-9a-f]{17}$; output WindowExecutions + NextToken; paginated on WindowExecutions). Recorded behavior only for the ordering: AWS lists a window's executions newest-first, i.e. descending by the item's StartTime, so page one holds the most recent run.
Emulator: the items come back ascending by StartTime — recorded start times in listing order were ['2026-11-29T21:17:00Z', '2026-11-29T21:18:00Z'], i.e. the older run first.
Why: every client that reads 'the last run of this window' as WindowExecutions[0] — the console pattern and the one the paginator encourages — reads the FIRST run instead, and with pagination the newest execution can fall onto a later page entirely. The values above are from one run and are only an example; the requirement is the descending-by-StartTime order.
Fix: the DescribeMaintenanceWindowExecutions handler must sort the stored executions by StartTime descending before paginating, instead of returning them in insertion order.
Traces: ssm.maintenance-window-executions-list-newest-first.

Related but not covering these: open issue 20261127T125407Z-ssm-2-causes-a-maintenance-window-s-schedule.md concerns a window's Schedule producing no WindowExecution at all and missing NextExecutionTime; executions are now produced, and the three causes above are about the content, timing and ordering of those execution records.

## Evidence
Cause 1 — expected: DescribeMaintenanceWindowExecutions item and GetMaintenanceWindowExecution report Status='FAILED' (plus a StatusDetails sentence) for a window whose registered AUTOMATION task's runbook raised. Actual: Status='SUCCESS' in both, StatusDetails absent. Raw: "the window whose runbook raises should be listed FAILED, got {'WindowId': 'mw-fe00dd0bd95757f54', 'WindowExecutionId': '11055ef5-049d-4ca0-8424-956def4b07d9', 'Status': 'SUCCESS', 'StartTime': 2026-11-29 21:17:00, 'EndTime': 2026-11-29 21:17:12}" and "GetMaintenanceWindowExecution reported 'SUCCESS' for a window one of whose tasks raised, expected 'FAILED'". (Window id, execution id and timestamps are per-run values, not requirements.)

Cause 2 — expected: while a 45 s first task runs, the execution is listed Status='IN_PROGRESS' and can be driven to CANCELLED by CancelMaintenanceWindowExecution; and an invocation with TimeoutSeconds=30 whose work outlasts it shows an elapsed duration > 30 s. Actual: "the window ended before its 45 s first task could be cancelled: {… 'Status': 'SUCCESS', 'StartTime': 21:24:00, 'EndTime': 21:24:18}" — terminal before the first poll; and "expected the invocation to have run past its 30s TimeoutSeconds before completing (proving it was not cut off at the timeout), measured duration=3.0s".

Cause 3 — expected: WindowExecutions ordered newest-first (descending StartTime). Actual: ascending — "executions are not listed newest first: ['2026-11-29T21:17:00Z', '2026-11-29T21:18:00Z']".

## Steps to Reproduce
Cause 1: CreateMaintenanceWindow with a one-off at() Schedule, Duration=1, Cutoff=0, AllowUnassociatedTargets=true; CreateDocument a schemaVersion 0.3 runbook whose single aws:executeScript step raises; RegisterTaskWithMaintenanceWindow with TaskType=AUTOMATION pointing at that runbook and a window ServiceRoleArn; poll DescribeMaintenanceWindowExecutions(WindowId) until an item leaves PENDING/IN_PROGRESS and also call GetMaintenanceWindowExecution(WindowExecutionId) — both report SUCCESS instead of FAILED.

Cause 2: same setup but register a task whose work takes ~45 s; poll DescribeMaintenanceWindowExecutions from the moment the window is due — no item is ever IN_PROGRESS, so CancelMaintenanceWindowExecution has nothing to cancel. Separately register a task with TimeoutSeconds=30 over work that outlasts it, then read DescribeMaintenanceWindowExecutionTaskInvocations and subtract StartTime from EndTime — ~3 s.

Cause 3: let one window run twice (or register two one-off windows' executions), then call DescribeMaintenanceWindowExecutions(WindowId) and compare the items' StartTime order — ascending, not descending.
