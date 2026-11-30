Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: account.start-primary-email-update-self-target-denied
Issue-Shape-Id: com.amazonaws.account#Account
Issue-Key: account.start-primary-email-update-self-target-denied|_require_no_organization#1|RuntimeError|raise RuntimeError(
Issue-Commit: 6dc3c1b92299ac9e3e12b7de93901c7335a139a7

# account: the standalone-account topology is unreachable over the wire, so StartPrimaryEmailUpdate's self-target refusal can never be exercised (1 cause)

> _Note: this issue was identified against the code base at commit `6dc3c1b92299ac9e3e12b7de93901c7335a139a7`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StartPrimaryEmailUpdate

## Description
Cause 1 of 1: the emulated account always belongs to an organization and there is no request that moves it out, so every behaviour an AWS account that belongs to NO organization exhibits — including account:StartPrimaryEmailUpdate's refusal of the caller's own AccountId — is unobservable. The failing check never got as far as an account call: its precondition (organizations:DescribeOrganization answering AWSOrganizationsNotInUseException) cannot be reached from a booted emulator.

AWS: an account's organization membership is client-reachable in both directions. Smithy (organizations): LeaveOrganization (input Unit; errors AccessDeniedException/403, AWSOrganizationsNotInUseException/404, MasterCannotLeaveOrganizationException/409, ...), RemoveAccountFromOrganization (AccountId @pattern ^\d{12}$; same error set) and DeleteOrganization (errors AWSOrganizationsNotInUseException/404, OrganizationNotEmptyException/409, ...) all exist and all succeed with an empty body; after any of them DescribeOrganization answers 404 AWSOrganizationsNotInUseException with the documented message "Your account isn't a member of an organization. To make this request, you must use the credentials of an account that belongs to an organization." (fixed text; this error carries no variable parts). From that standalone state, account:StartPrimaryEmailUpdate with AccountId equal to the caller's own account id is refused — Smithy: StartPrimaryEmailUpdate declares AccessDeniedException/403 — because the self-target form of the call is reserved for a management account acting on a member, and no update is started, so the subsequent GetPrimaryEmailUpdateStatus answers 400 ValidationException (its fixed text names the absent update request; the account id in it comes from the request/caller identity, not from any one run).

Emulator: organizations records the presented account as a member of an organization at mount, and the three writers that would undo that are not servable — LeaveOrganization and DeleteOrganization have no modelled handler at all, and RemoveAccountFromOrganization answers HTTP 501 NotImplemented. DescribeOrganization therefore answers 200 with an Organization on every boot, so the check's precondition helper raises before the account client is built: "RuntimeError: precondition: the caller belongs to an organization; this check runs only in an account that belongs to none". The emulator's own status/code/message for the account:StartPrimaryEmailUpdate self-target call and for the empty GetPrimaryEmailUpdateStatus read are consequently never produced, so that whole rejection path is untested surface rather than verified surface.

Why: a client that branches on membership gets only one of the two topologies AWS presents. It cannot put the account into the standalone state and cannot therefore observe the account plane's standalone rules — the self-target AccessDeniedException and the "no update exists" ValidationException — and any client code (or test) that depends on the standalone arm diverges silently against the emulator.

Fix: this is the account plane's blocked rejection path, but the missing component is organizations' membership writers: implement LeaveOrganization, RemoveAccountFromOrganization and DeleteOrganization against the organizations crate's membership state so DescribeOrganization reads back the standalone topology, then make the account crate's StartPrimaryEmailUpdate handler (and its validation) refuse a self-targeted AccountId with the modelled AccessDeniedException while leaving no update behind for GetPrimaryEmailUpdateStatus to read. The membership precondition belongs in organizations' state module, not duplicated per handler.

Related open issue, named for reference, which does NOT cover this check (it is filed against organizations and the suite does not mark this failure as owned by it): 20261128T210500Z-organizations-no-wire-path-out-of-membership-and-hierarchy-reads-contradict-describeorganization.md.

Traces: account.start-primary-email-update-self-target-denied.

## Evidence
Failing behavioral check (suite heading `### account`): account.start-primary-email-update-self-target-denied

Replay output:
  File "check_account_start_primary_email_update_self_target_denied.py", line 20, in run
    _require_no_organization(ctx.client("organizations"))
  File "check_account_start_primary_email_update_self_target_denied.py", line 63, in _require_no_organization
    raise RuntimeError(
  RuntimeError: precondition: the caller belongs to an organization; this check runs only in an account that belongs to none

Expected (AWS, standalone account):
  - organizations DescribeOrganization -> 404 AWSOrganizationsNotInUseException, message "Your account isn't a member of an organization. To make this request, you must use the credentials of an account that belongs to an organization."
  - account StartPrimaryEmailUpdate{AccountId=<caller's own 12-digit account id>, PrimaryEmail=<any>} -> 403 AccessDeniedException (modelled error, httpError 403)
  - account GetPrimaryEmailUpdateStatus{} -> 400 ValidationException (no update request exists)
  - account GetAccountInformation -> 200, AccountId unchanged

Actual (emulator):
  - organizations DescribeOrganization -> 200 with an Organization on every boot (membership recorded at mount)
  - organizations LeaveOrganization / DeleteOrganization -> no modelled handler; RemoveAccountFromOrganization -> 501 NotImplemented, so no request can clear the membership
  - account StartPrimaryEmailUpdate self-target / GetPrimaryEmailUpdateStatus -> never reached by the check; their status, error code and message for this path are unverified

Smithy evidence: organizations LeaveOrganization/DeleteOrganization/RemoveAccountFromOrganization are modelled operations (errors include AWSOrganizationsNotInUseException/404); account StartPrimaryEmailUpdate declares AccessDeniedException/403 and GetPrimaryEmailUpdateStatus declares ValidationException/400.

## Steps to Reproduce
1. Boot the emulator fresh.
2. Call organizations DescribeOrganization with no input -> HTTP 200 with an Organization. Expected for an account that belongs to no organization: 404 AWSOrganizationsNotInUseException.
3. Try to move the account to the standalone topology over the wire: LeaveOrganization -> no handler; DeleteOrganization -> no handler; RemoveAccountFromOrganization{AccountId=<caller>} -> 501 NotImplemented. Expected: 200 empty body, after which step 2 answers 404 AWSOrganizationsNotInUseException.
4. With the account standalone, call account StartPrimaryEmailUpdate{AccountId=<the caller's own account id>, PrimaryEmail="sim2real-behav-not-an-email-address"} -> expected 403 AccessDeniedException; then GetPrimaryEmailUpdateStatus{} -> expected 400 ValidationException (no update started); then GetAccountInformation -> expected 200 with the same AccountId.
5. Replay the check account.start-primary-email-update-self-target-denied: today it aborts at step 2/3 with RuntimeError "precondition: the caller belongs to an organization".
