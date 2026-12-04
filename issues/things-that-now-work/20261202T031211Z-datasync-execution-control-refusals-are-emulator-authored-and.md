Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: datasync.cancel-rejected-once-execution-has-ended datasync.cancel-task-execution-rejects-completed-execution datasync.update-task-execution-rejects-completed-execution datasync.cancelled-execution-task-report-result-is-error
Issue-Shape-Id: com.amazonaws.datasync#FmrsService
Issue-Key: datasync.cancel-rejected-once-execution-has-ended|run#33|AssertionError|assert got == ("InvalidRequestException",
Issue-Key: datasync.cancel-task-execution-rejects-completed-execution|run#22|AssertionError|assert got == (
Issue-Key: datasync.update-task-execution-rejects-completed-execution|run#29|AssertionError|assert got == (
Issue-Key: datasync.cancelled-execution-task-report-result-is-error|_report_written#23|AssertionError|raise AssertionError(
Issue-Commit: 0c67676350e68d8d8e0669c33ee880df751b9b6e

# DataSync execution-control refusals are emulator-authored and task reports are written off AWS's report path (3 causes)

> _Note: this issue was identified against the code base at commit `0c67676350e68d8d8e0669c33ee880df751b9b6e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CancelTaskExecution

## Description
THREE net-new root causes on the DataSync task-execution surface, all found by replaying the behavioral suite against the booted emulator (datasync scored 14/18; these are the four failing checks). Model consulted: services/service-com-amazonaws-datasync-fmrsservice/smithy-model/com-amazonaws-datasync-fmrsservice.json — CancelTaskExecution, UpdateTaskExecution and DescribeTaskExecution each model only InternalException (HTTP 500) and InvalidRequestException (HTTP 400); DescribeTaskExecution output carries ReportResult and TaskReportConfig. Every execution id, task id, bucket name and subdirectory quoted below is a request/state value filling a message or key template — none of them is a requirement.

=== Cause 1 of 3: the CancelTaskExecution refusal for an execution that has already ENDED is emulator-authored text ===
AWS: a CancelTaskExecution naming a run that has already reached a terminal state is refused with HTTP 400 InvalidRequestException and the message "Sync task cannot be cancelled in its current status: COMPLETED." The fixed text is "Sync task cannot be cancelled in its current status: " … "."; the one variable part is the run's INTERNAL status, and for an ended run that status is COMPLETED whichever way the run ended — the recordings show the same message both for a run that finished normally (DescribeTaskExecution Status SUCCESS) and for a run the caller had stopped (DescribeTaskExecution Status ERROR, Result.ErrorCode InvalidOpOnCancelledTask). The message therefore never names the execution and never repeats the API-level Status that DescribeTaskExecution reports (recorded behavior for the status word; the Smithy model states only the error class).
Emulator: both calls are refused as InvalidRequestException but with its own sentence — "Task execution exec-00000000000000001 is in status ERROR and cannot be cancelled." for the stopped run and "Task execution exec-00000000000000001 is in status SUCCESS and cannot be cancelled." for the finished one. The template is built in crate::state::execution_not_cancellable: "Task execution {execution} is in status {status} and cannot be cancelled." over resource_id(arn) and the API TaskExecutionStatus, i.e. wrong fixed text, an extra variable part (the execution id) and the API status where AWS words the internal one.
Why: the message is the only description a client gets of why the stop was rejected. A caller (or a test, or a log matcher) keying on AWS's sentence does not recognise this refusal, and because the emulator leaks the API status it also reports two different strings for one error class where AWS reports one.
Fix: the shared refusal helper for this class in the service state (crate::state::execution_not_cancellable, used by the CancelTaskExecution handler) — word it as AWS does and derive the status word from the run's internal state, not from the reported TaskExecutionStatus. Hypothesis (not provable from these checks, which inspect only Error.Code and Error.Message): like every other DataSync refusal this service words, it should also carry errorCode/datasyncErrorCode, and this helper sets both to None.
Traces: datasync.cancel-rejected-once-execution-has-ended, datasync.cancel-task-execution-rejects-completed-execution.

=== Cause 2 of 3: the UpdateTaskExecution refusal for a COMPLETED execution is emulator-authored text ===
AWS: an UpdateTaskExecution whose TaskExecutionArn names a run that has already completed is refused with HTTP 400 InvalidRequestException and the message "Invalid parameter: When dynamically updating syncOptions, one cannot specify a task that's already completed." — that whole string is FIXED text for this error class: it names no request value and no status at all.
Emulator: HTTP 400 InvalidRequestException with "Task execution exec-00000000000000002 is in status SUCCESS and cannot be updated." — a second emulator-authored template, built inline in the UpdateTaskExecution handler from resource_id(arn) and the API status, deliberately mirroring Cause 1's sentence shape.
Why: same client impact as Cause 1 on a different operation — a caller that distinguishes "this run already finished, re-start it instead of re-throttling it" by AWS's message sees an unrelated string, and the emulator additionally advertises the run's status in an error where AWS advertises none.
Fix: the UpdateTaskExecution handler's terminal-status branch (its own refusal, next to the execution_not_found path it already shares) — emit AWS's fixed sentence for this class, with no interpolation.
Traces: datasync.update-task-execution-rejects-completed-execution.

=== Cause 3 of 3: a run's task report is written to a key outside AWS's report layout, so the report is unfindable ===
AWS: a run whose TaskReportConfig names an S3 destination with a Subdirectory writes its report objects under a report-TYPE segment inside that subdirectory — summary reports under "<Subdirectory>/Summary-Reports/…" (detailed reports under "<Subdirectory>/Detailed-Reports/…"), keyed below that by the task and the execution and suffixed ".json". The requirement is the layout, not one run's values: for OutputType SUMMARY_ONLY with Subdirectory "audit", the object a client finds by listing prefix "audit/" has a key beginning "audit/Summary-Reports/", containing the run's execution id, ending ".json" (recorded behavior; the Smithy model describes TaskReportConfig and ReportResult but not the key layout).
Emulator: the run does write exactly one object into the reports bucket under the "audit/" prefix and ReportResult settles to Status SUCCESS, but the key has no report-type segment at all. crate::state::task_report::report_target builds "{prefix}/{task}/{id}/{id}.summary.json" (e.g. "audit/task-…/exec-…/exec-… .summary.json"), so nothing under "<Subdirectory>/Summary-Reports/" ever exists; the check polls for the full execution budget and fails with "report result still {'Status': 'SUCCESS'} with 1 report keys after 28s".
Why: a client that locates its task reports the documented way — listing or getting "<subdirectory>/Summary-Reports/…" — finds no report for a run the service says reported successfully, so report ingestion, audit pipelines and lifecycle rules scoped to that prefix all see an empty bucket while an orphan object sits elsewhere.
Fix: the report-target builder in the task-report component (crate::state::task_report::report_target), which owns the key layout. Read from the checkout but not yet exercised, because the key assertion fails first: the summary DOCUMENT that component writes (crate::state::task_report::summary) also uses its own member names — TaskExecutionArn/Status/FilesTransferred at the top level — where AWS's summary report names AccountId, TaskExecutionId, OverallStatus, SourceLocation.LocationId, DestinationLocation.LocationId, Result.{FilesTransferred,BytesTransferred} and Filters.Includes; and the same check next asserts that a run stopped before it launched reports ReportResult Status ERROR with ErrorCode "TaskReportNoReportsGenerated" and ErrorDetail "Execution error occurred prior to generating any task reports", while this component records only a bare PhaseStatus::Error for it. Expect those to surface once the key is right.
Traces: datasync.cancelled-execution-task-report-result-is-error.

Related open issues, none of which the replay records as owning any check above (the suite marks no datasync check ALREADY FILED or OWNED): 20261029T180920Z-datasync-task-reads-never-settle-to-available-omit.md, 20261129T030106Z-datasync-location-and-task-read-backs-are-stale.md and 20261124T074558Z (fixed) all concern successful 200 read-back bodies; 20261130T014731Z-datasync-updatetask-option-validation-diverges-enhanced-verifymode-accepted.md concerns UpdateTask (the task, not a task EXECUTION) option validation; 20261129T030106Z-datasync-refusal-surface-diverges-wrong-statuses-wrong-error.md (fixed) covered CreateTask/DeleteLocation/ListTaskExecutions/StartTaskExecution/DescribeTaskExecution/UpdateLocationAzureBlob refusals and explicitly left CancelTaskExecution and UpdateTaskExecution to their then-open stub issues; those two stub issues are now fixed, so both operations answer — wrongly, as Causes 1 and 2.

## Evidence
Replay of suite simparity-behavioral-aws-v1 against the booted emulator: 14/24 checks passed overall; per-service datasync 14/18 (78%), 4 failed. All four failures are verdict=mismatch and none carries an ALREADY FILED or OWNED marker.

1) datasync.cancel-rejected-once-execution-has-ended — Cause 1. The run is started, cancelled, and settles to Status ERROR with Result.ErrorCode InvalidOpOnCancelledTask (both asserts pass). The SECOND CancelTaskExecution of it is then refused, but with the wrong text:
   expected ('InvalidRequestException', 'Sync task cannot be cancelled in its current status: COMPLETED.')
   got      ('InvalidRequestException', 'Task execution exec-00000000000000001 is in status ERROR and cannot be cancelled.')
   AssertionError: second cancel answered (...)

2) datasync.cancel-task-execution-rejects-completed-execution — Cause 1, other status. CancelTaskExecution of a run that finished normally:
   expected ('InvalidRequestException', 'Sync task cannot be cancelled in its current status: COMPLETED.')
   got      ('InvalidRequestException', 'Task execution exec-00000000000000001 is in status SUCCESS and cannot be cancelled.')
   AssertionError: cancelling a succeeded execution answered (...)
   The two expectations are identical, which is what shows COMPLETED to be the fixed status word of this error class rather than the API Status.

3) datasync.update-task-execution-rejects-completed-execution — Cause 2. UpdateTaskExecution(Options={BytesPerSecond: ...}) on a run that already completed:
   expected ('InvalidRequestException', "Invalid parameter: When dynamically updating syncOptions, one cannot specify a task that's already completed.")
   got      ('InvalidRequestException', 'Task execution exec-00000000000000002 is in status SUCCESS and cannot be updated.')
   AssertionError: updating a completed execution answered (...)

4) datasync.cancelled-execution-task-report-result-is-error — Cause 3. StartTaskExecution with TaskReportConfig {Destination.S3.{Subdirectory: "audit", S3BucketArn: <reports bucket>, BucketAccessRoleArn: <role>}, OutputType: SUMMARY_ONLY}; the run ends SUCCESS and its ReportResult settles to SUCCESS, but no key under the listing of prefix "audit/" matches "audit/Summary-Reports/…<execution id>….json":
   AssertionError: report result still {'Status': 'SUCCESS'} with 1 report keys after 28s
   (the poll requires ReportResult.Status terminal AND one summary key under "audit/Summary-Reports/" naming the execution; only the second half fails, i.e. an object was written, to the wrong key).

Code read from this checkout (citations only): services/service-com-amazonaws-datasync-fmrsservice/src/state.rs:1769-1789 (execution_not_cancellable builds "Task execution {execution} is in status {status} and cannot be cancelled." with error_code: None, datasync_error_code: None); src/ops/cancel_task_execution.rs:164-174 (handler propagates store.cancel_execution's refusal unchanged); src/ops/update_task_execution.rs:200-217 (inline terminal-status refusal "Task execution {} is in status {} and cannot be updated.", both code members None); src/state/task_report.rs:140-169 (report_target keys the object "{prefix}/{task}/{id}/{id}.summary.json" — no Summary-Reports segment) and :178-209 (summary document member names) and :59-80 plus :111-132 (a stopped run records a bare PhaseStatus::Error as its report outcome). Model facts from smithy_query on services/service-com-amazonaws-datasync-fmrsservice/smithy-model/com-amazonaws-datasync-fmrsservice.json.

## Steps to Reproduce
Boot the emulator from this checkout and replay the four datasync behavioral checks listed in trace_ids.

Cause 1: create two S3 locations over one bucket and a task between them, StartTaskExecution, CancelTaskExecution, and poll DescribeTaskExecution until Status is ERROR. Call CancelTaskExecution on that same execution again. Observe InvalidRequestException with "Task execution <exec id> is in status ERROR and cannot be cancelled." instead of "Sync task cannot be cancelled in its current status: COMPLETED." Repeat with a run allowed to finish (Status SUCCESS): the emulator substitutes SUCCESS into its own sentence, where AWS answers the identical COMPLETED message. Replay: datasync.cancel-rejected-once-execution-has-ended, datasync.cancel-task-execution-rejects-completed-execution.

Cause 2: let a task execution finish (Status SUCCESS), then UpdateTaskExecution(TaskExecutionArn=<that run>, Options={"BytesPerSecond": <any value>}). Observe InvalidRequestException with "Task execution <exec id> is in status SUCCESS and cannot be updated." instead of the fixed "Invalid parameter: When dynamically updating syncOptions, one cannot specify a task that's already completed." Replay: datasync.update-task-execution-rejects-completed-execution.

Cause 3: create three buckets (source, destination, reports) and a role DataSync can assume for all three, put objects in the source, create S3 locations and a task, then StartTaskExecution with TaskReportConfig={"Destination":{"S3":{"Subdirectory":"audit","S3BucketArn":"arn:aws:s3:::<reports bucket>","BucketAccessRoleArn":"<role arn>"}},"OutputType":"SUMMARY_ONLY"}. Wait for the run to end and for DescribeTaskExecution.ReportResult.Status to settle, then ListObjectsV2(Bucket=<reports bucket>, Prefix="audit/"). Observe one key of the form "audit/<task id>/<exec id>/<exec id>.summary.json" and nothing under "audit/Summary-Reports/". Replay: datasync.cancelled-execution-task-report-result-is-error.
