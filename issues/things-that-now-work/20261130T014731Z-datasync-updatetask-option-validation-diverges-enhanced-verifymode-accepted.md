Issue-Source: trace-sweep-divergence
Issue-Trace: datasync-s3-enhanced-task-verify-mode-lifecycle
Issue-Step: task#8
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: datasync-s3-enhanced-task-verify-mode-lifecycle datasync-task-options-defaults-and-echo
Issue-Shape-Id: com.amazonaws.datasync#FmrsService
Issue-Key: datasync|UpdateTask|4xx->2xx|$
Issue-Key: datasync|UpdateTask|4xx->2xx|status
Issue-Key: datasync|UpdateTask|4xx->4xx|$.datasyncErrorCode
Issue-Key: datasync|UpdateTask|4xx->4xx|$.errorCode
Issue-Key: datasync|UpdateTask|4xx->4xx|$.message
Issue-Key: datasync|DescribeTask|2xx->2xx|$.Options.LogLevel
Issue-Commit: 01e02765037737956084d45f37c21e773998478e

# DataSync UpdateTask option validation diverges: ENHANCED VerifyMode accepted, wrong SyncOption error code and pair, stale LogLevel (3 causes)

> _Note: this issue was identified against the code base at commit `01e02765037737956084d45f37c21e773998478e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
UpdateTask

## Description
Three net-new root causes in DataSync's task-Options refusal surface, all reached through UpdateTask and the shared option-conflict table it uses. One combination AWS refuses is accepted (HTTP 200 instead of 400), one that IS refused is refused with the wrong error code and names the wrong pair of members in its message, and because a refused update is nevertheless applied the task afterwards reads back an Options member it never legally held. Model consulted: services/service-com-amazonaws-datasync-fmrsservice/smithy-model/com-amazonaws-datasync-fmrsservice.json — UpdateTask(input TaskArn required, Options) / CreateTask(TaskMode: TaskMode) / DescribeTask(output Options, TaskMode), errors [InternalException 500, InvalidRequestException 400 {message, errorCode, datasyncErrorCode}], enums TaskMode [BASIC, ENHANCED], VerifyMode [POINT_IN_TIME_CONSISTENT, ONLY_FILES_TRANSFERRED, NONE], LogLevel [OFF, BASIC, TRANSFER], TransferMode [CHANGED, ALL], PreserveDeletedFiles [PRESERVE, REMOVE], OverwriteMode [ALWAYS, NEVER], and the Options structure.

=== Cause 1 of 3: UpdateTask accepts VerifyMode=POINT_IN_TIME_CONSISTENT on an ENHANCED-mode task instead of refusing it ===
AWS: Options.VerifyMode's own documentation states that POINT_IN_TIME_CONSISTENT "is the default option for Basic mode tasks and isn't currently supported with Enhanced mode tasks", while ONLY_FILES_TRANSFERRED "is the default option for Enhanced mode tasks". Setting the effective VerifyMode of a task whose TaskMode is ENHANCED to POINT_IN_TIME_CONSISTENT is therefore refused: HTTP 400, InvalidRequestException, errorCode and datasyncErrorCode both "InvalidParameter", message (entirely fixed text for this error class, no request- or state-derived parts) "Invalid parameter: With TaskMode ENHANCED, DataSync can't verify that both locations are fully synchronized. Specify a different task verification option. We recommend verifying only what DataSync transfers.." — the trailing double period is AWS's wording. Nothing is stored: the task keeps the options it already held.
Emulator: the call returns HTTP 200 with an empty body and the unsupported VerifyMode is written to the task. The shared conflict table (services/service-com-amazonaws-datasync-fmrsservice/src/state.rs, const OPTION_CONFLICTS and fn conflicting_options) states only the TransferMode/OverwriteMode, TransferMode/PreserveDeletedFiles and Atime/Mtime dependencies; no entry couples TaskMode ENHANCED to VerifyMode, so UpdateTask's pre-write check (src/ops/update_task.rs, the conflicting_options call before `task.options = options`) finds nothing to refuse. CreateTask takes the same path and the same combination is accepted there too (that CreateTask cluster is owned by 20261129T030106Z-datasync-refusal-surface-diverges-wrong-statuses-wrong-error.md; this UpdateTask cluster is not covered by any open issue).
Why: a client that reconfigures an Enhanced-mode task with an unsupported verification option gets a success it would never get from AWS, so it believes point-in-time-consistent verification is in force for a task mode that cannot perform it, and the error-handling branch that would pick a supported VerifyMode is never exercised. The accepted write also corrupts the task's stored configuration (see Cause 3).
Fix: the shared option-dependency table and the refusal it produces in the service's state layer, exercised by the UpdateTask handler's pre-write validation (and by CreateTask's, which shares it): the TaskMode-ENHANCED/VerifyMode-POINT_IN_TIME_CONSISTENT dependency must be stated there and reported as InvalidRequestException with the "Invalid parameter: With TaskMode ENHANCED…" message and the InvalidParameter codes, before anything is stored.
Traces: datasync-s3-enhanced-task-verify-mode-lifecycle#task#8, datasync-task-options-defaults-and-echo#task#10.

=== Cause 2 of 3: the SyncOption refusal carries errorCode InvalidParameter and names the wrong conflicting member pair ===
AWS: a request whose effective Options name a contradictory pair is refused with HTTP 400 InvalidRequestException whose errorCode and datasyncErrorCode are both "InvalidSyncOption" — a distinct code from the InvalidParameter class used for single-member parameter faults — and whose message follows the template "Invalid SyncOption value. Option: <Member1>,<Member2>, Value: <Value1>,<Value2>.": the fixed text is "Invalid SyncOption value. Option: ", ", Value: " and the closing period, and the variable parts are the two Options member names and their two values, taken from the effective options of the request. For a request whose effective options set TransferMode=ALL together with PreserveDeletedFiles=REMOVE, AWS reports that pair — "If you set this parameter to REMOVE, you can't set TransferMode to ALL" (PreserveDeletedFiles documentation) — even when OverwriteMode=NEVER is also present. Hypothesis: the ALL/NEVER pair is either not refused by DataSync at all or is ranked below the documented TransferMode/PreserveDeletedFiles dependency; the recording only establishes which pair AWS names.
Emulator: the status is right (400) but both codes are wrong — "$.datasyncErrorCode: expected 'InvalidSyncOption', got 'InvalidParameter'", "$.errorCode: expected 'InvalidSyncOption', got 'InvalidParameter'" — because the handler stamps the single INVALID_PARAMETER_CODE constant on every option refusal, and the message names the wrong member pair, "Invalid SyncOption value. Option: TransferMode,OverwriteMode, Value: ALL,NEVER." instead of "Invalid SyncOption value. Option: TransferMode,PreserveDeletedFiles, Value: ALL,REMOVE.", because conflicting_options returns the FIRST entry of OPTION_CONFLICTS that matches and the TransferMode/OverwriteMode entry is listed first.
Why: clients branch on errorCode, not on message text; a contradictory-options refusal arriving as InvalidParameter is classified as a malformed single parameter, so retry/remediation logic keyed on InvalidSyncOption never fires. The mis-named pair then points the operator at an option they do not have to change, so the request is retried with the same contradiction.
Fix: the option-refusal construction in the service's state layer plus the error-code selection in the UpdateTask handler: the contradictory-pair refusal must carry the InvalidSyncOption code in both errorCode and datasyncErrorCode, and the conflict table must rank the documented TransferMode/PreserveDeletedFiles dependency ahead of (or in place of) the undocumented TransferMode/OverwriteMode pair so the message names the pair AWS names. The same wrong code reaches StartTaskExecution, whose cluster is owned by 20261129T030106Z-datasync-refusal-surface-diverges-wrong-statuses-wrong-error.md; that issue does not cover this UpdateTask cluster or the mis-named member pair.
Traces: datasync-task-options-defaults-and-echo#task#11.

=== Cause 3 of 3: after a refused UpdateTask the task reads back an Options.LogLevel it never legally held ===
AWS: DescribeTask echoes the Options actually in force for the task. Options.LogLevel is the enum [OFF, BASIC, TRANSFER]; OFF means "No logs are published" and is the value in force for a task that was never given a logging configuration. Because a refused UpdateTask stores nothing (the whole call is rejected before any member is applied), a DescribeTask following a refused update reports exactly the options the task held beforehand — LogLevel OFF in the recording.
Emulator: the following DescribeTask returns 200 with "$.Options.LogLevel: value_mismatch (expected 'OFF', got 'BASIC')" — the task now reports a logging level AWS never put into force. Hypothesis: this is the stored consequence of Cause 1 — the UpdateTask that AWS refused with the ENHANCED/VerifyMode message was accepted here (200), so the Options overlay it carried, LogLevel included, was committed to the task.
Why: a client reading the task back to confirm its configuration sees a transfer that publishes CloudWatch logs for a task AWS left with logging off, so the configuration the client believes is live is not the one the service accepted — and any later read-modify-write of Options propagates the phantom value.
Fix: validate-before-write in the UpdateTask handler (no member of a refused update may reach the stored task) together with the missing dependency from Cause 1; the DescribeTask Options serializer must echo the stored LogLevel, which then reads OFF again.
Traces: datasync-task-options-defaults-and-echo#task#12.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the booted emulator (emulator_up=true, 194 steps, 170 passed). Three verdict=mismatch clusters, none of them owned by an open issue and none blocked by a stub. Named values below (ARNs, task ids, the generated location/secret names) are the recordings' request and state values filling the message templates, not requirements.

Cause 1 — cluster service=datasync|UpdateTask|status=400->200|keys=$,status, representative datasync-s3-enhanced-task-verify-mode-lifecycle#task#8, also affecting datasync-task-options-defaults-and-echo#task#10:
  status: expected 400, got 200
  $: empty_body — expected {'__type': 'InvalidRequestException', 'datasyncErrorCode': 'InvalidParameter', 'errorCode': 'InvalidParameter', 'message': "Invalid parameter: With TaskMode ENHANCED, DataSync can't verify that both locations are fully synchronized. Specify a different task verification option. We recommend verifying only what DataSync transfers.."}, got {}
(The sibling cluster for CreateTask with the same expected body — datasync-s3-enhanced-task-verify-mode-lifecycle#task#10 — is already owned by 20261129T030106Z-datasync-refusal-surface-diverges-wrong-statuses-wrong-error.md and is not re-filed here.)

Cause 2 — cluster service=datasync|UpdateTask|status=400->400|keys=$.datasyncErrorCode,$.errorCode,$.message, datasync-task-options-defaults-and-echo#task#11:
  $.datasyncErrorCode: expected 'InvalidSyncOption', got 'InvalidParameter'
  $.errorCode: expected 'InvalidSyncOption', got 'InvalidParameter'
  $.message: expected 'Invalid SyncOption value. Option: TransferMode,PreserveDeletedFiles, Value: ALL,REMOVE.', got 'Invalid SyncOption value. Option: TransferMode,OverwriteMode, Value: ALL,NEVER.'

Cause 3 — cluster service=datasync|DescribeTask|status=200->200|keys=$.Options.LogLevel, datasync-task-options-defaults-and-echo#task#12:
  $.Options.LogLevel: expected 'OFF', got 'BASIC'
(Distinct from the Options members already filed under 20261029T180920Z-datasync-task-reads-never-settle-to-available-omit.md, whose Issue-Key list covers Options.VerifyMode/OverwriteMode/Atime/Mtime/Uid/Gid/PosixPermissions/ObjectTags/TaskQueueing/BytesPerSecond but not Options.LogLevel.)

Code the replay points at, for orientation only: services/service-com-amazonaws-datasync-fmrsservice/src/ops/update_task.rs lines 214-236 (overlay_options then conflicting_options, then the unconditional write) and services/service-com-amazonaws-datasync-fmrsservice/src/state.rs lines 1908-1982 (const OPTION_CONFLICTS — no TaskMode/VerifyMode entry, TransferMode/OverwriteMode listed first — and fn conflicting_options, whose caller stamps INVALID_PARAMETER_CODE on the result).

Model references: VerifyMode enum [POINT_IN_TIME_CONSISTENT, ONLY_FILES_TRANSFERRED, NONE] with POINT_IN_TIME_CONSISTENT documented as unsupported for Enhanced mode tasks; TaskMode enum [BASIC, ENHANCED]; LogLevel enum [OFF, BASIC, TRANSFER] with OFF = "No logs are published"; PreserveDeletedFiles documentation "If you set this parameter to REMOVE, you can't set TransferMode to ALL"; InvalidRequestException (client, HTTP 400) members {message, errorCode, datasyncErrorCode}.

## Steps to Reproduce
Boot the emulator from this checkout and replay the simparity-wire-aws-v1 datasync fixtures.

Cause 1: CreateTask with TaskMode=ENHANCED between two S3 locations, then UpdateTask that task with Options{VerifyMode: POINT_IN_TIME_CONSISTENT}. Observe HTTP 200 with an empty body instead of HTTP 400 InvalidRequestException / errorCode=datasyncErrorCode=InvalidParameter / message "Invalid parameter: With TaskMode ENHANCED, DataSync can't verify that both locations are fully synchronized. Specify a different task verification option. We recommend verifying only what DataSync transfers..". Replay: datasync-s3-enhanced-task-verify-mode-lifecycle#task#8 (also datasync-task-options-defaults-and-echo#task#10).

Cause 2: UpdateTask a task with Options whose effective values are TransferMode=ALL, PreserveDeletedFiles=REMOVE and OverwriteMode=NEVER. The status is 400 as expected; observe errorCode/datasyncErrorCode 'InvalidParameter' instead of 'InvalidSyncOption', and a message naming Option: TransferMode,OverwriteMode / Value: ALL,NEVER instead of Option: TransferMode,PreserveDeletedFiles / Value: ALL,REMOVE. Replay: datasync-task-options-defaults-and-echo#task#11.

Cause 3: after the UpdateTask of Cause 1 (the one AWS refuses) carrying Options{LogLevel: BASIC}, call DescribeTask on the same TaskArn. Observe $.Options.LogLevel = 'BASIC' where the task's in-force value is 'OFF', i.e. members of a refused update were committed. Replay: datasync-task-options-defaults-and-echo#task#12.
