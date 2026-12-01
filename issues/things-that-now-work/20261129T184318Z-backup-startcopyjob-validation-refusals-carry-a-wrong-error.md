Issue-Source: trace-sweep-divergence
Issue-Trace: backup-copy-job-missing-parameters
Issue-Step: task#5
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: backup-copy-job-missing-parameters backup-start-copy-job-parameter-validation
Issue-Shape-Id: com.amazonaws.backup#CryoControllerUserManager
Issue-Key: backup|StartCopyJob|4xx->4xx|$.Code
Issue-Key: backup|StartCopyJob|4xx->4xx|$.Message
Issue-Key: backup|StartCopyJob|4xx->4xx|$headers.x-amzn-errortype
Issue-Commit: bdb8cfe2dda05c4497ad9fc609bac39510ac5866

# backup StartCopyJob validation refusals carry a wrong error payload: Code omitted, and the null RecoveryPointArn refusal is mis-coded and re-worded

> _Note: this issue was identified against the code base at commit `bdb8cfe2dda05c4497ad9fc609bac39510ac5866`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StartCopyJob

## Description
This issue bundles 2 net-new causes, both in backup StartCopyJob's parameter-validation refusal path. Both are about the refusal BODY: the HTTP status (400) is already correct in each, but the modelled error payload the emulator serializes does not match what AWS Backup returns. No open issue covers either cause (the only StartCopyJob-adjacent open items are unrelated: 20261126T005208Z-backup-listbackupplanversions..., 20261125T125732Z-backup-listreportplans...).

Cause 1 of 2 — the 400 refusal body omits the `Code` member entirely.
AWS: Smithy: StartCopyJob (PUT /copy-jobs) models MissingParameterValueException, InvalidParameterValueException, InvalidRequestException, LimitExceededException and ResourceNotFoundException, all client errors with httpError 400. Each of those error structures declares the members Code, Message, Type and Context (Smithy: com.amazonaws.backup#MissingParameterValueException / #InvalidParameterValueException members Code/Message/Type/Context). AWS Backup populates `Code` with its internal ERROR_<nnnn> token for the specific validation failure; the recording for this step shows `Code` = "ERROR_4002" alongside the 400. The `Code` value is the fixed, per-error-class token (ERROR_4002 for this missing-parameter class of refusal) — it is not a per-run value, unlike request ids or timestamps.
Emulator: answers 400 as expected, but the JSON body has no `Code` member at all ($.Code: missing — expected 'ERROR_4002', got None). The same shape of omission is observed in two separate fixtures (cluster affects backup-copy-job-missing-parameters#task#5 and backup-start-copy-job-parameter-validation#task#5), so the whole refusal path omits Code rather than one branch.
Why: clients and tooling that branch on the Backup-specific `Code` token (retry/classification logic, report tooling, and the AWS console's error surfacing) see a null code and cannot distinguish a missing-parameter refusal from any other 400. Anything asserting on the documented error payload shape sees an incomplete structure.
Fix: StartCopyJob's validation/error construction and the backup error serializer — every modelled backup exception must emit its Code token (as well as Message) in the serialized body, not Message alone.
Traces: backup-copy-job-missing-parameters#task#5 (representative), backup-start-copy-job-parameter-validation#task#5.

Cause 2 of 2 — a null/absent RecoveryPointArn is refused with the wrong error class, Code and message.
AWS: Smithy: StartCopyJob.RecoveryPointArn is `required` (target ARN), and the operation models MissingParameterValueException ("Indicates that a required parameter is missing", 400) distinctly from InvalidParameterValueException ("Indicates that something is wrong with a parameter's value", 400). For a request whose RecoveryPointArn is null, the recorded response is 400 with $.Code = "ERROR_4603" and $.Message = "Recovery Point ARN is null" — i.e. the missing-parameter class, not the invalid-value class. Message anatomy: the whole string "Recovery Point ARN is null" is fixed text for this error class, naming the modelled member in AWS's prose form ("Recovery Point ARN"); it interpolates nothing from the request or from state. The Code "ERROR_4603" is likewise the fixed token for this class.
Emulator: answers 400 but with $.Code = "ERROR_3603", $.Message = "Invalid recovery point ARN" and header x-amzn-errortype = "InvalidParameterValueException". So it classifies an absent required member as a bad VALUE rather than a MISSING parameter, emits a different Code token, and re-words the message.
Why: an SDK client gets InvalidParameterValueException raised where AWS raises the missing-parameter error, so catch-by-exception-type handling never fires; code switching on the ERROR_<nnnn> token sees ERROR_3603 instead of ERROR_4603; and any message assertion or user-facing surfacing shows different text than AWS produces. Hypothesis: the handler runs its ARN-format validator before (or instead of) the required-presence check, so absence falls through to the format branch.
Fix: StartCopyJob's input validation — check required-member presence first and raise the missing-parameter error (with Code ERROR_4603 and AWS's "Recovery Point ARN is null" text) before any ARN format validation; the format branch keeps its own invalid-value error.
Traces: backup-start-copy-job-parameter-validation#task#6.

## Evidence
Replay of trace set simparity-wire-aws-v1 (103 fixtures, 640 steps, score 88.8%).

Cause 1 — cluster service=backup|StartCopyJob|status=400->400|keys=$.Code
  fixture backup-copy-job-missing-parameters, step task#5
  expected_status 400, actual_status 400
  detail: $.Code: missing (expected 'ERROR_4002', got None)
  also affected: backup-start-copy-job-parameter-validation#task#5
  owned_by: (none), stub_path: (none)

Cause 2 — cluster service=backup|StartCopyJob|status=400->400|keys=$.Code,$.Message,$headers.x-amzn-errortype
  fixture backup-start-copy-job-parameter-validation, step task#6
  expected_status 400, actual_status 400
  detail:
    $.Code: value_mismatch (expected 'ERROR_4603', got 'ERROR_3603')
    $.Message: value_mismatch (expected 'Recovery Point ARN is null', got 'Invalid recovery point ARN')
    $headers.x-amzn-errortype: shape_mismatch (expected '<shaped-not-asserted>', got 'InvalidParameterValueException')
  owned_by: (none), stub_path: (none)

Model evidence (smithy_query, services/service-com-amazonaws-backup-cryocontrollerusermanager/smithy-model/com-amazonaws-backup-cryocontrollerusermanager.json):
  StartCopyJob input: RecoveryPointArn (required, ARN), SourceBackupVaultName (required), DestinationBackupVaultArn (required), IamRoleArn (required); errors include MissingParameterValueException (400) and InvalidParameterValueException (400).
  MissingParameterValueException / InvalidParameterValueException members: Code, Message, Type, Context.

## Steps to Reproduce
1. git clone the repo and boot the emulator built from it.
2. Replay the wire corpus (trace set simparity-wire-aws-v1).
3. Cause 1: replay fixture backup-copy-job-missing-parameters step task#5 — a StartCopyJob (PUT /copy-jobs) request missing a required parameter. Observe HTTP 400 whose JSON body has no `Code` member; AWS's recorded body carries Code="ERROR_4002". Same omission at backup-start-copy-job-parameter-validation#task#5.
4. Cause 2: replay fixture backup-start-copy-job-parameter-validation step task#6 — a StartCopyJob request whose RecoveryPointArn is null. Observe HTTP 400 with Code="ERROR_3603", Message="Invalid recovery point ARN" and x-amzn-errortype=InvalidParameterValueException; AWS returns Code="ERROR_4603" with Message="Recovery Point ARN is null" (missing-parameter class).
5. Both steps must pass replay after the fix.

## Resolution

Both numbered causes are fixed and replay confirms them: backup-copy-job-missing-parameters
passes end to end, and the keys `$.Message` and `$headers.x-amzn-errortype` report `fixed`.

* Cause 1: the missing-value refusal for the source vault's name carries its token
  (`ERROR_4002`), and the condition's sentence is unchanged.
* Cause 2: a required member stated with nothing — left out, stated as JSON `null`, or stated
  with no characters — is refused with that member's own absence condition, so a copy start
  naming no recovery point is the missing-value class with `ERROR_4603` and "Recovery Point ARN
  is null" rather than the ARN-form condition.

One member of one step remains open and is NOT one of the causes above: in
backup-start-copy-job-parameter-validation#task#5 — a copy start whose source vault NAME is
outside the grammar the model declares for it — the sentence AWS states ("Backup vault name is
not valid") already matches and only `$.Code` differs. The token AWS numbers THAT condition
with is stated by nothing available here: the replay withholds it, and neither the model, the
operation's documentation nor any recorded answer this repository carries names it. A token no
AWS answer carries would mislead every client that keys its handling on `Code`, so that
refusal states its class and its sentence and carries no `Code`
(`crate::state::MESSAGE_COPY_VAULT_NAME_INVALID` says so, and
`tests/all/copy_job_start_refusals.rs` pins it as today's statement). It is unchanged by this
fix — that step diverged on `$.Code` before it too — and is worth re-filing from a report that
quotes the recorded token.
