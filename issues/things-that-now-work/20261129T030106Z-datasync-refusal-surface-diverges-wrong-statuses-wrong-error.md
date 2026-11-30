Issue-Source: trace-sweep-divergence
Issue-Trace: datasync-s3-enhanced-task-verify-mode-lifecycle
Issue-Step: task#10
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: datasync-s3-enhanced-task-verify-mode-lifecycle datasync-task-execution-refusals datasync-azure-blob-location-update
Issue-Shape-Id: com.amazonaws.datasync#FmrsService
Issue-Key: datasync|CreateTask|4xx->2xx|$.__type
Issue-Key: datasync|CreateTask|4xx->2xx|$.datasyncErrorCode
Issue-Key: datasync|CreateTask|4xx->2xx|$.errorCode
Issue-Key: datasync|CreateTask|4xx->2xx|$.message
Issue-Key: datasync|CreateTask|4xx->2xx|status
Issue-Key: datasync|DeleteLocation|2xx->4xx|status
Issue-Key: datasync|ListTaskExecutions|2xx->4xx|$.TaskExecutions
Issue-Key: datasync|ListTaskExecutions|2xx->4xx|status
Issue-Key: datasync|StartTaskExecution|4xx->4xx|$.datasyncErrorCode
Issue-Key: datasync|StartTaskExecution|4xx->4xx|$.errorCode
Issue-Key: datasync|DescribeTaskExecution|4xx->4xx|$.datasyncErrorCode
Issue-Key: datasync|DescribeTaskExecution|4xx->4xx|$.errorCode
Issue-Key: datasync|DescribeTaskExecution|4xx->4xx|$.message
Issue-Key: datasync|UpdateLocationAzureBlob|4xx->4xx|$.message
Issue-Commit: 0fe04ee0963d1471235c742b1c66ed96c148a0f1

# DataSync refusal surface diverges: wrong statuses, wrong error codes and mis-ordered validation message (6 causes)

> _Note: this issue was identified against the code base at commit `0fe04ee0963d1471235c742b1c66ed96c148a0f1`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateTask

## Description
SIX root causes on the DataSync refusal surface: a request AWS rejects is accepted, two requests AWS accepts are rejected, a refusal carries the wrong error-class code, a not-found refusal carries no code at all and names the resource by ARN instead of by its id, and a multi-violation constraint message lists its violations in the wrong order. Model consulted: services/service-com-amazonaws-datasync-fmrsservice/smithy-model/com-amazonaws-datasync-fmrsservice.json (CreateTask / DeleteLocation / ListTaskExecutions / StartTaskExecution / DescribeTaskExecution / UpdateLocationAzureBlob, each modelling InternalException(500) and InvalidRequestException(400) only; Options$VerifyMode documentation; ListTaskExecutions input TaskArn OPTIONAL + @paginated{items:TaskExecutions}). All named ARNs, task ids and execution ids below are the recordings' request/state values filling a message template — they are not requirements.

=== Cause 1 of 6: CreateTask accepts TaskMode ENHANCED together with VerifyMode POINT_IN_TIME_CONSISTENT, which AWS refuses ===
AWS: Options$VerifyMode's own model documentation states that POINT_IN_TIME_CONSISTENT "is the default option for Basic mode tasks and isn't currently supported with Enhanced mode tasks". A CreateTask whose TaskMode is ENHANCED and whose effective Options.VerifyMode is POINT_IN_TIME_CONSISTENT is therefore refused before any task is created: HTTP 400, __type InvalidRequestException, errorCode and datasyncErrorCode both "InvalidParameter", message "Invalid parameter: With TaskMode ENHANCED, DataSync can't verify that both locations are fully synchronized. Specify a different task verification option. We recommend verifying only what DataSync transfers.." — that whole string is FIXED text for this error class (it names no request value), including the doubled final period.
Emulator: the request succeeds — HTTP 200 with a TaskArn, no error body at all ($.__type, $.errorCode, $.datasyncErrorCode and $.message all missing). CreateTask's validation chain (services/service-com-amazonaws-datasync-fmrsservice/src/ops/create_task.rs) checks same-source-and-destination and crate::state::conflicting_options, but holds no rule pairing TaskMode with VerifyMode: crate::state::OPTION_CONFLICTS (state.rs lines 1824-1845) only pairs Options members with each other, and state::default_options already knows the mode distinction (ONLY_FILES_TRANSFERRED for ENHANCED) without enforcing it against a caller-supplied value.
Why: a client that asks for an unsupported verification mode is told the task exists. It then runs a task configured in a way the service never permits, so the transfer it believes is end-to-end verified is not, and the error-handling path a client has for this misconfiguration is never exercised. The stray task also keeps referencing its locations, which is what breaks Cause 2's teardown.
Fix: CreateTask's option validation — a mode-dependent rule alongside the existing conflicting_options check, refusing ENHANCED + POINT_IN_TIME_CONSISTENT with InvalidRequestException/InvalidParameter and the fixed message above (and keeping the same reading for a StartTaskExecution override that produces those effective options).
Traces: datasync-s3-enhanced-task-verify-mode-lifecycle#task#10.

=== Cause 2 of 6: DeleteLocation refuses a location a task still references, which the recording deletes successfully ===
AWS: DeleteLocation "Deletes a transfer location resource from DataSync" and models exactly two errors, InternalException(500) and InvalidRequestException(400); nothing in the model declares an "in use" refusal. In the recording both of the fixture's locations are deleted at teardown and each answers HTTP 200 with an empty body.
Emulator: both teardown deletes answer HTTP 400 ("status: expected 200, got 400"). src/ops/delete_location.rs lines 156-160 propagates crate::state::remove_location's refusal, and state.rs lines 1274-1280 refuses an ARN when tasks_referencing_location is non-empty. Hypothesis (the two readings a fixer must separate): the immediate trigger here is Cause 1 — the task the emulator wrongly created still names both locations, so the in-use branch fires on a fixture where AWS had no task at all at teardown; independently, that in-use rule is an invention of this emulator, since DataSync lets a location be deleted and leaves the task that pointed at it unable to run rather than refusing the delete.
Why: teardown of any client's provisioning flow fails against the emulator — a resource AWS removes is left behind, and the 400 is indistinguishable from a malformed-request refusal, so cleanup loops retry forever or abort.
Fix: CreateTask's validation (Cause 1) and the location-removal rule in the service state — DeleteLocation must remove the location its ARN addresses and answer 200, keeping only the refusal for an ARN that resolves to no location.
Traces: datasync-s3-enhanced-task-verify-mode-lifecycle#teardown#16 (cluster also covers teardown#17).

=== Cause 3 of 6: ListTaskExecutions refuses a TaskArn that resolves to no task instead of returning an empty page ===
AWS: ListTaskExecutions takes an OPTIONAL TaskArn and is @paginated over TaskExecutions; it FILTERS by the ARN rather than resolving it. The recording answers HTTP 200 with "TaskExecutions": [] for a TaskArn the account holds no task under.
Emulator: HTTP 400 with the task-not-found refusal ("status: expected 200, got 400", "$.TaskExecutions: missing (expected [], got None)"). src/ops/list_task_executions.rs lines 176-183 resolves input.task_arn against store.tasks and returns crate::state::task_not_found when absent — the comment there states the reading explicitly ("a client error rather than an empty page"), and it is the wrong one for a list operation.
Why: a client polling a task's executions — or listing them after the task was deleted — gets a hard client error where AWS reports "no executions", so code that treats 400 as a programming error aborts instead of reading an empty list. It also makes the operation's paginated contract unusable as a probe.
Fix: the ListTaskExecutions handler — drop the existence check and keep TaskArn purely as a filter, so an unresolvable (or deleted) TaskArn yields 200 with an empty TaskExecutions list and no NextToken.
Traces: datasync-task-execution-refusals#task#14.

=== Cause 4 of 6: StartTaskExecution's contradictory-options refusal is classified InvalidParameter instead of InvalidSyncOption ===
AWS: when the options in effect for a run contradict each other, the refusal is HTTP 400 InvalidRequestException whose errorCode and datasyncErrorCode are both "InvalidSyncOption" — the error-class discriminator for a bad SyncOption combination — with the message "Invalid SyncOption value. Option: <first>,<second>, Value: <first value>,<second value>." (fixed text; the member names and their values come from the request's effective options). The recording's message matches the emulator's already; only the class code diverges.
Emulator: errorCode and datasyncErrorCode are both "InvalidParameter" — src/ops/start_task_execution.rs line 258 labels the crate::state::conflicting_options refusal with crate::state::INVALID_PARAMETER_CODE.
Why: errorCode/datasyncErrorCode is what a client switches on; a caller that retries or reports specifically on InvalidSyncOption (a bad option pair it can fix by changing OverrideOptions) sees the generic parameter error instead and cannot tell this refusal apart from any other malformed value.
Fix: the StartTaskExecution handler's classification of that refusal (line 258) — carry the InvalidSyncOption code there. Narrow the change to StartTaskExecution: no CreateTask step in this corpus diverges on this code, so create_task.rs's own conflicting_options refusal should be left as it is rather than re-labelled wholesale.
Traces: datasync-task-execution-refusals#task#8.

=== Cause 5 of 6: DescribeTaskExecution's not-found refusal carries no error code and names the execution by full ARN ===
AWS: an unresolvable TaskExecutionArn is refused with HTTP 400 InvalidRequestException carrying errorCode and datasyncErrorCode both "SyncTaskNotFound" and the message "Task execution <execution id> is not found." — fixed text "Task execution " ... " is not found." around ONE variable part, the bare execution resource id (the exec-<17 hex digits> segment), not the ARN that addressed it. This is the same shape as the task refusal this service already words that way (state.rs lines 1483-1490: "Task <task id> is not found." with SyncSetNotFound, built over the resource_id helper).
Emulator: src/ops/describe_task_execution.rs lines 300-312 builds the exception inline with error_code: None and datasync_error_code: None (both members therefore absent from the body) and interpolates input.task_execution_arn whole, producing "Task execution arn:aws:datasync:<region>:<account>:task/task-<id>/execution/exec-<id> is not found." instead of "Task execution exec-<id> is not found.".
Why: the response has no machine-readable error class at all, so a client cannot distinguish "this execution does not exist" from any other InvalidRequestException and its not-found handling never runs; and the message text differs from AWS's for the same class, breaking assertions and log matching.
Fix: the DescribeTaskExecution handler's not-found path, through a shared refusal in the service state next to task_not_found — one execution_not_found helper carrying the SyncTaskNotFound code in both code members and the bare execution id in the message, so every operation resolving a TaskExecutionArn words it identically.
Traces: datasync-task-execution-refusals#task#11.

=== Cause 6 of 6: a multi-violation constraint message lists the violations in the wrong order ===
AWS: when one member breaks two constraints, the aggregated validation message lists them in a fixed order — the pattern violation BEFORE the length violation: "2 validation errors detected: Value at '<member path>' failed to satisfy constraint: Member must satisfy regular expression pattern: <pattern>; Value at '<member path>' failed to satisfy constraint: Member must have length greater than or equal to <min>". Fixed text is the count prefix, the "Value at '...' failed to satisfy constraint: " frame, the two constraint phrasings and the "; " separator; the variable parts are the member path, the pattern and the minimum, all taken from the request and the model (here sasConfiguration.token against AzureBlobSasConfiguration's token, pattern ^.+$, min length 1). Status and class are the same on both sides (HTTP 400).
Emulator: the two clauses are emitted in the opposite order — length-greater-than-or-equal first, pattern second — so the whole message string differs from AWS's for the same request ($.message value_mismatch; everything else in the response matches).
Why: the message is the only description of what is wrong with the request. A client (or a test) that matches on it, or a user reading it, sees a different string for the identical input, and the ordering is deterministic in AWS so it is relied on.
Fix: the shared constraint-validation layer that aggregates per-member violations into one message (it runs before this operation's handler, which is why the handler itself is not involved) — order a member's violations pattern-before-length.
Traces: datasync-azure-blob-location-update#task#6.

Related open issues, none of which the replay records as owning any cluster above: 20261029T180920Z-datasync-task-reads-never-settle-to-available-omit.md and 20261124T074558Z-datasync-task-read-back-diverges-updatetask-edits-dropped.md both concern successful (200) task read-back bodies, not refusal statuses, error codes or messages; the two stub issues (CancelTaskExecution, UpdateTaskExecution) concern unimplemented operations.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the booted emulator (emulator_up=true, score_pct=83.5, steps_total=194, steps_passed=162, steps_mismatched=32, divergence_count=14). Six verdict=mismatch clusters, none carrying stub_path or owned_by:

1) datasync-s3-enhanced-task-verify-mode-lifecycle#task#10, CreateTask, expected 400 / actual 200 — Cause 1:
   status: expected 400, got 200
   $.__type: missing (expected 'InvalidRequestException')
   $.errorCode: missing (expected 'InvalidParameter')
   $.datasyncErrorCode: missing (expected 'InvalidParameter')
   $.message: missing (expected "Invalid parameter: With TaskMode ENHANCED, DataSync can't verify that both locations are fully synchronized. Specify a different task verification option. We recommend verifying only what DataSync transfers..")
   divergence_key: service=datasync|CreateTask|status=400->200|keys=$.__type,$.datasyncErrorCode,$.errorCode,$.message,status

2) datasync-s3-enhanced-task-verify-mode-lifecycle#teardown#16, DeleteLocation, expected 200 / actual 400 (cluster also covers teardown#17) — Cause 2:
   status: expected 200, got 400
   divergence_key: service=datasync|DeleteLocation|status=200->400|keys=status

3) datasync-task-execution-refusals#task#14, ListTaskExecutions, expected 200 / actual 400 — Cause 3:
   status: expected 200, got 400
   $.TaskExecutions: missing (expected [], got None)
   divergence_key: service=datasync|ListTaskExecutions|status=200->400|keys=$.TaskExecutions,status

4) datasync-task-execution-refusals#task#8, StartTaskExecution, expected 400 / actual 400 — Cause 4:
   $.errorCode: value_mismatch (expected 'InvalidSyncOption', got 'InvalidParameter')
   $.datasyncErrorCode: value_mismatch (expected 'InvalidSyncOption', got 'InvalidParameter')
   ($.message matched: "Invalid SyncOption value. Option: ...,... , Value: ...,... .")
   divergence_key: service=datasync|StartTaskExecution|status=400->400|keys=$.datasyncErrorCode,$.errorCode

5) datasync-task-execution-refusals#task#11, DescribeTaskExecution, expected 400 / actual 400 — Cause 5:
   $.errorCode: missing (expected 'SyncTaskNotFound', got None)
   $.datasyncErrorCode: missing (expected 'SyncTaskNotFound', got None)
   $.message: value_mismatch (expected 'Task execution exec-0f0e0d0c0b0a09080 is not found.', got 'Task execution arn:aws:datasync:us-west-2:000000000000:task/task-00000000000000001/execution/exec-0f0e0d0c0b0a09080 is not found.') — the exec-... id is the request's value filling the template; the divergence is that the ARN is interpolated where the bare id belongs
   divergence_key: service=datasync|DescribeTaskExecution|status=400->400|keys=$.datasyncErrorCode,$.errorCode,$.message

6) datasync-azure-blob-location-update#task#6, UpdateLocationAzureBlob, expected 400 / actual 400 — Cause 6:
   $.message: value_mismatch
     expected "2 validation errors detected: Value at 'sasConfiguration.token' failed to satisfy constraint: Member must satisfy regular expression pattern: ^.+$; Value at 'sasConfiguration.token' failed to satisfy constraint: Member must have length greater than or equal to 1"
     got      "2 validation errors detected: Value at 'sasConfiguration.token' failed to satisfy constraint: Member must have length greater than or equal to 1; Value at 'sasConfiguration.token' failed to satisfy constraint: Member must satisfy regular expression pattern: ^.+$"
   divergence_key: service=datasync|UpdateLocationAzureBlob|status=400->400|keys=$.message

Code read from this checkout: src/ops/create_task.rs:250-283 (validation chain: same-location, conflicting_options, capacity — no TaskMode/VerifyMode rule) and :285-311 (task stored); src/ops/delete_location.rs:156-160 over src/state.rs:1274-1280 (remove_location's not_found and in_use refusals); src/ops/list_task_executions.rs:176-183 (TaskArn resolved, not filtered); src/ops/start_task_execution.rs:257-267 (INVALID_PARAMETER_CODE on the conflicting_options refusal); src/ops/describe_task_execution.rs:300-312 (inline not-found with None codes and the full ARN in the message); src/state.rs:1476-1490 (SYNC_SET_NOT_FOUND_CODE and task_not_found, the wording pattern Cause 5 should follow); src/state.rs:1792-1884 (OPTION_CONFLICTS / conflicting_options). Model facts from smithy_query on services/service-com-amazonaws-datasync-fmrsservice/smithy-model/com-amazonaws-datasync-fmrsservice.json.

## Steps to Reproduce
Boot the emulator from this checkout and replay the simparity-wire-aws-v1 datasync fixtures.

Cause 1: create two S3 locations, then CreateTask with TaskMode=ENHANCED and Options.VerifyMode=POINT_IN_TIME_CONSISTENT. Observe HTTP 200 and a TaskArn instead of 400 InvalidRequestException/InvalidParameter with the fixed "Invalid parameter: With TaskMode ENHANCED, ..." message. Replay: datasync-s3-enhanced-task-verify-mode-lifecycle#task#10

Cause 2: in the same fixture, delete the task and then DeleteLocation each of the two locations at teardown. Observe HTTP 400 instead of 200 (the location is still referenced by the task Cause 1 let through, and the emulator's in-use rule refuses it). Replay: datasync-s3-enhanced-task-verify-mode-lifecycle#teardown#16 and teardown#17

Cause 3: call ListTaskExecutions with a well-formed TaskArn the account holds no task under. Observe HTTP 400 task-not-found instead of 200 with TaskExecutions: []. Replay: datasync-task-execution-refusals#task#14

Cause 4: StartTaskExecution with OverrideOptions making the effective options contradictory (e.g. TransferMode=ALL with OverwriteMode=NEVER). Observe the correct message but errorCode/datasyncErrorCode 'InvalidParameter' instead of 'InvalidSyncOption'. Replay: datasync-task-execution-refusals#task#8

Cause 5: DescribeTaskExecution with a well-formed TaskExecutionArn naming no execution. Observe no errorCode/datasyncErrorCode members at all and the full ARN interpolated into the message instead of the bare exec-<id>. Replay: datasync-task-execution-refusals#task#11

Cause 6: UpdateLocationAzureBlob with SasConfiguration.Token = "" (breaking both its pattern and its minimum length). Observe the two violation clauses emitted length-first instead of pattern-first. Replay: datasync-azure-blob-location-update#task#6
