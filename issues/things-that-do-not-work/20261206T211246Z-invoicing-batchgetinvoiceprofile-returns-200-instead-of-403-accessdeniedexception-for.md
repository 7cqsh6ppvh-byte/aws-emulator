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
Issue-Commit: e9841b3990296f412a0065820fed9483361ccfae

# BatchGetInvoiceProfile returns 200 instead of 403 AccessDeniedException for an unauthorized account id

> _Note: this issue was identified against the code base at commit `e9841b3990296f412a0065820fed9483361ccfae`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
BatchGetInvoiceProfile

## Description
Cause 1 of 1: BatchGetInvoiceProfile does not perform the cross-account authorization check, so a request for an account id the caller may not read is answered successfully instead of being denied.

AWS: BatchGetInvoiceProfile takes a required AccountIds list (Smithy: BatchGetInvoiceProfile.AccountIds -> AccountIdList, @required, @length min 1 max 1000, member AccountIdString @pattern ^\d{12}$) and models AccessDeniedException as a client error with @httpError 403 (Smithy: com.amazonaws.invoicing#AccessDeniedException, errorKind client, httpError 403, member `message` -> BasicString @length 0..1024; doc "You don't have sufficient access to perform this action."). When the caller is not authorized to read the invoice profile of a requested account, AWS fails the whole call with HTTP 403 and an Invoicing-protocol JSON error body carrying __type "AccessDeniedException" and a message of the form "Account <caller-account-id> is not authorized to access resources for account <requested-account-id>". The fixed text of that message is "Account " ... " is not authorized to access resources for account "; the two 12-digit ids are variable parts taken from the caller's identity and from the AccountIds entry in the request (the recording happens to show 000000000000 for both because the emulator's default account equals the requested one in that run — the literal zeros are not part of the requirement).

Emulator: the replayed step got HTTP 200 with a success body. Neither `$.__type` nor `$.message` was present at all (replay detail: "status: expected 403, got 200"; "$.__type: missing (expected 'AccessDeniedException', got None)"; "$.message: missing (expected 'Account 000000000000 is not authorized to access resources for account 000000000000', got None)"). So the operation is implemented as an unconditional read: it never evaluates whether the caller may read the requested account's profile and never raises the modeled AccessDeniedException.

Why: a client relying on AWS's behavior treats this call as an authorization boundary. Against AWS the SDK raises AccessDeniedException (403) and the caller takes its denied/escalate path; against the emulator the same call returns 200, so negative-path tests of permission handling pass vacuously, and the caller proceeds as if it had been granted invoice-profile data for an account it cannot read. Any code that distinguishes 403 from 404/400 (retry classification, IAM-failure surfacing) is exercised on the wrong branch.

Fix: belongs in the BatchGetInvoiceProfile handler of the invoicing service (its authorization/caller-identity check, which must run before the profile lookup and response serialization). The handler must compare each requested AccountIds entry against the caller's authorization, and on failure emit the modeled AccessDeniedException with HTTP status 403 and the error body shape the Invoicing protocol uses (__type "AccessDeniedException" plus `message`), rather than falling through to a 200 Profiles response.

Traces: fixture invoicing-batch-get-invoice-profile, step task#1 (expected 403 AccessDeniedException, got 200).

Note: the other invoicing divergence in this replay (ListInvoiceSummaries, fixture invoicing-list-invoice-summaries-and-pdf step task#2) is already owned by open issue 20261109T113852Z-invoicing-listinvoicesummaries-refuses-a-filtered-query-with-validationexception-instead.md and is not re-filed here; it is a separate root cause from this missing authorization check.

## Evidence
Replay of fixture invoicing-batch-get-invoice-profile, step task#1 (trace set simparity-wire-aws-v1), verdict mismatch, divergence_key service=invoicing|BatchGetInvoiceProfile|status=403->200|keys=$.__type,$.message,status

Expected (recorded AWS response): HTTP 403; $.__type = "AccessDeniedException"; $.message = "Account 000000000000 is not authorized to access resources for account 000000000000" — fixed text "Account <id> is not authorized to access resources for account <id>", with both 12-digit ids supplied by caller identity and request.

Actual (emulator): HTTP 200; $.__type absent; $.message absent (success body returned instead of the modeled error).

## Steps to Reproduce
1. Boot the emulator from this checkout (data listener on the recorded invoicing endpoint).
2. Replay wire fixture invoicing-batch-get-invoice-profile; the diverging step is task#1 — a BatchGetInvoiceProfile call whose AccountIds names an account the caller is not authorized to read.
3. Observe the emulator answers HTTP 200 with a Profiles payload, while the recording has HTTP 403 with __type "AccessDeniedException" and the "Account <caller-id> is not authorized to access resources for account <requested-id>" message.
4. Equivalent by hand: POST the BatchGetInvoiceProfile operation with an AccountIds entry for a non-authorized 12-digit account id and compare the status and error body against the recorded 403.
