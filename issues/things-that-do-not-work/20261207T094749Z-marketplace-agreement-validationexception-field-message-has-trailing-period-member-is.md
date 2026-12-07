Issue-Source: trace-sweep-divergence
Issue-Trace: marketplace-agreement-validation-error-paths
Issue-Step: task#2
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: marketplace-agreement-validation-error-paths
Issue-Shape-Id: com.amazonaws.marketplaceagreement#AWSMPCommerceService_v20200301
Issue-Key: marketplace-agreement|ListAgreementCancellationRequests|4xx->4xx|$.fields[name="partyType"].message
Issue-Commit: 8592c4bdc4062f5479383fefc2926e5b9523c508

# ValidationException field message has trailing period: 'Member is invalid.' instead of 'Member is invalid'

> _Note: this issue was identified against the code base at commit `8592c4bdc4062f5479383fefc2926e5b9523c508`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListAgreementCancellationRequests

## Description
Single cause (Cause 1 of 1): the emulator's per-field validation message for AWS Marketplace Agreement Service is punctuated differently from AWS's, so the string inside ValidationException.fields[].message does not match byte-for-byte.

AWS: Smithy model com.amazonaws.marketplaceagreement — ListAgreementCancellationRequests declares error ValidationException (errorKind client, httpError 400). ValidationException carries members requestId, message, reason and fields:ValidationExceptionFieldList; ValidationExceptionField has required members name (the offending input member's name) and message (doc: "See applicable actions."). ListAgreementCancellationRequestsInput.partyType is @required with @length min 1 / max 32 and @pattern ^[A-Za-z]+$, so a missing or constraint-violating partyType is exactly the input that must surface as a ValidationException field entry. The model does not state the message's literal text, so for the wording this is RECORDED BEHAVIOR ONLY: the recorded AWS response returns HTTP 400 with a fields entry whose name is the offending member (here "partyType") and whose message is the fixed text 'Member is invalid' — no terminating period. Within that message the fixed text is the whole string 'Member is invalid'; nothing in it is derived from the request or from state. The variable part of the record is the sibling 'name' value, which is the input member name taken from the request ("partyType" in this step).

Emulator: replay of the recorded step returns the correct HTTP status (400) and the correct field name, but the field's message is 'Member is invalid.' — the emulator emits the same sentence with an extra trailing '.' appended. Replay detail: $.fields[name="partyType"].message: value_mismatch (expected 'Member is invalid', got 'Member is invalid.').

Why: ValidationException.fields[].message is a requirement, not a cosmetic string. Clients and SDK-based test suites that key remediation or assertions off the exact per-field message text (equality comparison, or mapping a known message to a user-facing hint) silently stop matching, because every field message the emulator produces carries one character AWS does not send. The status and error shape look right, so the breakage is invisible until a client string-compares — and a client that logs or displays the message renders punctuation AWS never emits.

Fix: this belongs in the marketplace-agreement validation layer that builds ValidationExceptionField entries for ListAgreementCancellationRequests (the shared constraint-violation-to-ValidationExceptionField mapper, not the operation handler's business logic): the per-member message template must be the bare sentence 'Member is invalid' with no terminating punctuation, and the same template should be audited for every member of this input (partyType, agreementId, status, agreementType, catalog, maxResults, nextToken) and for the service's other operations that reuse the same mapper, since the stray period almost certainly comes from one shared format string rather than from this one operation.

Traces: marketplace-agreement-validation-error-paths step task#2 (ListAgreementCancellationRequests, expected 400 / actual 400, diverging key $.fields[name="partyType"].message).

## Evidence
Fixture: marketplace-agreement-validation-error-paths, step task#2, operation ListAgreementCancellationRequests, service marketplace-agreement.
Verdict: mismatch. Expected HTTP status 400, actual HTTP status 400 (status agrees).
Diverging key: $.fields[name="partyType"].message
  Expected (recorded AWS): "Member is invalid"
  Actual (emulator):       "Member is invalid."
Replay detail verbatim: $.fields[name="partyType"].message: value_mismatch (expected 'Member is invalid', got 'Member is invalid.')
Divergence key: service=marketplace-agreement|ListAgreementCancellationRequests|status=400->400|keys=$.fields[name="partyType"].message
Affected cluster members (1): marketplace-agreement-validation-error-paths#task#2
Model grounding: Smithy com.amazonaws.marketplaceagreement — ListAgreementCancellationRequests errors include ValidationException (httpError 400); ValidationExceptionField.name and .message are both @required BoundedString (@length 1..4096, @pattern ^(.)+$); ListAgreementCancellationRequestsInput.partyType is @required, @length 1..32, @pattern ^[A-Za-z]+$. The exact message wording is not modeled, so the expected literal is taken from the recorded response.
No stub_path and no owned_by on this cluster: it is not blocked by an unimplemented operation and no open issue carries its replay key (list_existing_issues for 'marketplace-agreement' returns nothing).

## Steps to Reproduce
1. Clone the repo and boot the emulator built from it.
2. Replay the wire fixture corpus (trace set simparity-wire-aws-v1) — or replay just fixture marketplace-agreement-validation-error-paths, step task#2.
3. That step issues a ListAgreementCancellationRequests call against the marketplace-agreement endpoint whose partyType input member violates its modeled constraints (@required / @length 1..32 / @pattern ^[A-Za-z]+$), which AWS answers with HTTP 400 ValidationException.
4. Read the response body's fields list and locate the entry whose name is "partyType".
5. Compare that entry's message against the recording: the recorded AWS value is the exact string "Member is invalid"; the emulator returns "Member is invalid." with a trailing period, so an exact-match assertion on the per-field message fails while the HTTP status and the field name both agree.
