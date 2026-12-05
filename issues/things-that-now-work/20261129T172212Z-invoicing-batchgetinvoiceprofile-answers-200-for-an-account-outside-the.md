Issue-Source: trace-sweep-divergence
Issue-Trace: invoicing-batch-get-invoice-profile
Issue-Step: task#1
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: invoicing-batch-get-invoice-profile
Issue-Shape-Id: com.amazonaws.invoicing#Invoicing
Issue-Key: invoicing|BatchGetInvoiceProfile|4xx->2xx|$.__type
Issue-Key: invoicing|BatchGetInvoiceProfile|4xx->2xx|$.message
Issue-Key: invoicing|BatchGetInvoiceProfile|4xx->2xx|status
Issue-Commit: da2975cde305cc29851a838d9ff131fdc048420b

# BatchGetInvoiceProfile answers 200 for an account outside the organization instead of refusing it 403 AccessDeniedException

> _Note: this issue was identified against the code base at commit `da2975cde305cc29851a838d9ff131fdc048420b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
BatchGetInvoiceProfile

## Description
Cause 1 of 1: BatchGetInvoiceProfile unconditionally admits the account the request is signed for into its readable-account set, so a request naming an account that no stored configuration links into the requester's organization is answered HTTP 200 with a synthesized invoice profile instead of being refused HTTP 403 AccessDeniedException. The authorization decision is therefore made by the caller's own identity rather than by organization membership, and the 403 branch is unreachable for that id.

AWS: the operation is documented "This gets the invoice profile associated with a set of accounts. The accounts must be linked accounts under the requester management account organization", takes AccountIds (AccountIdList, @length 1..1000, @required) and returns Profiles (ProfileList); AccessDeniedException is modeled on it with httpError 403 and awsQueryError code InvoicingAccessDenied, documented "You don't have sufficient access to perform this action." (smithy_query query=operation operation=BatchGetInvoiceProfile, model_path=services/service-com-amazonaws-invoicing-invoicing/smithy-model/com-amazonaws-invoicing-invoicing.json). The model does NOT say that the account the caller authenticates as is exempt from the linked-account requirement — on that point this is recorded behavior only, and the recording settles it: for this step AWS answered HTTP 403 with __type = AccessDeniedException and message "Account <requesterAccountId> is not authorized to access resources for account <requestedAccountId>", for a request whose AccountIds named an account the organization does not link. In that message the FIXED text is "Account " and " is not authorized to access resources for account "; the two VARIABLE parts are account ids — the first is the identity the caller authenticates as, the second is the first account id in request order that the requester may not read, taken from AccountIds. Both render as the same 12-digit id in this recording (the refused id happens to be the caller's own), and neither literal value is part of the requirement. The refusal covers the request WHOLE: no Profiles member is reported for the accounts the caller could otherwise read.

Emulator: the step is answered HTTP 200 with a Profiles list and no error document at all — $.__type missing (expected 'AccessDeniedException') and $.message missing (expected the sentence above). ComAmazonawsInvoicingInvoicingState::accounts_the_requester_may_read builds the readable set from stored invoice units (each unit's InvoiceReceiver and every retained rule's LinkedAccounts) and then inserts ::engine::emulator_account_id() into it unconditionally, so the account the request is signed for is a member of the set even on empty state. The handler refuses only accounts ABSENT from that set, so for this request the find(...) over the set yields nothing, not_authorized_for_account is never invoked, and the success path synthesizes a profile per requested account instead.

Why: a client relying on AWS's behavior gets a silent authorization bypass, which is the worst direction for an access check. Code that expects AccessDeniedException for an account outside the organization's linked accounts — error handling, permission probes, and any logic that discovers which accounts it may read by asking — instead receives 200 and a fabricated InvoiceProfile carrying that AccountId, so a denial that AWS makes explicit is never observable and tests asserting the refusal pass vacuously. A caller cannot distinguish "this account is readable" from "the emulator admitted it because it is the one I signed as".

Fix: the operation's authorization decision — the readable-account set in the service state that this handler consults, and the handler's refusal branch. Membership must be derived from the organization's linked accounts that state records only; the identity the request is signed for must not be injected into the set as a free member. The refusal itself is already correct and reusable: not_authorized_for_account already builds exactly the recorded sentence from the requester identity plus the offending account id and already leaves resourceName absent (correct — the model types it InvoiceUnitArnString, an invoice-unit ARN, not an account), and the handler already refuses the request whole and reports no profiles. Only the set that decides WHEN that branch is reached is wrong.

Conflict a fixer must resolve, not ignore: open behavioral issue 20261128T191214Z-invoicing-batchgetinvoiceprofile-still-refuses-the-caller-s-own-account.md (check invoicing.batch-get-invoice-profile-unlinked-account-rejected) asserts the OPPOSITE direction for the same operation — that a request naming only the signed-for account must be answered 200 — and the unconditional insert at state.rs:624 is the edit that satisfies it. That issue does not cover this one and is not its owner (this divergence's replay report carries owned_by: []). This wire recording is what AWS actually answered for the step, so the two cannot both be satisfied by admitting the signing identity for free: whatever rule is chosen must refuse an account the organization does not link, with the 403 status, the AccessDeniedException code and the message template above, and must make this fixture's step pass.

Traces: invoicing-batch-get-invoice-profile#task#1 (expected 403 AccessDeniedException, got 200 with Profiles). Components: services/service-com-amazonaws-invoicing-invoicing/src/state.rs:620-634 (accounts_the_requester_may_read; the unconditional ::engine::emulator_account_id() insert is line 624, and the doc comment at lines 587-599 states the own-account admission as a premise); services/service-com-amazonaws-invoicing-invoicing/src/ops/batch_get_invoice_profile.rs:187-196 (the refusal branch over that set, skipped for the admitted id) and lines 15-18 (the module doc asserting the same premise); services/service-com-amazonaws-invoicing-invoicing/src/state.rs not_authorized_for_account (renders the recorded message template correctly, simply never reached).

## Evidence
Fixture invoicing-batch-get-invoice-profile, step task#1, operation BatchGetInvoiceProfile, service invoicing, verdict mismatch; divergence_key service=invoicing|BatchGetInvoiceProfile|status=403->200|keys=$.__type,$.message,status; affected: invoicing-batch-get-invoice-profile#task#1 (1 step in cluster); owned_by: [] and stub_path: "" (not covered by any key-carrying open issue, not blocked by a stub).

Replay detail, verbatim:
  status: expected 403, got 200
  $.__type: missing (expected 'AccessDeniedException', got None)
  $.message: missing (expected 'Account 000000000000 is not authorized to access resources for account 000000000000', got None)

Expected (recorded AWS response): HTTP 403, error code AccessDeniedException (modeled httpError 403, awsQueryError InvoicingAccessDenied), message "Account {requesterAccountId} is not authorized to access resources for account {refusedAccountId}" — fixed text "Account " / " is not authorized to access resources for account "; both ids substituted (caller identity; first unreadable id from AccountIds in request order). The two ids render identically in this recording because the refused account is the caller's own; those literal digits are a per-environment value, not a requirement. No profiles reported.
Actual (emulator): HTTP 200 with a Profiles array and no __type/message members.

Run summary: trace_set simparity-wire-aws-v1, emulator_up true, 46 steps total, 44 passed, 2 mismatched, 0 errored, 0 blocked, score 95.7%, divergence_count 2. The other divergence (ListInvoiceSummaries) is owned by open issue 20261109T113852Z-invoicing-listinvoicesummaries-refuses-a-filtered-query-with-validationexception-instead.md and is not refiled here.

Model evidence: smithy_query query=operation operation=BatchGetInvoiceProfile on services/service-com-amazonaws-invoicing-invoicing/smithy-model/com-amazonaws-invoicing-invoicing.json — input {AccountIds: AccountIdList @required @length(1..1000)}, output {Profiles: ProfileList}, errors AccessDeniedException(403, InvoicingAccessDenied) / InternalServerException(500) / ResourceNotFoundException(404) / ThrottlingException(429) / ValidationException(400), readonly. The model states the linked-account requirement in the operation's documentation and states no exemption for the signing account.

Code evidence: services/service-com-amazonaws-invoicing-invoicing/src/state.rs:620-634 — accounts_the_requester_may_read() inserts ::engine::emulator_account_id() (line 624) before walking live_invoice_units(), so the signed-for account is always a member; services/service-com-amazonaws-invoicing-invoicing/src/ops/batch_get_invoice_profile.rs:187-196 — the AccessDeniedException branch fires only for a requested id missing from that set, hence never for the admitted id, and control falls through to the Ok(...) profile synthesis at lines 198-205.

## Steps to Reproduce
1. git_clone() and boot the emulator built from the checkout.
2. Replay wire fixture invoicing-batch-get-invoice-profile, step task#1 — the BatchGetInvoiceProfile call whose AccountIds name an account the organization does not link (here, the account the request is signed for).
3. Observe the emulator's response: HTTP 200 with a Profiles list containing an entry whose AccountId is the requested account, and no __type or message member.
4. Compare with the recorded AWS response for that step: HTTP 403, __type AccessDeniedException, message "Account {requesterAccountId} is not authorized to access resources for account {requestedAccountId}", and no profiles.
5. Equivalently, against a freshly booted emulator with no invoice unit stored (so no InvoiceReceiver and no rule LinkedAccounts name any account): call BatchGetInvoiceProfile with AccountIds naming only the account the emulator authenticates the caller as. AWS refuses the request whole with 403 AccessDeniedException; the emulator answers 200 with a synthesized profile.
6. Re-replay invoicing-batch-get-invoice-profile#task#1 after the fix to confirm the step passes, and re-run behavioral check invoicing.batch-get-invoice-profile-unlinked-account-rejected (open issue 20261128T191214Z) so the authorization rule chosen satisfies both the wire recording and the refusal-by-name requirement.
