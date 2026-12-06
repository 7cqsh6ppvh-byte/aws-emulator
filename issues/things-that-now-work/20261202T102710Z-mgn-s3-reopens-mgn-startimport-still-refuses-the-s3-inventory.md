Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: mgn__s3.import-inventory-creates-associated-wave-and-application mgn__s3.start-import-reused-token-other-source-rejected
Issue-Key: mgn__s3|StartImport|UninitializedAccountException
Issue-Commit: 05f239ffc4b0673b9832aee5b32f51d037297bf5

# REOPENS: mgn StartImport still refuses the S3 inventory import with UninitializedAccountException on the account the emulator serves

> _Note: this issue was identified against the code base at commit `05f239ffc4b0673b9832aee5b32f51d037297bf5`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StartImport

## Description
REOPENS 20261130T003255Z-mgn-s3-reopens-mgn-s3-inventory-import-export-flow-still.md: its fix left the call refused.

This issue carries 1 root cause.

Cause 1 of 1: the account gate StartImport reads refuses the account this emulator serves, so the S3 inventory-import flow is still unreachable on its very first call. Failing check ids for this cause: mgn__s3.import-inventory-creates-associated-wave-and-application, mgn__s3.start-import-reused-token-other-source-rejected.

AWS: Smithy com.amazonaws.mgn#StartImport binds POST /StartImport with success status 202; input clientToken (ClientIdempotencyToken, @idempotencyToken, @length 0..64), s3BucketSource (required) and tags (@length 0..50); output importTask (ImportTask); modeled errors ConflictException (409), ResourceNotFoundException (404), ServiceQuotaExceededException (402), UninitializedAccountException (400) and ValidationException (400). UninitializedAccountException is the answer for an account this service has NOT been initialized in; both checks declare the prerequisite (tag requires:mgn-initialized) and therefore run against an onboarded account, where the recorded behavior is: StartImport answers 202 with an importTask echoing the request's s3BucketSource, the task settles status SUCCEEDED with per-part createdCount/modifiedCount in summary (a one-row sheet naming a wave and an application gives waves (1,0), applications (1,0), servers (0,0)), ListImportErrors is empty, and the named wave and application exist with the application placed in that wave carrying the row's description; replaying the same clientToken with a DIFFERENT s3BucketSource is refused with error code ConflictException and the message "Arguments on this idempotent request are inconsistent with arguments used in previous request(s)." (wholly fixed text) while starting no import, and replaying the token unchanged returns the first import's importID.

Emulator: both checks abort on the first StartImport with HTTP 400, error code UninitializedAccountException and the message "Account not initialized" (whole message fixed text). Nothing downstream of the gate is ever reached, so the 202 importTask, the SUCCEEDED summary and the idempotency-token ConflictException wording are still unobserved. The prior fix did not land in this checkout: services/service-com-amazonaws-mgn-applicationmigrationservice/src/state.rs still documents "NO account is initialized until that call records one ... the account this emulator serves and an account an accountID member names alike", InitializedAccounts is a plain #[derive(Default)] over an empty HashSet<String>, and is_initialized() answers false for crate::state::account_key(None) (the served account) until InitializeService records it — which neither check calls, because an onboarded account needs no such call.

Why: importing an inventory CSV from S3 is how mgn populates waves and applications in bulk, and it is the entry point of the documented export/edit/re-import workflow. A client working in the one account this emulator serves is told at its first call to initialize an account that is already onboarded, so no import ever runs, no wave or application is ever created from a sheet, and the idempotency protection that stops a retry with a changed source object from starting a second import cannot be exercised.

Fix: the account-initialization gate in this crate's state — the default contents of InitializedAccounts and the is_initialized() predicate every operation modeling UninitializedAccountException reads — so that the single account the emulator serves passes the gate from the moment the store exists while an account named by an accountID member (one this emulator holds no credentials for) still answers the modeled UninitializedAccountException; the StartImport handler's own contract (token replay, quota, sheet read, counts) is unchanged and only needs to be reachable. InitializeService must keep establishing the service-linked role and the server instance profiles and must keep answering the modeled ValidationException when it cannot.

Traces: mgn__s3.import-inventory-creates-associated-wave-and-application and mgn__s3.start-import-reused-token-other-source-rejected, both aborting on the first StartImport. Code citations: the gate is read at services/service-com-amazonaws-mgn-applicationmigrationservice/src/ops/start_import.rs:202 and again at :284; is_initialized is services/service-com-amazonaws-mgn-applicationmigrationservice/src/state.rs:411 over InitializedAccounts at src/state.rs:282; the only writer is src/ops/initialize_service.rs via src/state/account_initialization.rs:186 (establish_account_initialization). mgn__s3.start-export-non-csv-key-rejected is marked ALREADY FILED against the StartExport stub and mgn__s3.exported-inventory-reimport-updates-application-in-place is OWNED by 20261130T003255Z-mgn-reopens-mgn-wave-application-control-plane-still-refuses.md; both are excluded from this issue.

## Evidence
Behavioral suite simparity-behavioral-aws-v1 — mgn__s3: 4 checks failed; 1 marked ALREADY FILED (StartExport stub), 1 marked OWNED, the 2 below are net-new and uncovered.

[error] mgn__s3.import-inventory-creates-associated-wave-and-application
  botocore.errorfactory.UninitializedAccountException: An error occurred (UninitializedAccountException) when calling the StartImport operation: Account not initialized
  Expected (AWS, onboarded account): HTTP 202, importTask echoing s3BucketSource {s3Bucket, s3Key}; the task settles SUCCEEDED with summary (createdCount, modifiedCount) = waves (1,0), applications (1,0), servers (0,0) for a one-row sheet; ListImportErrors empty; the named application exists in the named wave with the row's description, and filtering applications by that waveID returns exactly it.
  Actual (emulator): HTTP 400, code UninitializedAccountException, message 'Account not initialized', on the first StartImport.

[error] mgn__s3.start-import-reused-token-other-source-rejected
  botocore.errorfactory.UninitializedAccountException: An error occurred (UninitializedAccountException) when calling the StartImport operation: Account not initialized
  Expected (AWS): StartImport(clientToken=T, s3Key='plan/first.csv') -> 202 settling SUCCEEDED and creating the sheet's application; StartImport(clientToken=T, s3Key='plan/second.csv') -> ConflictException with the fixed message 'Arguments on this idempotent request are inconsistent with arguments used in previous request(s).' and NO import started for that key; StartImport(clientToken=T, s3Key='plan/first.csv') -> the first import's importID, with ListImports holding exactly that one import of the first object.
  Actual (emulator): HTTP 400, code UninitializedAccountException, message 'Account not initialized', on the first StartImport.

Prior fix that did not land: 20261130T003255Z-mgn-s3-reopens-mgn-s3-inventory-import-export-flow-still.md (Issue-Key mgn__s3|StartImport|UninitializedAccountException) is marked fixed and claims InitializedAccounts now holds the served account by default; in this checkout InitializedAccounts is still `#[derive(Debug, Default)] pub struct InitializedAccounts(HashSet<String>)` (src/state.rs:282) and the module header still states that no account, the served one included, is initialized until InitializeService records it.

## Steps to Reproduce
1. git clone the mockforge-aws-emulator repo and boot the emulator built from that checkout; do NOT call mgn InitializeService (the checks model an already-onboarded account).
2. Create an S3 bucket and PutObject a one-row inventory CSV with header 'mgn:wave:name,mgn:app:name,mgn:app:description'.
3. Call mgn StartImport(s3BucketSource={s3Bucket, s3Key}). The emulator answers HTTP 400 / UninitializedAccountException / 'Account not initialized'; AWS answers 202 with an importTask that settles SUCCEEDED and creates the named wave and application with the application placed in the wave.
4. Call StartImport twice with the same clientToken but different s3Key: the second must be refused ConflictException 'Arguments on this idempotent request are inconsistent with arguments used in previous request(s).' and start nothing; replaying the token with the original key must return the first importID.
5. Re-replay mgn__s3.import-inventory-creates-associated-wave-and-application and mgn__s3.start-import-reused-token-other-source-rejected; BOTH must pass before closing.
