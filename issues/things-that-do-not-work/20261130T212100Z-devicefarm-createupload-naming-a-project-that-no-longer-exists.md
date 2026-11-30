Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: devicefarm.deleted-project-refuses-new-uploads-but-keeps-existing-ones
Issue-Shape-Id: com.amazonaws.devicefarm#DeviceFarm_20150623
Issue-Key: devicefarm.deleted-project-refuses-new-uploads-but-keeps-existing-ones|run#20|AssertionError|assert got == ("ArgumentException", f"Invalid Project arn: {project_arn}."), (
Issue-Commit: 9b44e77f8255e073cc5e5f10f4a36b3367bae05e

# CreateUpload naming a project that no longer exists is refused as NotFoundException instead of ArgumentException "Invalid Project arn: <arn>."

> _Note: this issue was identified against the code base at commit `9b44e77f8255e073cc5e5f10f4a36b3367bae05e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateUpload

## Description
This bundle has 1 cause.

Cause 1 of 1: CreateUpload whose `projectArn` is a well-formed project ARN that resolves to no project (for example a project that was deleted) is refused with the wrong error class and the wrong message. Failing check: devicefarm.deleted-project-refuses-new-uploads-but-keeps-existing-ones.

AWS: Smithy (services/service-com-amazonaws-devicefarm-devicefarm-20150623/smithy-model/com-amazonaws-devicefarm-devicefarm-20150623.json) models CreateUpload with errors ArgumentException ("An invalid argument was specified.", client, HTTP 400), LimitExceededException, NotFoundException ("The specified entity was not found.", client, HTTP 400) and ServiceAccountException; CreateUploadInput$projectArn targets AmazonResourceName (@length 32..1011, @pattern ^arn:aws:devicefarm:.+$) and is required. The model does not say which of the two client errors covers an unresolvable project, so WHICH class AWS picks here is recorded behavior only: the recorded AWS response to CreateUpload against a deleted project is HTTP 400 with error code `ArgumentException` and message `Invalid Project arn: <projectArn>.` — Device Farm treats a project ARN that names no live project as a bad ARGUMENT on this operation, not as a missing entity. In that message the fixed text is `Invalid Project arn: ` and the trailing `.`; the only variable part is the ARN, echoed verbatim from the request's own `projectArn` member (never re-derived or normalised). The same recording confirms the contrasting wording AWS uses elsewhere for the same project: GetProject on the deleted project answers NotFoundException with `No project was found for arn <arn>` (no trailing period) — that message the emulator already gets right, which is why this is specifically a CreateUpload classification defect and not a service-wide message defect.

Emulator: CreateUpload answers error code `NotFoundException` with message `No project was found for arn <projectArn>` (observed: `('NotFoundException', 'No project was found for arn arn:aws:devicefarm:us-west-2:000000000000:project:0000000000000001-emulated')`; the region, account and resource-id in that string are per-environment values and are not part of the finding). HTTP status is 400 in both cases, so only the error code and the message body diverge. In the handler the project-existence probe reuses the project-absence wording of the READ path instead of this operation's bad-argument refusal: the ARN-form check refuses with ArgumentException via state::invalid_arn_message, but the store lookup that follows refuses with NotFoundException via state::project_not_found_message.

Why: a client that distinguishes Device Farm's two client-error classes — retry/propagate logic, CLI/SDK error handlers, IaC drift handling, and any test that pins the refusal of an upload into a dead project — catches the wrong branch. Code `ArgumentException` means "fix the argument you sent"; `NotFoundException` means "the entity is gone, re-resolve it". Against the emulator a caller is told to re-resolve a project it cannot resolve, and any error-string assertion on `Invalid Project arn: ...` never matches. The rest of the check's contract already holds (the pre-existing upload survives its project's deletion, is still readable and still listed, and the refused CreateUpload leaves no upload behind), so this single misclassification is the whole divergence.

Fix: the CreateUpload handler's project-resolution refusal — the store-lookup branch in the operation handler, which must raise this operation's ArgumentException with a CreateUpload-specific `Invalid Project arn: <arn>.` message rather than reusing the shared project-not-found wording used by the project READ operations. The shared not-found helper itself is correct for GetProject and must not be changed; only CreateUpload's branch (and its message source) belongs in the fix. See Traces for file/line citations.

Traces: failing check devicefarm.deleted-project-refuses-new-uploads-but-keeps-existing-ones (assertion at check_devicefarm_deleted_project_refuses_new_uploads_but_keeps_existing_ones.py line 108). Code: services/service-com-amazonaws-devicefarm-devicefarm-20150623/src/ops/create_upload.rs lines 196-201 (the `!store.projects.contains_key(..)` branch returning NotFoundException with state::project_not_found_message) versus lines 176-181 (the ARN-form branch that already returns ArgumentException with state::invalid_arn_message); services/service-com-amazonaws-devicefarm-devicefarm-20150623/src/state.rs lines 665-667 (invalid_arn_message, which words a bad ARN as `Invalid arn <arn>` and so does not produce this operation's `Invalid Project arn: <arn>.` text either) and lines 675-677 (project_not_found_message).

No open issue covers this cause. The two open devicefarm-related issues are unrelated: 20261128T013053Z-devicefarm-device-farm-project-response-members-carry-emulator-shaped.md covers the SHAPE of Project$arn and the precision of Project$created on 200 responses, and 20261109T130344Z-cloudformation-devicefarm-no-aws-devicefarm-resource-type-is.md covers CloudFormation resource-type registration.

## Evidence
Behavioral replay of simparity-behavioral-aws-v1 against the emulator built from this checkout: 4/9 checks passed (44.4%); devicefarm 4/5 (80%), 1 failed; cloudformation__devicefarm 0/4, all four marked OWNED by 20261109T130344Z-cloudformation-devicefarm-no-aws-devicefarm-resource-type-is.md and skipped. bootstrap_signal false (the emulator served the devicefarm calls).

Failing check: [mismatch] devicefarm.deleted-project-refuses-new-uploads-but-keeps-existing-ones

  File "check_devicefarm_deleted_project_refuses_new_uploads_but_keeps_existing_ones.py", line 108, in run
    assert got == ("ArgumentException", f"Invalid Project arn: {project_arn}."), (
  AssertionError: CreateUpload naming the deleted project answered
    ('NotFoundException', 'No project was found for arn arn:aws:devicefarm:us-west-2:000000000000:project:0000000000000001-emulated')

  expected (code, message): ('ArgumentException', 'Invalid Project arn: <projectArn>.')
  actual   (code, message): ('NotFoundException', 'No project was found for arn <projectArn>')
  HTTP status: 400 in both cases (ArgumentException and NotFoundException are both @error client with httpError 400 in the model), so the status does not diverge — the error code and the message do.

Message anatomy of the requirement: fixed text `Invalid Project arn: ` + the request's own `projectArn` value + `.`. Variable part = the ARN echoed from the request. NOT part of the requirement: the region `us-west-2`, the account `000000000000`, or the resource id `0000000000000001-emulated` in the quoted string — those are per-environment/per-run values (the emulator-shaped resource id itself is already filed separately as 20261128T013053Z-devicefarm-device-farm-project-response-members-carry-emulator-shaped.md and is not re-filed here).

Prior assertions in the same check all passed against the emulator, which bounds the defect to this one refusal: CreateUpload + PUT of EXTERNAL_DATA content settled SUCCEEDED; ListUploads listed the upload on the live project; after DeleteProject, GetProject correctly answered ('NotFoundException', 'No project was found for arn <arn>'); the upload read back as (SUCCEEDED, <name>, EXTERNAL_DATA) and was still listed. The run failed only on the subsequent CreateUpload refusal classification.

Source confirming it is a handler classification choice rather than a replay artifact: services/service-com-amazonaws-devicefarm-devicefarm-20150623/src/ops/create_upload.rs:196-201 returns CreateUploadErrorModeled::NotFoundException(state::project_not_found_message(..)) for a project the store does not hold, while :176-181 shows the handler's ArgumentException channel is already wired for ARN refusals.

## Steps to Reproduce
1. git clone the repo and build/boot the emulator from this checkout.
2. Replay the behavioral suite (run_behavioral_suite) and look at check devicefarm.deleted-project-refuses-new-uploads-but-keeps-existing-ones, or reproduce it directly with a devicefarm client pointed at the emulator:
   a. CreateProject(name=<unique name>) -> note project.arn as <projectArn>.
   b. CreateUpload(projectArn=<projectArn>, name="<unique>.bin", type="EXTERNAL_DATA") -> note upload.arn and upload.url; PUT the payload bytes to upload.url (expect HTTP 200) and poll GetUpload until status SUCCEEDED.
   c. DeleteProject(arn=<projectArn>). Confirm GetProject(arn=<projectArn>) is refused with ('NotFoundException', 'No project was found for arn <projectArn>') — this part already matches AWS.
   d. CreateUpload(projectArn=<projectArn>, name="<another unique>.bin", type="EXTERNAL_DATA").
3. Observe the refusal: the emulator answers HTTP 400 with code NotFoundException and message 'No project was found for arn <projectArn>'. AWS answers HTTP 400 with code ArgumentException and message 'Invalid Project arn: <projectArn>.'
4. The surrounding behavior is unaffected and should stay as-is after the fix: no upload is created by the refused call, and the pre-existing upload remains readable and listed under the deleted project until DeleteUpload.
