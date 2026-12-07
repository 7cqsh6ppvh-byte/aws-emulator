Issue-Source: trace-sweep-divergence
Issue-Trace: datasync-task-options-defaults-and-echo
Issue-Step: task#10
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: datasync-task-options-defaults-and-echo
Issue-Shape-Id: com.amazonaws.datasync#FmrsService
Issue-Key: datasync|UpdateTask|4xx->4xx|$.datasyncErrorCode
Issue-Key: datasync|UpdateTask|4xx->4xx|$.errorCode
Issue-Commit: 09ee92d01ac08c27a5adb1a20d183298bd0c94b1

# DataSync UpdateTask rejects LogLevel without a log group under the generic InvalidParameter error code instead of LogLevelSetWithNoLogGroup

> _Note: this issue was identified against the code base at commit `09ee92d01ac08c27a5adb1a20d183298bd0c94b1`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
UpdateTask

## Description
One root cause: the DataSync validation error returned when a task's Options.LogLevel requests logging while the task has no CloudWatch log group carries the wrong error code. HTTP status (400) and the error message both match; only the machine-readable error-code members diverge.

Cause 1 of 1: UpdateTask's log-level-without-log-group refusal reports errorCode/datasyncErrorCode 'InvalidParameter' instead of 'LogLevelSetWithNoLogGroup'.

AWS: UpdateTask (Smithy: services/service-com-amazonaws-datasync-fmrsservice/smithy-model/com-amazonaws-datasync-fmrsservice.json) takes Options (shape Options, member LogLevel: enum LogLevel [BASIC, TRANSFER, OFF], documented as 'Specifies the type of logs that DataSync publishes to a Amazon CloudWatch Logs log group. To specify the log group, see CloudWatchLogGroupArn') and CloudWatchLogGroupArn (LogGroupArn, @length max 562, pattern ^arn:...:logs:...:log-group:...). Its only modeled client error is InvalidRequestException (errorKind client, HTTP 400), whose members are message, errorCode and datasyncErrorCode. DataSync's InvalidRequestException does not carry one blanket code: the errorCode/datasyncErrorCode pair names the SPECIFIC validation rule that was broken, and for 'LogLevel asks for logging but the task has no CloudWatchLogGroupArn' that code is LogLevelSetWithNoLogGroup. The error-code members are the per-rule discriminator; the fixed text of the message states the rule and its variable parts are the member names and the task's own identifiers. The recorded response carries status 400 with errorCode = datasyncErrorCode = 'LogLevelSetWithNoLogGroup' and a message the emulator already reproduces byte-for-byte (the message is NOT part of this divergence).

Emulator: for the same request the emulator answers 400 with errorCode 'InvalidParameter' and datasyncErrorCode 'InvalidParameter' — the generic code it uses for any rejected parameter — while the message is correct. Replay detail: "$.datasyncErrorCode: value_mismatch (expected 'LogLevelSetWithNoLogGroup', got 'InvalidParameter')" and "$.errorCode: value_mismatch (expected 'LogLevelSetWithNoLogGroup', got 'InvalidParameter')". The handler raises a single catch-all InvalidRequestException variant rather than the rule-specific one.

Why: clients branch on the error code, not on prose. errorCode/datasyncErrorCode are the only machine-readable discriminators InvalidRequestException offers, so SDK consumers, retry/remediation wrappers and IaC providers key their handling off them — a provider that sees LogLevelSetWithNoLogGroup can automatically create or attach a log group and retry, whereas 'InvalidParameter' is indistinguishable from an unparseable ARN, a bad name or any other rejected member. Against the emulator all rule-specific handling collapses into one bucket, so remediation paths never fire and tests that assert the documented code fail even though the operation was correctly refused.

Fix: the UpdateTask handler's Options/CloudWatchLogGroupArn cross-member validation (and the error construction it shares with CreateTask) must populate InvalidRequestException's errorCode and datasyncErrorCode with the rule-specific code — LogLevelSetWithNoLogGroup for a LogLevel of BASIC/TRANSFER with no log group on the task — instead of the generic InvalidParameter code; both members must carry the same value, as the recording shows.

Traces: datasync-task-options-defaults-and-echo#task#10 (UpdateTask, expected 400 / actual 400, keys $.errorCode and $.datasyncErrorCode).

Related open issues, neither of which covers this: 20261029T180920Z-datasync-task-reads-never-settle-to-available-omit.md concerns task Status settlement, omitted list members, Options defaults and UpdateTask's edits not persisting on the 200 path — not the error code of a refusal; 20261203T094312Z-datasync-azure-blob-location-update-surface-diverges-managed.md concerns the Azure Blob location surface.

## Evidence
Replay of simparity-wire-aws-v1 against the booted emulator (emulator_up=true, 194 steps, 186 passed). One verdict=mismatch cluster, not owned by any open issue:

fixture datasync-task-options-defaults-and-echo, step task#10, operation UpdateTask, service datasync
  expected_status 400, actual_status 400 (status agrees)
  $.errorCode:          expected 'LogLevelSetWithNoLogGroup', got 'InvalidParameter'
  $.datasyncErrorCode:  expected 'LogLevelSetWithNoLogGroup', got 'InvalidParameter'
  $.message:            matched — the emulator's wording for this error class is already correct and is not in dispute
  divergence_key: service=datasync|UpdateTask|status=400->400|keys=$.datasyncErrorCode,$.errorCode
  affected_count: 1

Model references: UpdateTask input {TaskArn (required), Options, Excludes, Schedule, Name, CloudWatchLogGroupArn, Includes, ManifestConfig, TaskReportConfig}; errors InvalidRequestException (client, 400) and InternalException (server, 500); InvalidRequestException members {message, errorCode, datasyncErrorCode}; Options.LogLevel targets enum LogLevel and its documentation ties the setting to CloudWatchLogGroupArn. The requirement is the CODE value for this rule, not any task ARN, name or log-group ARN from the recording — those are per-run values filling the request.

## Steps to Reproduce
Boot the emulator from this checkout and replay the simparity-wire-aws-v1 datasync fixtures.

Cause 1: create two S3 locations and a task with no CloudWatchLogGroupArn, then call UpdateTask on it with Options.LogLevel set to a logging level (BASIC or TRANSFER) and no CloudWatchLogGroupArn on the task. The call is correctly refused with HTTP 400 and the right message, but the JSON body reports errorCode='InvalidParameter' and datasyncErrorCode='InvalidParameter' where DataSync reports 'LogLevelSetWithNoLogGroup' in both members. Replay: datasync-task-options-defaults-and-echo#task#10
