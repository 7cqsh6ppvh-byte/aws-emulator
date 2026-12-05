Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: invoicing.batch-get-invoice-profile-unlinked-account-rejected
Issue-Shape-Id: com.amazonaws.invoicing#Invoicing
Issue-Key: invoicing|BatchGetInvoiceProfile|AccessDeniedException
Issue-Commit: b80ba5ea03df0baf60d2a32363ca8172e404f9c9

# BatchGetInvoiceProfile again refuses the caller's own account with 403 AccessDeniedException instead of returning its invoice profile

> _Note: this issue was identified against the code base at commit `b80ba5ea03df0baf60d2a32363ca8172e404f9c9`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
BatchGetInvoiceProfile

## Description
REOPENS 20261128T191214Z-invoicing-batchgetinvoiceprofile-still-refuses-the-caller-s-own-account.md: its fix left the call refused.

Cause 1 of 1: BatchGetInvoiceProfile refuses a request that names ONLY the caller's own account id with 403 AccessDeniedException, so a caller can never read its own invoice profile on a freshly booted emulator, and the operation's success path is unreachable. Failing check: invoicing.batch-get-invoice-profile-unlinked-account-rejected.

AWS: Smithy (services/service-com-amazonaws-invoicing-invoicing/smithy-model/com-amazonaws-invoicing-invoicing.json) models BatchGetInvoiceProfile as @readonly, input BatchGetInvoiceProfileRequest {AccountIds (AccountIdList, @length 1..1000) @required}, output BatchGetInvoiceProfileResponse {Profiles (ProfileList)}, errors AccessDeniedException (httpError 403), InternalServerException (500), ResourceNotFoundException (404), ThrottlingException (429), ValidationException (400); doc: "This gets the invoice profile associated with a set of accounts. The accounts must be linked accounts under the requester management account organization." The model states no rule that excludes the account the request is signed for, so recorded behavior only: the recording the check encodes shows (a) AccountIds=[<callerAccountId>], where <callerAccountId> is what sts:GetCallerIdentity reports, answered HTTP 200 with a Profiles entry whose AccountId is that same account; and (b) AccountIds=[<callerAccountId>, <a well-formed 12-digit account id outside the caller's organization>] refused HTTP 403, code AccessDeniedException, message "Account {callerAccountId} is not authorized to access resources for account {outsideAccountId}". In that message the FIXED text is "Account " and " is not authorized to access resources for account "; the first variable part is the account the caller authenticates as (from state/identity) and the second is the offending id taken from the request's AccountIds — never the caller's own id. The caller always reads itself; only an account the organization does not contain is refused, and it is the one named.

Emulator: the check's FIRST call, batch_get_invoice_profile(AccountIds=[<callerAccountId>]), is refused HTTP 403 AccessDeniedException with the caller's own account in BOTH variable slots of the message (this run: "Account 000000000000 is not authorized to access resources for account 000000000000" — the literal id is a per-environment value, not part of the requirement), and no Profiles member at all. The exception propagates out of the check, which is why the verdict is error rather than mismatch; the second (genuinely cross-account) call is never reached, so the negative half is unobservable too. The handler's readable-account set is still derived purely from stored invoice-unit configuration (an invoice unit's InvoiceReceiver plus every retained rule's LinkedAccounts), and the caller's identity admits nothing, so on empty state the caller is classified as an outsider and the request is refused WHOLE naming the caller instead of any offending account.

Why: a client relying on AWS's behavior cannot read its own invoice profile at all — the ordinary flow (resolve the current account with STS, then ask for its invoice profile) gets a hard, non-retryable 403 where AWS returns a profile, indistinguishable from a real permission failure. It also corrupts the denial signal: a request mixing the caller's own account with an account outside the organization is refused naming the CALLER, so a client parsing the message to learn which account it may not read is pointed at itself.

Fix: the operation's authorization decision — the readable-account set this handler consults in the service state, and the handler's refusal branch. The caller's own account must be readable by the caller unconditionally, in ADDITION to the accounts stored configurations link, while an account id the organization does not contain must still refuse the request WHOLE with 403 AccessDeniedException and the message template above, naming the FIRST such account in request order. The refusal's status, code and wording are already correct; only the membership rule deciding when the refusal is reached is wrong. Note the sibling fixed issue 20261129T172212Z-invoicing-batchgetinvoiceprofile-answers-200-for-an-account-outside-the.md: the fix must satisfy BOTH halves at once rather than trading one for the other.

Traces: invoicing.batch-get-invoice-profile-unlinked-account-rejected. Components involved: services/service-com-amazonaws-invoicing-invoicing/src/ops/batch_get_invoice_profile.rs:189-198 (the refusal branch over store.accounts_the_requester_may_read()); services/service-com-amazonaws-invoicing-invoicing/src/state.rs:587-631 (accounts_the_requester_may_read, whose doc comment still asserts that an identity "admits no account, not even the one it authenticates as").

## Evidence
Behavioral check invoicing.batch-get-invoice-profile-unlinked-account-rejected, verdict error:

  botocore.errorfactory.AccessDeniedException: An error occurred (AccessDeniedException) when calling the BatchGetInvoiceProfile operation: Account 000000000000 is not authorized to access resources for account 000000000000

Raised by the check's FIRST call, invoicing.batch_get_invoice_profile(AccountIds=[<callerAccountId>]), with <callerAccountId> = sts.get_caller_identity()["Account"].

Expected (AWS, as the check encodes the recording):
  - AccountIds=[<callerAccountId>] -> HTTP 200, Profiles contains an entry with AccountId == <callerAccountId>.
  - AccountIds=[<callerAccountId>, <outsideAccountId>] -> HTTP 403, code AccessDeniedException, message "Account {callerAccountId} is not authorized to access resources for account {outsideAccountId}" (second variable part = the id from the request the caller may not read).

Actual (emulator):
  - AccountIds=[<callerAccountId>] -> HTTP 403 AccessDeniedException, message "Account {callerAccountId} is not authorized to access resources for account {callerAccountId}", no Profiles member. The second call is never made.

Model evidence (smithy_query operation=BatchGetInvoiceProfile): input AccountIds @required @length 1..1000; output Profiles (ProfileList); AccessDeniedException httpError 403; operation @readonly. Nothing in the model excludes the signed-for account from the answerable set.

Code evidence: services/service-com-amazonaws-invoicing-invoicing/src/ops/batch_get_invoice_profile.rs:189-198 refuses whole as soon as any requested id is absent from store.accounts_the_requester_may_read(); services/service-com-amazonaws-invoicing-invoicing/src/state.rs:620-631 builds that set only from live invoice units' invoice_receiver and rule.linked_accounts, so empty state yields an empty set.

Direction of drift: identical to fixed issue 20261128T191214Z-invoicing-batchgetinvoiceprofile-still-refuses-the-caller-s-own-account.md (itself a reopen of 20261119T025521Z-... and 20261108T050356Z-...); the refusal is still in place.

## Steps to Reproduce
1. git_clone() and boot the emulator built from the checkout (default, empty invoicing state: no invoice unit naming the caller's account as InvoiceReceiver or in a rule's LinkedAccounts).
2. Resolve the caller's account id: sts get-caller-identity -> Account.
3. Call BatchGetInvoiceProfile with AccountIds=[<that account id>]. Observe HTTP 403 AccessDeniedException with message "Account <id> is not authorized to access resources for account <id>" and no Profiles member. AWS answers HTTP 200 with a Profiles entry whose AccountId is that account.
4. Call BatchGetInvoiceProfile with AccountIds=[<that account id>, "111111111111"]. AWS refuses HTTP 403 with message "Account <callerId> is not authorized to access resources for account 111111111111"; the emulator refuses naming the caller's own id instead of the outside one.
5. Equivalently, replay behavioral check invoicing.batch-get-invoice-profile-unlinked-account-rejected: it errors out on its first call.
