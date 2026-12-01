Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: invoicing.batch-get-invoice-profile-unlinked-account-rejected
Issue-Shape-Id: com.amazonaws.invoicing#Invoicing
Issue-Key: invoicing|BatchGetInvoiceProfile|AccessDeniedException
Issue-Commit: fd558399209099a6542b89310cf6ea7245b1f252

# BatchGetInvoiceProfile still refuses the caller's own account with 403 AccessDeniedException instead of returning its invoice profile

> _Note: this issue was identified against the code base at commit `fd558399209099a6542b89310cf6ea7245b1f252`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
BatchGetInvoiceProfile

## Description
REOPENS 20261119T025521Z-invoicing-batchgetinvoiceprofile-refuses-the-caller-s-own-account-with.md: its fix left the call refused.

Cause 1 of 1: `BatchGetInvoiceProfile` refuses a request that names ONLY the caller's own account id with 403 `AccessDeniedException`, so the caller cannot read its own invoice profile unless some stored invoice-unit configuration happens to name that account. Failing check: invoicing.batch-get-invoice-profile-unlinked-account-rejected.

AWS: the Smithy model documents the operation as "This gets the invoice profile associated with a set of accounts. The accounts must be linked accounts under the requester management account organization"; input `AccountIds` (AccountIdList, @length 1..1000) required; output `Profiles` (ProfileList); modeled errors `AccessDeniedException` (HTTP 403), `InternalServerException` (500), `ResourceNotFoundException` (404), `ThrottlingException` (429), `ValidationException` (400) (smithy_query operation=BatchGetInvoiceProfile, model services/service-com-amazonaws-invoicing-invoicing/smithy-model/com-amazonaws-invoicing-invoicing.json). The model says nothing that excludes the caller's own account from the set it may be answered for — recorded behavior only: the recording shows a request naming only the account `sts:GetCallerIdentity` reports answering HTTP 200 with a `Profiles` entry whose `AccountId` is that same account; a request that ADDS a well-formed 12-digit account id outside the caller's organization is refused HTTP 403 `AccessDeniedException` with message "Account {callerAccountId} is not authorized to access resources for account {outsideAccountId}". In that message the fixed text is "Account " and " is not authorized to access resources for account "; the first variable part is the account the caller authenticates as (state), the second is the offending account id taken from the request's `AccountIds`. So: the caller always reads itself; only an account the caller's organization does not contain is refused, and it is named in the message.

Emulator: the own-account request is refused. The check's FIRST call, `batch_get_invoice_profile(AccountIds=[<callerAccountId>])`, raises 403 `AccessDeniedException` with a message naming the caller's own account in BOTH variable slots (in this run "Account 000000000000 is not authorized to access resources for account 000000000000" — the literal id is a per-environment value, not part of the requirement). The handler derives its readable-account set purely from stored invoice-unit configurations (`InvoiceReceiver` and an invoice-unit rule's `LinkedAccounts`), and the caller's own identity admits nothing, so on a freshly booted emulator with no invoice unit the caller is treated as an outsider and the whole request is refused with zero profiles. The positive half of the behavior is therefore unreachable and the negative half is unobservable too: the refusal fires on the caller's own id before any genuinely outside id in the same `AccountIds` list is examined, so the message names the caller rather than the offending account.

Why: a client relying on AWS's behavior cannot read its own invoice profile at all. The ordinary single-account use — resolve the current account with STS, then ask for its invoice profile — gets a hard 403 where AWS returns a profile, indistinguishable from a real permission failure, with no path to the data. It also corrupts the denial signal in the other direction: a request mixing the caller's own account with an account outside the organization is refused naming the CALLER's account, so a client that parses the message to learn which account it may not read is pointed at itself.

Fix: the operation's authorization decision — the readable-account set in the service state that this handler consults, and the handler's refusal branch. The caller's own account must be readable by the caller unconditionally, in ADDITION to the accounts stored configurations link, while an account id the organization does not contain must still refuse the request WHOLE with 403 and the message template above, naming the FIRST such account in request order. The refusal's status, code and wording are already right; only the membership rule deciding when it is reached is wrong.

Traces: invoicing.batch-get-invoice-profile-unlinked-account-rejected. Components involved: services/service-com-amazonaws-invoicing-invoicing/src/ops/batch_get_invoice_profile.rs:187-196 (the refusal branch over `store.accounts_the_requester_may_read()`); services/service-com-amazonaws-invoicing-invoicing/src/state.rs:587-630 (`accounts_the_requester_may_read`, whose own doc comment states that the account a request is signed for is "not a linked account" and so "the requester's own identity grants it no access either").

## Evidence
Check `invoicing.batch-get-invoice-profile-unlinked-account-rejected`, verdict error:

  botocore.errorfactory.AccessDeniedException: An error occurred (AccessDeniedException) when calling the BatchGetInvoiceProfile operation: Account 000000000000 is not authorized to access resources for account 000000000000

Raised by the check's first call, `invoicing.batch_get_invoice_profile(AccountIds=[<callerAccountId>])`, where `<callerAccountId>` comes from `sts.get_caller_identity()["Account"]`.

Expected (AWS, per the recording the check encodes):
  - `AccountIds=[<callerAccountId>]` -> HTTP 200, `Profiles` contains an entry with `AccountId == <callerAccountId>`.
  - `AccountIds=[<callerAccountId>, "111111111111"]` -> HTTP 403, code `AccessDeniedException`, message "Account {callerAccountId} is not authorized to access resources for account 111111111111" (second variable part = the id from the request the caller may not read).

Actual (emulator):
  - `AccountIds=[<callerAccountId>]` -> HTTP 403 `AccessDeniedException`, message "Account {callerAccountId} is not authorized to access resources for account {callerAccountId}", no `Profiles` at all. The second call is never reached.

Direction of drift: this is the same divergence as fixed issue 20261119T025521Z-invoicing-batchgetinvoiceprofile-refuses-the-caller-s-own-account-with.md (itself a reopen of 20261108T050356Z-...-answers-the-requester-s-own-account-instead.md). The readable-account set still admits nothing from the caller's identity, so both halves do not hold at once: the caller must read itself AND an account outside the organization must be refused by name.

## Steps to Reproduce
1. Boot the emulator with no invoice unit stored that names the caller's account as an `InvoiceReceiver` or in an invoice-unit rule's `LinkedAccounts` (the default, empty state).
2. Resolve the caller's account id: `sts get-caller-identity` -> `Account`.
3. Call `BatchGetInvoiceProfile` with `AccountIds=[<that account id>]`. Observe HTTP 403 `AccessDeniedException`, message "Account <id> is not authorized to access resources for account <id>". AWS answers HTTP 200 with a `Profiles` entry whose `AccountId` is that account.
4. Call `BatchGetInvoiceProfile` with `AccountIds=[<that account id>, "111111111111"]`. AWS refuses HTTP 403 with message "Account <callerId> is not authorized to access resources for account 111111111111"; the emulator refuses naming the caller's own id instead of the outside one.
