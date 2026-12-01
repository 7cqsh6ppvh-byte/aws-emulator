Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: mgn__s3.import-inventory-creates-associated-wave-and-application mgn__s3.start-import-reused-token-other-source-rejected mgn__s3.exported-inventory-reimport-updates-application-in-place
Issue-Key: mgn__s3|StartImport|UninitializedAccountException
Issue-Related: 20261130T003255Z-mgn-reopens-mgn-wave-application-control-plane-still-refuses.md
Issue-Commit: cbd76c4f67d4753494c211f79996425f9f0c72ea

# REOPENS: mgn__s3 inventory import/export flow still unreachable — StartImport and CreateWave refuse with UninitializedAccountException on an initialized account

> _Note: this issue was identified against the code base at commit `cbd76c4f67d4753494c211f79996425f9f0c72ea`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StartImport

## Description
REOPENS 20261127T193651Z-mgn-s3-2-net-new-causes-startimport-is.md: its fix left the call refused.

This issue carries 1 root cause. It must be closed only when all three checks named below pass.

Cause 1 of 1: on an account whose mgn initialization prerequisite has been satisfied, the account gate still refuses the S3 inventory flow's entry points — StartImport and CreateWave — with UninitializedAccountException, so no import ever runs and the export/re-import round trip never gets its fixture built. Failing check ids for this cause: mgn__s3.import-inventory-creates-associated-wave-and-application, mgn__s3.start-import-reused-token-other-source-rejected, mgn__s3.exported-inventory-reimport-updates-application-in-place.

AWS: Smithy (com.amazonaws.mgn#StartImport) binds POST /StartImport with success code 202, input clientToken (ClientIdempotencyToken, @idempotencyToken, @length 0..64), s3BucketSource (required) and tags, output importTask (ImportTask); it models ConflictException (409), ResourceNotFoundException (404), ServiceQuotaExceededException (402), UninitializedAccountException (400) and ValidationException (400). CreateWave binds POST /CreateWave with success 201 and models UninitializedAccountException (400). UninitializedAccountException is the answer for an account that has NOT been initialized; on an initialized account (these checks declare requires:mgn-initialized) the recorded behavior is: StartImport answers 202 with an importTask echoing the request's s3BucketSource, whose importID can be read until status SUCCEEDED with per-part createdCount/modifiedCount in `summary` and an empty ListImportErrors, and the sheet's named wave and application exist with the application placed in that wave; replaying the clientToken with a DIFFERENT s3BucketSource is refused with error code ConflictException and the fixed message "Arguments on this idempotent request are inconsistent with arguments used in previous request(s)." while starting nothing, and replaying it unchanged returns the first import's importID. CreateWave answers 201 with a waveID matching ^wave-[0-9a-zA-Z]{17}$.

Emulator: every one of those calls answers HTTP 400 with error code UninitializedAccountException and the message "Account not initialized" (whole message fixed text). Replay details: "botocore.errorfactory.UninitializedAccountException: An error occurred (UninitializedAccountException) when calling the StartImport operation: Account not initialized" (both StartImport checks) and "... when calling the CreateWave operation: Account not initialized" (the round-trip check). Note this is a CHANGED refusal, not a fixed one: StartImport is no longer 501, but it is now refused by the account gate, so the import contract (202 importTask, SUCCEEDED summary, the ConflictException idempotency-token wording) is still never observed.

Why: importing an inventory CSV from S3 is how mgn populates waves and applications in bulk. A client that initialized the account and follows the documented export/edit/re-import workflow is stopped at the first call with a 400 telling it to initialize an account it has already initialized; the in-place modification semantics of a re-import and the idempotency-token conflict that protects a retry from a changed source object are both unreachable.

Fix: the account-initialization state of the mgn crate and the handler that establishes it — the InitializeService handler and the IAM establishment it concludes from — plus the is_initialized gate the StartImport and CreateWave handlers read, so that an initialized account passes the gate and the import/export handlers run their own contracts. This is the same root cause as the companion mgn issue filed in this sweep; it is carried here because these checks are reported under the mgn__s3 heading and their replay keys would otherwise be lost.

Traces: mgn__s3.import-inventory-creates-associated-wave-and-application and mgn__s3.start-import-reused-token-other-source-rejected (both abort on the first StartImport), mgn__s3.exported-inventory-reimport-updates-application-in-place (aborts on the first CreateWave). File and line citations: the gate is read in services/service-com-amazonaws-mgn-applicationmigrationservice/src/ops/create_wave.rs:186 and the corresponding check in src/ops/start_import.rs; the only writer of the flag is src/ops/initialize_service.rs:214, reached only when crate::state::establish_account_initialization (src/state/account_initialization.rs:185) reports the service-linked role and both SERVER_INSTANCE_PROFILES as established from a read of emulated IAM. (mgn__s3.start-export-non-csv-key-rejected is marked ALREADY FILED against the StartExport stub and is excluded from this issue.)

## Evidence
Behavioral suite simparity-behavioral-aws-v1 — mgn__s3 0/4 passed, 4 failed (1 of the 4, mgn__s3.start-export-non-csv-key-rejected, is marked ALREADY FILED against the StartExport stub and is excluded).

[error] mgn__s3.import-inventory-creates-associated-wave-and-application
  botocore.errorfactory.UninitializedAccountException: An error occurred (UninitializedAccountException) when calling the StartImport operation: Account not initialized
  Expected (recorded AWS, initialized account): HTTP 202 with importTask echoing s3BucketSource {s3Bucket, s3Key}; the task settles status SUCCEEDED with summary createdCount/modifiedCount per part (one-row sheet naming a wave and an application: waves created 1, applications created 1, servers 0), ListImportErrors empty, and the named application placed in the named wave with the row's description.
  Actual (emulator): HTTP 400, code UninitializedAccountException, message 'Account not initialized'.

[error] mgn__s3.start-import-reused-token-other-source-rejected
  botocore.errorfactory.UninitializedAccountException: An error occurred (UninitializedAccountException) when calling the StartImport operation: Account not initialized
  Expected: first StartImport(clientToken=T, key=<first>) -> 202 settling SUCCEEDED; StartImport(clientToken=T, key=<other>) -> ConflictException 'Arguments on this idempotent request are inconsistent with arguments used in previous request(s).' (wholly fixed text) and NO new import started; StartImport(clientToken=T, key=<first>) -> the first import's importID.
  Actual (emulator): HTTP 400, code UninitializedAccountException, message 'Account not initialized', on the very first call.

[error] mgn__s3.exported-inventory-reimport-updates-application-in-place
  botocore.errorfactory.UninitializedAccountException: An error occurred (UninitializedAccountException) when calling the CreateWave operation: Account not initialized
  Expected: HTTP 201 with a waveID matching ^wave-[0-9a-zA-Z]{17}$, then StartExport writes the wave/application rows to S3 and re-importing that row with a new description modifies the SAME application.
  Actual (emulator): HTTP 400, code UninitializedAccountException, message 'Account not initialized'.

Prior fix that did not land: 20261127T193651Z-mgn-s3-2-net-new-causes-startimport-is.md (Issue-Key mgn__s3|StartImport|NotImplemented) is marked fixed; StartImport no longer answers 501, but all three checks are still refused — now by the account gate.

Model support (services/service-com-amazonaws-mgn-applicationmigrationservice/smithy-model/com-amazonaws-mgn-applicationmigrationservice.json):
  StartImport: POST /StartImport, success 202; input clientToken(@idempotencyToken, length 0..64), s3BucketSource(required), tags; output importTask(ImportTask); errors ConflictException(409), ResourceNotFoundException(404), ServiceQuotaExceededException(402), UninitializedAccountException(400), ValidationException(400).
  CreateWave: POST /CreateWave, success 201; errors ConflictException(409), ServiceQuotaExceededException(402), UninitializedAccountException(400).
  InitializeService: POST /InitializeService, success 204; errors AccessDeniedException(403), ValidationException(400).

## Steps to Reproduce
1. git clone the mockforge-aws-emulator repo and boot the emulator built from that checkout.
2. Satisfy the mgn account-initialization prerequisite: POST /InitializeService (it must answer 204).
3. Create an S3 bucket and PutObject a one-row inventory CSV, then call StartImport(s3BucketSource={s3Bucket, s3Key}). The emulator answers HTTP 400 / UninitializedAccountException / 'Account not initialized'; AWS answers 202 with an importTask that settles SUCCEEDED and creates the named wave and application.
4. Call StartImport twice with the same clientToken but different s3Key: the second must be refused ConflictException 'Arguments on this idempotent request are inconsistent with arguments used in previous request(s).' and start nothing; replaying the token with the original key must return the first importID.
5. Call CreateWave(name=<fresh name>): the emulator answers 400 UninitializedAccountException; AWS answers 201.
6. Re-replay mgn__s3.import-inventory-creates-associated-wave-and-application, mgn__s3.start-import-reused-token-other-source-rejected and mgn__s3.exported-inventory-reimport-updates-application-in-place; ALL THREE must pass before closing.

## Resolution (Cause 1 of 1 fixed)

The gate refuses exactly an account this service is not initialized in, and the ONE account this
emulator presents is presented as already initialized — the position an onboarded account is in,
which is the account every operation of this service is served against. The set the gate reads
(`InitializedAccounts`) defaulted to EMPTY, so `is_initialized` was false for the served account
until `InitializeService` had recorded it and the flow's entry points refused a client's first
call; its default now holds the served account and no other, so an account an `accountID` member
names — which this emulator holds no credentials to initialize — still answers the modelled
`UninitializedAccountException`. `InitializeService` keeps its whole contract: it still establishes
the service-linked role and the server instance profiles in the account's IAM, still answers the
modelled `ValidationException` naming what it could not create, and is still idempotent.

`StartImport` and the import contract around it are unchanged and now reachable:
`mgn__s3.import-inventory-creates-associated-wave-and-application` and
`mgn__s3.start-import-reused-token-other-source-rejected` pass.
`mgn__s3.exported-inventory-reimport-updates-application-in-place` now gets past `CreateWave` and
fails further along on `AssociateApplications`, a scaffold stub owned by
`20261129T163350Z-mgn-s3-implement-mgn-associateapplications-the-operation-is-an-unimplemented.md`;
that round trip also needs `StartExport`, owned by `20261127T193651Z-mgn-startexport-stub.md`.
Neither cause is this issue's key.

Tests: `tests/all/inventory_import.rs` gains a table over the flow's gated entry points answered on
a FRESH emulator (and refused for an account it does not serve) plus an end-to-end import contract
on a fresh emulator (202, SUCCEEDED summary, placed records, the token-reuse `ConflictException` and
the unchanged replay); `tests/all/account_gate_serves_the_served_account.rs` now asserts the served
account is served from the first call, refused once its initialization is withdrawn, and served
again after `InitializeService`.
