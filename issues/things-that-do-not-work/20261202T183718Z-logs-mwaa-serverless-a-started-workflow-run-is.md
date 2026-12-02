Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: logs__mwaa-serverless.update-workflow-moves-task-logs-to-new-log-group logs__mwaa-serverless.workflow-task-output-reaches-configured-log-group
Issue-Key: logs__mwaa-serverless.update-workflow-moves-task-logs-to-new-log-group|_until_finished#23|AssertionError|assert time.monotonic() < deadline, f"run still {detail['RunState']!r} at its deadline"
Issue-Key: logs__mwaa-serverless.workflow-task-output-reaches-configured-log-group|_wait_run#22|AssertionError|assert time.monotonic() < deadline, f"run still {detail['RunState']!r} at the deadline"
Issue-Commit: b9829c8f19a1be6eea8e72f987daf2d6c7a512ec

# logs__mwaa-serverless: a started workflow run is still STARTING when both cross-service log-delivery checks give up — no run ever becomes terminal on this path, so TaskInstances/LogStream stay empty and no task output reaches the configured CloudWatch Logs group

> _Note: this issue was identified against the code base at commit `b9829c8f19a1be6eea8e72f987daf2d6c7a512ec`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetWorkflowRun

## Description
One root cause, observed by both surviving cross-service checks of the logs__mwaa-serverless group (the third check of that group, create-workflow-log-group-name-outside-logs-grammar-rejected, now passes, and the 23 single-service mwaa-serverless checks all pass).

This cause was previously filed and is currently marked FIXED as 20261127T110309Z-logs-mwaa-serverless-2-net-new-causes-a.md (Cause 1 of that issue). The fix did not hold for this path: both checks still read RunDetail.RunState == 'STARTING' at their deadline. It is NOT written as a REOPENS because nothing is refused here — every call answers 2xx; the run simply never becomes observably terminal. Cause 2 of that issue (the 'Invalid logGroupName or KmsKeyId' refusal wording) is genuinely fixed and is not re-filed.

Cause 1 of 1: a run started by StartWorkflowRun is never observed to leave STARTING on the logging-configured path, so nothing of its execution is observable.
Failing checks: logs__mwaa-serverless.update-workflow-moves-task-logs-to-new-log-group, logs__mwaa-serverless.workflow-task-output-reaches-configured-log-group

AWS: Smithy (services/service-com-amazonaws-mwaaserverless-amazonmwaaserverless/smithy-model/com-amazonaws-mwaaserverless-amazonmwaaserverless.json): StartWorkflowRun -> {RunId: IdString(1..255), Status: WorkflowRunStatus, StartedAt}; GetWorkflowRun -> {RunDetail: WorkflowRunDetail}. WorkflowRunStatus is an enum with values STARTING | QUEUED | RUNNING | SUCCESS | FAILED | TIMEOUT | STOPPING | STOPPED, and WorkflowRunDetail documents RunState as "The current execution state of the workflow run", CompletedOn as "null if the run is not complete", Duration as "null if the run is not complete", ErrorMessage as "null if the workflow run completed successfully" and TaskInstances as "A list of task instance IDs that are part of this workflow run". GetTaskInstance returns LogStream (IdString) for an instance. So a run is modelled to progress out of the initial STARTING state into a terminal WorkflowRunStatus, to acquire one task instance per declared task, and — per the MWAA Serverless execution-role documentation the checks cite — to export the task's stdout to the log group named by LoggingConfiguration.LogGroupName. On AWS the one-BashOperator YAML definitions these checks deploy advance STARTING -> RUNNING -> SUCCESS well inside the checks' polling window, populate TaskInstances with exactly one id, and deliver the echoed line to that group's stream.

Emulator: GetWorkflowRun(WorkflowArn, RunId) answers 200 with RunDetail.RunState == "STARTING" for the whole window each check is prepared to wait, and both checks fail on their own poll guard: "AssertionError: run still 'STARTING' at its deadline" (update-workflow-moves-task-logs-to-new-log-group, _until_finished, polling every 2 s against {SUCCESS, FAILED, TIMEOUT, STOPPED} until min(900 s, budget-150 s)) and "AssertionError: run still 'STARTING' at the deadline" (workflow-task-output-reaches-configured-log-group, _wait_run, same terminal set). Because the run is never terminal on this path, RunDetail.TaskInstances is never populated, GetTaskInstance has no LogStream to name, FilterLogEvents on the configured log group returns no event carrying the task's echoed marker, and DescribeLogStreams lists no stream — so every downstream assertion of both checks (delivery into the group named by LoggingConfiguration, exactly one task instance for a one-task definition, the stream identity, and the negative control that the log group replaced by UpdateWorkflow stays empty) is unreachable. Note the contrast that scopes this: the crate's run lifecycle does advance for the single-service checks (all 23 pass, including the run-duration one), so the stall is specific to this path — a workflow whose version carries a LoggingConfiguration naming a real CloudWatch Logs group, whose definition comes from S3 and whose run therefore exports output across services.

Hypothesis (neither the model nor the recording states the mechanism, so this is labelled as such): the per-request lifecycle advance is state.rs's WorkflowRun::settle(now), reached from GetWorkflowRun via store.advance_clock(), with STARTING -> QUEUED owed after RUN_ADMITTED_AFTER (400 ms) and QUEUED -> RUNNING after RUN_DEQUEUED_AFTER (300 ms); on this path either that advance is not reached/not persisted for a run that carries a log_group_name (the handler exports the pending lines through crate::state::run_logs::publish after dropping the store), or the cross-service export path makes the scenario so slow that the check's remaining budget is consumed before a second poll is served, leaving the run's initial state the only state a client can ever observe. Either way the client-visible divergence is the same and is the emulator's: a run on the logging-configured path is never seen to progress, and its logs never arrive.

Why: a client that starts a run and polls GetWorkflowRun for a terminal RunState waits forever — the documented contract (CompletedOn/Duration/ErrorMessage become non-null, TaskInstances fills in) is never satisfied. Any orchestration that starts a workflow and then reads the task's log output through CloudWatch Logs hangs instead of completing, and the entire MWAA Serverless data plane — the only externally visible effect of a workflow being its task output in the configured log group — cannot be exercised. The UpdateWorkflow re-pointing of LoggingConfiguration also cannot be verified, so a client cannot tell whether its logs move to the new group or keep going to the old one.

Fix: the workflow-run lifecycle advance and its log export in the mwaa-serverless service crate — WorkflowRun::settle and the run_logs export it feeds, as read by GetWorkflowRun's RunDetail projection. A run must leave STARTING, execute its definition's task instances (populating RunDetail.TaskInstances and each instance's LogStream), reach a terminal WorkflowRunStatus (SUCCESS for a single successful BashOperator task) with CompletedOn/Duration set and ErrorMessage absent, and deliver the task's stdout to the LogGroupName the version it runs configured — the CURRENT group after UpdateWorkflow re-points LoggingConfiguration, and never the replaced one — all within a window a polling client can observe.

Traces: logs__mwaa-serverless.update-workflow-moves-task-logs-to-new-log-group, logs__mwaa-serverless.workflow-task-output-reaches-configured-log-group. Components: services/service-com-amazonaws-mwaaserverless-amazonmwaaserverless/src/ops/start_workflow_run.rs (lines 444-509, the run record and its next_status_at), src/ops/get_workflow_run.rs (lines 218-295, advance_clock/settle/publish), src/state.rs (lines 103-126 the lifecycle spans, 649+ WorkflowRun::settle, 1932 advance_clock), src/state/run_logs.rs.

## Evidence
Expected (AWS): after StartWorkflowRun on a workflow whose definition declares one BashOperator task and whose LoggingConfiguration names an existing log group, GetWorkflowRun(WorkflowArn, RunId).RunDetail.RunState leaves STARTING and reaches a terminal WorkflowRunStatus — SUCCESS for these definitions — with CompletedOn and Duration non-null, ErrorMessage absent, and RunDetail.TaskInstances holding exactly one IdString; GetTaskInstance on that id returns a LogStream, FilterLogEvents on the configured group returns the line the task echoed, and DescribeLogStreams lists that stream.

Actual (replay, both calls HTTP 200): RunDetail.RunState == "STARTING" on every read until the check's deadline.
  check logs__mwaa-serverless.update-workflow-moves-task-logs-to-new-log-group
    File "check_logs__mwaa_serverless_update_workflow_moves_task_logs_to_new_log_group.py", line 130, in _until_finished
      assert time.monotonic() < deadline, f"run still {detail['RunState']!r} at its deadline"
    AssertionError: run still 'STARTING' at its deadline
  check logs__mwaa-serverless.workflow-task-output-reaches-configured-log-group
    File "check_logs__mwaa_serverless_workflow_task_output_reaches_configured_log_group.py", line 178, in _wait_run
      assert time.monotonic() < deadline, f"run still {detail['RunState']!r} at the deadline"
    AssertionError: run still 'STARTING' at the deadline
Both loops poll GetWorkflowRun every 2 s against the terminal set {SUCCESS, FAILED, TIMEOUT, STOPPED}; 'STARTING' is the modelled INITIAL WorkflowRunStatus, so no progress at all is observable. No assertion after the poll is ever reached, so TaskInstances, GetTaskInstance.LogStream, FilterLogEvents on the configured group and the empty-old-group control are all unverified.

Suite context: logs__mwaa-serverless 1/3 (33%), mwaa-serverless 23/23 (100%) — the stall is confined to the cross-service logging path. Prior filing of the same cause: 20261127T110309Z-logs-mwaa-serverless-2-net-new-causes-a.md, currently marked fixed.

## Steps to Reproduce
1. logs.CreateLogGroup(logGroupName=<groupA>) and logs.CreateLogGroup(logGroupName=<groupB>).
2. s3.CreateBucket(<bucket>); PutObject v1.yaml and v2.yaml, each a one-task YAML definition whose single task is airflow.providers.standard.operators.bash.BashOperator with bash_command "echo <unique marker>".
3. iam.CreateRole with a trust policy for airflow-serverless.amazonaws.com and a policy allowing s3:GetObject on the bucket and logs:CreateLogStream/logs:PutLogEvents on both groups.
4. mwaa-serverless.CreateWorkflow(Name=<name>, DefinitionS3Location={Bucket:<bucket>, ObjectKey:"v1.yaml"}, RoleArn=<role>, LoggingConfiguration={"LogGroupName": <groupA>}) -> WorkflowArn.
5. (second check only) mwaa-serverless.UpdateWorkflow(WorkflowArn, DefinitionS3Location={ObjectKey:"v2.yaml"}, RoleArn, LoggingConfiguration={"LogGroupName": <groupB>}); GetWorkflow confirms LoggingConfiguration.LogGroupName == <groupB>.
6. mwaa-serverless.StartWorkflowRun(WorkflowArn) -> RunId (200).
7. Poll mwaa-serverless.GetWorkflowRun(WorkflowArn, RunId) every 2 s: RunDetail.RunState stays "STARTING" and never reaches SUCCESS/FAILED/TIMEOUT/STOPPED; RunDetail.TaskInstances stays absent/empty; CompletedOn and Duration stay null.
8. logs.FilterLogEvents(logGroupName=<the configured group>, filterPattern='"<marker>"') returns no events and logs.DescribeLogStreams(logGroupName=<the configured group>) lists no stream, so GetTaskInstance has no LogStream to name.
