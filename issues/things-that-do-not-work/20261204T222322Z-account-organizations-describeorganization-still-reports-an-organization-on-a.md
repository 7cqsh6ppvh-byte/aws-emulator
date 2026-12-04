Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: account.start-primary-email-update-self-target-denied
Issue-Shape-Id: com.amazonaws.account#Account
Issue-Key: account.start-primary-email-update-self-target-denied|_require_no_organization#1|RuntimeError|raise RuntimeError(
Issue-Commit: 20faff6bd10257e194266500839414d91e710e4b

# organizations DescribeOrganization still reports an organization on a freshly booted emulator (membership recorded at mount), so the standalone-account topology is unreachable and account's self-target StartPrimaryEmailUpdate denial is never exercised

> _Note: this issue was identified against the code base at commit `20faff6bd10257e194266500839414d91e710e4b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeOrganization

## Description
One root cause. Related history: the fixed issue 20261104T063936Z-account-organizations-describeorganization-reports-an-organization-on-a-freshly.md carries this exact check as its Issue-Trace-Ids and claimed the mount-time seed removed; the seed is back in another form (`join_member_organization` instead of `create_organization`), so the same check fails again with the same signature. The open issue 20261128T210500Z-organizations-no-wire-path-out-of-membership-and-hierarchy-reads-contradict-describeorganization.md is adjacent but does NOT cover this: its Cause 1 asks for a wire path OUT of membership (now hand-authored as LeaveOrganization / DeleteOrganization) and its Cause 2 is about the hierarchy reads' error code; neither changes what a FRESHLY BOOTED emulator answers, which is the divergence here.

Cause 1 of 1: the Organizations control plane records organization membership during service construction, so a client that has sent no Organizations write is told the presented account already belongs to an organization. Failing check: account.start-primary-email-update-self-target-denied.

AWS: Organizations is opt-in per account. An account becomes a member of an organization only by a request — `CreateOrganization` ("the account whose user is calling the CreateOrganization operation automatically becomes the management account of the new organization") or by accepting an invitation — and until then every organization-scoped read is refused. Smithy (com.amazonaws.organizations): `DescribeOrganization` input `smithy.api#Unit`, output `DescribeOrganizationResponse{Organization}`, errors `AccessDeniedException` (403), `AWSOrganizationsNotInUseException` (404), `ConcurrentModificationException` (409), `ServiceException` (500), `TooManyRequestsException` (429). The required answer for an account that belongs to no organization is HTTP 404, `Error.Code` `AWSOrganizationsNotInUseException`, message "Your account isn't a member of an organization. To make this request, you must use the credentials of an account that belongs to an organization." — that message is entirely FIXED text for this error class; it takes no value from the request or from state, so no part of it is a template slot.

Emulator: on a fresh boot, with no Organizations write ever sent, `DescribeOrganization` answers HTTP 200 with a populated `Organization` (the membership of an organization some other account manages). The membership is written at mount, before any request is served, in `services/service-com-amazonaws-organizations-awsorganizationsv20161128/src/service.rs`, `EmulatedService::new`: when both `store.organization` and `store.member_organization` are `None` it calls `store.join_member_organization(crate::state::DEFAULT_FEATURE_SET)`. The handler's own refusal arm is correct and correctly worded (`src/ops/describe_organization.rs`: `store.caller_organization().ok_or_else(...)` raising `AWSOrganizationsNotInUseException` with `crate::state::NOT_IN_USE_MESSAGE`) but is dead at runtime, because the slot the seed fills is never empty once the service is mounted.

Why: a client cannot discover whether the presented account is standalone. The idiomatic probe — call `DescribeOrganization` and read `AWSOrganizationsNotInUseException` as "this account is not enrolled" — always takes the enrolled branch, so client logic choosing between standalone and member behaviour (enrolment that calls `CreateOrganization` on a 404, consolidated-billing and SCP-gated paths, management-account-only paths) silently selects the organization path, and a client that then tries to enrol is refused `AlreadyInOrganizationException` for an organization it never created. It also makes a whole class of standalone-identity behaviour unobservable over the wire: the failing check never issues a single `account` call — it aborts in its own precondition on the 200 — so account `StartPrimaryEmailUpdate` with `AccountId` = the caller's own account (expected `AccessDeniedException`), the follow-up `GetPrimaryEmailUpdateStatus` (expected `ValidationException`, proving no update was started) and the `GetAccountInformation` positive control are all left unexercised.

Fix: the Organizations crate's construction seam — `EmulatedService::new` in `src/service.rs` — should record no membership; the store's membership pair (`organization` / `member_organization`) should stay empty until a request writes it, leaving `DescribeOrganization` and its organization-scoped siblings to serve their existing `AWSOrganizationsNotInUseException` arm on a fresh boot. The topology a suite needs must then be reached over the wire, which is now possible in one direction only: `CreateOrganization` (management topology) and the hand-authored `LeaveOrganization` / `DeleteOrganization` exist, but there is no request that makes the presented account a MEMBER of an organization another account manages — the state the fixed issue 20261125T155531Z-fms-both-organization-scoped-administrator-checks-are-blocked.md introduced the mount-time seed for. That join path (the invitation pair, `InviteAccountToOrganization` + `AcceptHandshake`, or equivalent) belongs in the same crate's handlers and state, so both topologies are client-selected rather than one being baked in at mount. Nothing here says anything about whether the `account` crate's self-target gate on `StartPrimaryEmailUpdate` is right — only that it is unreachable from this suite.

Traces: account.start-primary-email-update-self-target-denied (verdict error; `RuntimeError` raised in the check's `_require_no_organization` precondition because `organizations:DescribeOrganization` returned success). Code citations: `services/service-com-amazonaws-organizations-awsorganizationsv20161128/src/service.rs` lines 81-95 (the mount-time seed), `src/ops/describe_organization.rs` lines 145-154 (the unreachable refusal arm), `src/ops/leave_organization.rs` and `src/ops/SKIPPED_STUBS.md` lines 27-37 (the hand-authored exit path, with no counterpart join path).

## Evidence
Expected (real AWS, an account that belongs to no organization):
  organizations DescribeOrganization (no input) -> HTTP 404, Error.Code "AWSOrganizationsNotInUseException", message (all fixed text for this error class, no values taken from request or state): "Your account isn't a member of an organization. To make this request, you must use the credentials of an account that belongs to an organization."
  With that precondition met the check proceeds: account StartPrimaryEmailUpdate{AccountId=<the caller's own account id>, PrimaryEmail=<any value>} -> AccessDeniedException; account GetPrimaryEmailUpdateStatus -> ValidationException (no update was started); account GetAccountInformation -> the same AccountId as the first call.

Actual (emulator, fresh boot, no Organizations write ever sent):
  organizations DescribeOrganization (no input) -> HTTP 200 with a populated Organization structure (member-of topology, featureSet from crate::state::DEFAULT_FEATURE_SET), recorded at mount by EmulatedService::new -> store.join_member_organization(..). No AWSOrganizationsNotInUseException is reachable on a fresh boot.
  Consequence in the replay, check account.start-primary-email-update-self-target-denied:
    File "check_account_start_primary_email_update_self_target_denied.py", line 20, in run
      _require_no_organization(ctx.client("organizations"))
    File "check_account_start_primary_email_update_self_target_denied.py", line 63, in _require_no_organization
      raise RuntimeError("precondition: the caller belongs to an organization; this check runs only in an account that belongs to none")
  so ZERO account operations were invoked and the self-target denial was never evaluated.

Source of the divergence (not a per-run value): services/service-com-amazonaws-organizations-awsorganizationsv20161128/src/service.rs, EmulatedService::new — `if store.organization.is_none() && store.member_organization.is_none() { store.join_member_organization(crate::state::DEFAULT_FEATURE_SET); }`, executed once at mount, before any request is served.

## Steps to Reproduce
1. Boot the emulator fresh (no prior requests, no Organizations write).
2. Call organizations DescribeOrganization with no input.
   Expected: HTTP 404 AWSOrganizationsNotInUseException "Your account isn't a member of an organization. To make this request, you must use the credentials of an account that belongs to an organization."
   Actual: HTTP 200 with a populated Organization whose management account is an account id other than the caller's.
3. Replay the behavioral check account.start-primary-email-update-self-target-denied: it aborts in _require_no_organization on step 2's success, issues no account call at all, and the account self-target AccessDeniedException plus the follow-up GetPrimaryEmailUpdateStatus ValidationException are never exercised.
4. (Confirming the seed is not client-made) Call organizations CreateOrganization: it is refused for an organization no client ever created.
