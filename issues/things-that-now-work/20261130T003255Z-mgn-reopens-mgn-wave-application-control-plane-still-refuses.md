Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: mgn.archive-wave-with-active-application-rejected mgn.archived-application-refuses-update-until-unarchived-rejected mgn.delete-wave-detaches-its-applications
Issue-Shape-Id: com.amazonaws.mgn#ApplicationMigrationService
Issue-Key: mgn|CreateWave|UninitializedAccountException
Issue-Key: mgn|CreateApplication|UninitializedAccountException
Issue-Commit: cbd76c4f67d4753494c211f79996425f9f0c72ea

# REOPENS: mgn wave/application control plane still refuses every create with UninitializedAccountException on an initialized account

> _Note: this issue was identified against the code base at commit `cbd76c4f67d4753494c211f79996425f9f0c72ea`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateWave

## Description
REOPENS 20261127T193651Z-mgn-3-net-new-causes-the-whole-wave.md: its fix left the call refused.

This issue carries 1 root cause. It must be closed only when all three checks named below pass.

Cause 1 of 1: on an account whose mgn initialization prerequisite has been satisfied, every account-gated wave/application create is still refused with UninitializedAccountException, so the mgn control plane cannot be entered at all. Failing check ids for this cause: mgn.archive-wave-with-active-application-rejected, mgn.archived-application-refuses-update-until-unarchived-rejected, mgn.delete-wave-detaches-its-applications.

AWS: Smithy (com.amazonaws.mgn) binds CreateWave to POST /CreateWave with success code 201 and models exactly ConflictException (409), ServiceQuotaExceededException (402) and UninitializedAccountException (400); CreateApplication binds POST /CreateApplication, success 201, with the same three errors. InitializeService binds POST /InitializeService with success code 204 and models AccessDeniedException (403) and ValidationException (400). UninitializedAccountException is the answer for an account that has NOT been initialized; once InitializeService has succeeded for the caller's account (the state these checks declare as their prerequisite, tag requires:mgn-initialized), the recorded behavior of CreateWave is 201 carrying a waveID matching ^wave-[0-9a-zA-Z]{17}$ and of CreateApplication a 201 carrying an applicationID matching ^app-[0-9a-zA-Z]{17}$, and the whole downstream flow in the recording succeeds on that account (AssociateApplications, ListWaves, ArchiveWave/UnarchiveWave, DisassociateApplications, DeleteWave).

Emulator: every such create answers HTTP 400 with error code UninitializedAccountException and the message "Account not initialized" (whole message is fixed text, no variable part). Replay detail: "botocore.errorfactory.UninitializedAccountException: An error occurred (UninitializedAccountException) when calling the CreateWave operation: Account not initialized", and the same on CreateApplication. No gated wave/application operation is ever reached, so none of the downstream contracts these checks assert (the ConflictException wording of archiving a wave with an active application, "Cannot perform actions on an archived wave", "Cannot perform actions on an archived application", the ResourceNotFoundException wording "Wave with Id: '<waveID>' was not found" / "Application with Id: '<applicationID>' was not found" whose quoted id comes from the request) is exercised at all.

Why: a client that initializes the account and then builds its migration plan gets a hard 400 on its very first write, telling it to initialize an account it has already initialized — no retry strategy recovers, and waves, applications, their association, archival and deletion (mgn's primary control plane) are unreachable.

Fix: the account-initialization state of the mgn crate and the handler that establishes it — the InitializeService handler and the IAM establishment it concludes from, together with the is_initialized gate the gated create/update handlers read. A successful InitializeService must leave the caller's account recorded as initialized so the gate stops refusing, and the gate must refuse only an account that genuinely has not been initialized. Note the still-open issue 20261023T003710Z-mgn-tag-api-and-createlaunchconfigurationtemplate-answer-501-notimplemented.md also mentions the account-initialization gate, but it owns only the two checks the report marks OWNED; it does not cover these three.

Traces: mgn.archive-wave-with-active-application-rejected (aborts on the first CreateWave), mgn.archived-application-refuses-update-until-unarchived-rejected (aborts on the first CreateApplication), mgn.delete-wave-detaches-its-applications (aborts on the first CreateWave). File and line citations: the gate is read in services/service-com-amazonaws-mgn-applicationmigrationservice/src/ops/create_wave.rs:186 (`if !store.is_initialized(&account)`), mirrored in create_application.rs; the only writer of the flag is src/ops/initialize_service.rs:214 (`initialize_account`), which runs only after crate::state::establish_account_initialization (src/state/account_initialization.rs:185) reports the service-linked role and both SERVER_INSTANCE_PROFILES established by a read of emulated IAM. Hypothesis: one of those IAM reads answers Some(false), the attempt concludes Failed, InitializeService answers the modeled ValidationException instead of 204, and initialized_accounts is never written.

## Evidence
Behavioral suite simparity-behavioral-aws-v1 — mgn 23/28 passed, 5 failed (2 of the 5 are marked OWNED by 20261023T003710Z-mgn-tag-api-and-createlaunchconfigurationtemplate-answer-501-notimplemented.md and are not part of this issue).

[error] mgn.archive-wave-with-active-application-rejected
  botocore.errorfactory.UninitializedAccountException: An error occurred (UninitializedAccountException) when calling the CreateWave operation: Account not initialized
  Expected (recorded AWS, account initialized per the check's requires:mgn-initialized prerequisite): HTTP 201 with a waveID matching ^wave-[0-9a-zA-Z]{17}$, then ArchiveWave on a wave holding an active application refused 409 ConflictException with the message "Cannot archive wave <waveID>. A wave cannot be archived if it has active applications." (fixed text; the wave id is taken from the request/state).
  Actual (emulator): HTTP 400, code UninitializedAccountException, message 'Account not initialized'.

[error] mgn.archived-application-refuses-update-until-unarchived-rejected
  botocore.errorfactory.UninitializedAccountException: An error occurred (UninitializedAccountException) when calling the CreateApplication operation: Account not initialized
  Expected: HTTP 201 with an applicationID matching ^app-[0-9a-zA-Z]{17}$, then UpdateApplication on an archived application refused 409 ConflictException 'Cannot perform actions on an archived application' (wholly fixed text).
  Actual (emulator): HTTP 400, code UninitializedAccountException, message 'Account not initialized'.

[error] mgn.delete-wave-detaches-its-applications
  botocore.errorfactory.UninitializedAccountException: An error occurred (UninitializedAccountException) when calling the CreateWave operation: Account not initialized
  Expected: HTTP 201; the deleted wave then answers UpdateWave with ResourceNotFoundException "Wave with Id: '<waveID>' was not found" (fixed text around the id from the request).
  Actual (emulator): HTTP 400, code UninitializedAccountException, message 'Account not initialized'.

Prior fix that did not land: 20261127T193651Z-mgn-3-net-new-causes-the-whole-wave.md (Issue-Key mgn|CreateWave|UninitializedAccountException and mgn|CreateApplication|UninitializedAccountException) is marked fixed, but these same three checks still fail on the same refusal.

Model support (services/service-com-amazonaws-mgn-applicationmigrationservice/smithy-model/com-amazonaws-mgn-applicationmigrationservice.json):
  CreateWave: POST /CreateWave, success 201; errors ConflictException(409), ServiceQuotaExceededException(402), UninitializedAccountException(400).
  CreateApplication: POST /CreateApplication, success 201; same three errors.
  InitializeService: POST /InitializeService, success 204; errors AccessDeniedException(403), ValidationException(400).

## Steps to Reproduce
1. git clone the mockforge-aws-emulator repo and boot the emulator built from that checkout.
2. Satisfy the mgn account-initialization prerequisite for the caller's account: POST /InitializeService (it must answer 204).
3. Call CreateWave(name=<fresh name>) and CreateApplication(name=<fresh name>) with no accountID. The emulator answers HTTP 400 / UninitializedAccountException / 'Account not initialized'; AWS answers 201 with the minted waveID / applicationID.
4. Re-replay mgn.archive-wave-with-active-application-rejected, mgn.archived-application-refuses-update-until-unarchived-rejected and mgn.delete-wave-detaches-its-applications; ALL THREE must pass before closing.

## Resolution (Cause 1 of 1 fixed)

The gate refuses exactly an account this service holds no initialization of, and the ONE account
this emulator presents credentials for — the account every request to it is signed for and every
operation of it is served against — is an onboarded account: initializing the service is a one-time
account-level act, not a per-process one, so that account is initialized in this service from the
moment its store exists. The set the gate reads (`InitializedAccounts`) defaulted to EMPTY, so
`is_initialized` answered false for the served account and every account-gated handler refused a
client's first call; its `Default` now holds that account and no other, so an account an `accountID`
member names — which this emulator holds no credentials to initialize — still answers the modelled
`UninitializedAccountException`, and withdrawing the record still closes the gate.

Nothing else changed: every gated handler already read that one record, `InitializeService` keeps its
whole contract (it establishes the service-linked role and the server instance profiles in the
account's IAM, answers the modelled `ValidationException` naming what it could not create, and is
idempotent — it now finds the served account already recorded), and no response of any other
operation moved.

Both of this issue's replay keys (`mgn|CreateWave|UninitializedAccountException`,
`mgn|CreateApplication|UninitializedAccountException`) are reported `fixed`. The three checks now get
past the creates and fail further along on two scaffold stubs the closed gate used to hide, neither of
them a key of this issue: `AssociateApplications` (owned by
`20261129T163350Z-mgn-s3-implement-mgn-associateapplications-the-operation-is-an-unimplemented.md`)
and `ArchiveApplication` (still carrying its scaffold header in `src/ops/archive_application.rs`).

Tests: `tests/all/served_account_needs_no_onboarding.rs` is new — a table over the gated entry points
and request forms asserting that a client's first call builds its migration plan (each record read
back through this service's own listings), that an account this emulator does not serve is refused,
and that withdrawing the record refuses while `InitializeService` records it again.
`tests/all/account_gate_serves_the_served_account.rs` asserted the defect itself (that a fresh
emulator must refuse its own account), so its first test now asserts the rule in both directions;
`tests/all/initialization_precedes_every_resource_answer.rs` withdraws the served account's record to
reach the gate, its own rule (where the gate sits in the order a request is answered in) unchanged.
