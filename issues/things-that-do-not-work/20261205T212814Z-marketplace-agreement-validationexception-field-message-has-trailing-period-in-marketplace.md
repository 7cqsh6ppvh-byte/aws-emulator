Issue-Source: trace-sweep-divergence
Issue-Trace: marketplace-agreement-validation-error-paths
Issue-Step: task#2
Issue-Severity: LOW
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: marketplace-agreement-validation-error-paths
Issue-Shape-Id: com.amazonaws.marketplaceagreement#AWSMPCommerceService_v20200301
Issue-Key: marketplace-agreement|ListAgreementCancellationRequests|4xx->4xx|$.fields[name="partyType"].message
Issue-Commit: 4bb1beeef15089bdf8d91e4f1d1da7bfe1bbad93

# ValidationException field message has trailing period in marketplace-agreement validation errors

> _Note: this issue was identified against the code base at commit `4bb1beeef15089bdf8d91e4f1d1da7bfe1bbad93`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListAgreementCancellationRequests

## Description
One cause.

Cause 1 of 1: the per-field message inside ValidationException.fields is emitted with a trailing '.' that AWS does not send. Fixture marketplace-agreement-validation-error-paths, step task#2.

AWS: ListAgreementCancellationRequests takes a required `partyType` member constrained by Smithy to @length(min 1, max 32) and @pattern '^[A-Za-z]+$' (Smithy: ListAgreementCancellationRequests.partyType, target PartyType). A request violating that constraint is rejected with the modeled error ValidationException (Smithy: ValidationException, errorKind client, httpError 400), whose `fields` member is a list of ValidationExceptionField with required `name` and required `message` members (Smithy: ValidationExceptionField.name / .message, target BoundedString). For this error class the field entry's `name` is the offending member name taken from the request shape ('partyType' here) and the `message` is the fixed text 'Member is invalid' with NO terminating period; recorded behavior confirms the exact string 'Member is invalid'. The HTTP status (400) and the error code (ValidationException) are correct in the emulator; only the per-field message text differs.

Emulator: the replayed response carries status 400 and the same error shape, but $.fields[name="partyType"].message is 'Member is invalid.' — the fixed text plus a trailing period. Replay verdict: mismatch, detail "$.fields[name=\"partyType\"].message: value_mismatch (expected 'Member is invalid', got 'Member is invalid.')". The only variable part of this message template is the field `name` ('partyType', taken from the request member that failed); the message itself is entirely fixed text and must therefore match AWS byte for byte.

Why: clients and tests that branch on, log-match, or assert the per-field validation message compare it as a literal string. An extra terminating period makes an equality or regex check against AWS's wording fail, so code paths that classify which member was invalid behave differently against the emulator than against AWS, and recorded-response fixtures taken from AWS will never match.

Fix: the ValidationException construction/serialization for marketplace-agreement input validation — the shared validation-error builder that populates ValidationExceptionField.message for member constraint violations. Emit the fixed text 'Member is invalid' (no trailing punctuation) while keeping `name` sourced from the failing request member. Because the builder is shared, the same trailing period most likely affects every operation in this service that reports field-level validation errors, not just ListAgreementCancellationRequests.

Traces: marketplace-agreement-validation-error-paths#task#2 (ListAgreementCancellationRequests, invalid partyType).

## Evidence
Fixture marketplace-agreement-validation-error-paths, step task#2, operation ListAgreementCancellationRequests.
Expected status 400 / actual status 400 (status and error code ValidationException agree).
Expected $.fields[name="partyType"].message = 'Member is invalid'
Actual   $.fields[name="partyType"].message = 'Member is invalid.'
Replay detail: $.fields[name="partyType"].message: value_mismatch (expected 'Member is invalid', got 'Member is invalid.')
verdict=mismatch, divergence_key=service=marketplace-agreement|ListAgreementCancellationRequests|status=400->400|keys=$.fields[name="partyType"].message
Smithy (services/service-com-amazonaws-marketplaceagreement-awsmpcommerceservice-v20200301): ListAgreementCancellationRequests.partyType required, @length(1,32), @pattern ^[A-Za-z]+$; error ValidationException (client, 400) with fields: list<ValidationExceptionField{name,message}>.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the wire corpus (trace set simparity-wire-aws-v1).
2. Replay fixture marketplace-agreement-validation-error-paths, step task#2: call marketplace-agreement ListAgreementCancellationRequests with a partyType value that violates the modeled @pattern/@length constraint.
3. Observe the 400 ValidationException body: $.fields[0].name == 'partyType' and $.fields[0].message == 'Member is invalid.' instead of AWS's 'Member is invalid'.
