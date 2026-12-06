Issue-Source: trace-sweep-divergence
Issue-Trace: backup-start-copy-job-parameter-validation
Issue-Step: task#5
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: backup-start-copy-job-parameter-validation
Issue-Shape-Id: com.amazonaws.backup#CryoControllerUserManager
Issue-Key: backup|StartCopyJob|4xx->4xx|$.Code
Issue-Commit: d4a4def73a1e1d0f77776bf98f018b494cd19be5

# StartCopyJob parameter-value refusal omits the exception's Code member

> _Note: this issue was identified against the code base at commit `d4a4def73a1e1d0f77776bf98f018b494cd19be5`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StartCopyJob

## Description
Cause 1 of 1: StartCopyJob refuses an invalid/absent parameter with HTTP 400 and the right error shape, but serializes the exception body WITHOUT its `Code` member, so the refusal carries only `Message`.

AWS: every client-input error of AWS Backup is modelled with the members {Code, Message, Type, Context} — Smithy: com.amazonaws.backup#InvalidParameterValueException members Code/Message/Type/Context (same for MissingParameterValueException and InvalidRequestException), all client errors, httpError 400; StartCopyJob (PUT /copy-jobs) declares InvalidParameterValueException, InvalidRequestException, LimitExceededException, MissingParameterValueException, ResourceNotFoundException. AWS Backup fills those members PER CONDITION: `Code` is the service's token for the condition that refused the call (a fixed `ERROR_<n>` token, not a per-request value), `Message` is that condition's fixed sentence, and `Context` carries the ARN/member the condition was decided on. Recorded behavior for this step: HTTP 400 with `Code` = "ERROR_3001" alongside the `Message` the emulator already produces (the message matched, so only the token is at issue). The token is fixed text for the condition, not a per-run value; nothing in the step's recorded body varies per environment.

Emulator: the same step answers HTTP 400 with the same error shape and the same `Message`, but `$.Code` is absent (replay detail: "$.Code: missing (expected 'ERROR_3001', got None)"). The two refusal builders for this operation that deliberately leave `code: None` are `crate::state::copy_job_start::copy_role_arn_invalid()` ("Provided IamRoleArn is invalid.", also the answer for an ABSENT IamRoleArn, which this operation answers in the parameter-value class) and `crate::state::copy_job_start::rejected_copy_vault_name()` ("Backup vault name is not valid"); both carry a doc comment asserting the condition has no observed token. Hypothesis: the diverging step is the IamRoleArn condition, since `refused_at_the_boundary` answers an absent `iamRoleArn` with `copy_role_arn_invalid()` and that is the fifth condition it decides; the recording shows the assertion that neither condition has an observed token is wrong for the one that this step exercises, and `ERROR_3001` is the token it must carry. Every sibling condition of this call already carries one (ERROR_4603, ERROR_4002, ERROR_41005, ERROR_3603, ERROR_2307, ERROR_3017, ERROR_3011), so this is the odd one out.

Why: clients key their handling on AWS Backup's `Code` token rather than on the prose `Message` — retry/branch logic, CloudFormation/CDK error mapping and operator runbooks all read `Code`. A refusal with `Code` unset deserializes to a null code, so code-keyed branches fall through to a generic failure path and a caller cannot tell which input to fix; the exception also violates the modelled contract that the condition's token is reported in `Code` and the member/resource in `Context`.

Fix: the operation's refusal construction in the backup service state — the copy-start refusal builders in `crate::state::copy_job_start` that return an `InvalidParameterValueException` with `code` unset must set the condition's own token (`ERROR_3001` for the condition this step exercises), declared as a `pub const ERROR_CODE_*` next to its `MESSAGE_*` the way every other condition in that module is. No change to the status, the error shape or the message is needed.

Traces: backup-start-copy-job-parameter-validation#task#5 (the only diverging step of that fixture; affected_count 1).

## Evidence
Fixture backup-start-copy-job-parameter-validation, step task#5, operation StartCopyJob (service backup).
verdict: mismatch; expected_status 400, actual_status 400 — the status and the error shape agree.
Body diff reported by replay: "$.Code: missing (expected 'ERROR_3001', got None)"; divergence_key "service=backup|StartCopyJob|status=400->400|keys=$.Code".
Expected: 400 with the exception body carrying Code="ERROR_3001" plus the condition's fixed Message (the Message matched and is not part of this divergence).
Actual: 400 with the same Message and no Code member at all.
Model: smithy_query(query="shape", shape="InvalidParameterValueException", model_path="services/service-com-amazonaws-backup-cryocontrollerusermanager/smithy-model/com-amazonaws-backup-cryocontrollerusermanager.json") -> members {Code, Message, Type, Context}; smithy_query(query="operation", operation="StartCopyJob") -> PUT /copy-jobs, errors InvalidParameterValueException/InvalidRequestException/LimitExceededException/MissingParameterValueException/ResourceNotFoundException (all 400 client errors).
Code: services/service-com-amazonaws-backup-cryocontrollerusermanager/src/state/copy_job_start.rs lines 79-87 (rejected_copy_vault_name, no `code`) and lines 213-222 (copy_role_arn_invalid, no `code`, doc: "No Code: this condition has no observed token"); services/service-com-amazonaws-backup-cryocontrollerusermanager/src/ops/start_copy_job.rs lines 217-252 (refused_at_the_boundary; absent iamRoleArn -> parameter_value_refusal(copy_role_arn_invalid())). Sibling conditions in the same module DO set a token (lines 50, 66, 120, 130, 190).
No open issue covers this: the open backup issues concern GetBackupPlan not-found (20261102T110405Z), backup CloudFormation/EventBridge gaps and unimplemented-stub scaffolds (CreateLegalHold, CreateTieringConfiguration, TagResource, UpdateReportPlan), none of them StartCopyJob refusal bodies.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the wire corpus (replay_wire_corpus).
2. Replay fixture `backup-start-copy-job-parameter-validation` and stop at step `task#5`: a StartCopyJob (PUT /copy-jobs) whose parameter-value condition the service refuses with HTTP 400.
3. Read the response body: it carries the expected Message but no `Code` member.
4. Expected (recorded AWS answer): HTTP 400 with `Code` = "ERROR_3001" for that condition alongside the same Message. Actual: `Code` absent.

## Resolution

Fixed, and replay confirms it: the fixture passes end to end and the key
`backup|StartCopyJob|4xx->4xx|$.Code` reports `fixed`.

The condition the diverging step exercises is the one the previous fix left open: a copy start
whose `SourceBackupVaultName` is outside the grammar the model declares for a vault name
(`^[a-zA-Z0-9\-\_]{2,50}$`), whose sentence ("Backup vault name is not valid") already matched.
That condition now carries the token the recording names for it (`ERROR_3001`), declared as a
`pub const ERROR_CODE_*` beside its `MESSAGE_*` the way every other condition of that module
declares its own, so the refusal reports its class, its token, its fixed sentence and no
`Context`. Nothing else about the answer changed.

The sibling condition for a role ARN that is not one ("Provided IamRoleArn is invalid.") is
unchanged and still states no `Code`: no recorded answer, the model nor the operation's
documentation names the token AWS numbers it with, and a token no AWS answer carries would
mislead a client keying on `Code`. The day a recording names it, that builder gains it the same
way.
