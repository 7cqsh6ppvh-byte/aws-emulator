Issue-Source: trace-sweep-divergence
Issue-Trace: sesv2-custom-verification-email-template-create-rejected-and-list-page-size
Issue-Step: task#3
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: sesv2-custom-verification-email-template-create-rejected-and-list-page-size
Issue-Shape-Id: com.amazonaws.sesv2#SimpleEmailService_v2
Issue-Key: sesv2|ListCustomVerificationEmailTemplates|4xx->4xx|$.message
Issue-Commit: 69864d76065b94d23bf2da6f002c52f2ac147e99

# sesv2 ListCustomVerificationEmailTemplates page-size refusal re-words the BadRequestException message

> _Note: this issue was identified against the code base at commit `69864d76065b94d23bf2da6f002c52f2ac147e99`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListCustomVerificationEmailTemplates

## Description
One cause.

Cause 1 of 1: ListCustomVerificationEmailTemplates rejects an out-of-range PageSize with the right status and error type but the wrong message text — it substitutes a self-authored, value-interpolating sentence for AWS's fixed sentence.

AWS: Smithy ListCustomVerificationEmailTemplates takes PageSize (httpQuery 'PageSize', target com.amazonaws.sesv2#MaxItems, an unconstrained integer — the 1..50 range is service-side, not modeled) and declares errors BadRequestException (client, httpError 400, member 'message' of ErrorMessage; doc: "The input you provided is invalid.") and TooManyRequestsException (429); http binding GET /v2/email/custom-verification-email-templates. A PageSize outside the supported range is refused HTTP 400 BadRequestException whose message is the fixed text 'The page size must be between 1 and 50' — the whole sentence is fixed text: it has NO variable parts, it does not echo the submitted PageSize, and it has no trailing period. The recording shows the same message for every out-of-range PageSize in the cluster, which is what makes it fixed rather than templated.

Emulator: the status (400) and the error type are right, but the message body is 'PageSize 0 is outside the supported range of 1 to 50.' — different wording, a trailing period AWS does not emit, and the submitted PageSize interpolated into the text. The replay reports '$.message: value_mismatch (expected \'The page size must be between 1 and 50\', got \'PageSize 0 is outside the supported range of 1 to 50.\')' for both affected steps of the cluster.

Why: the error message is part of the API contract. A client that matches on the SES sentence (log scrapers, user-facing error surfacing, retry/branch logic keyed on the message, recorded-response assertions in SDK tests) does not recognize the emulator's text, so an input error that AWS reports in a recognizable way is reported in a way nothing downstream can match. Because the emulator interpolates the request value, every out-of-range PageSize produces a DIFFERENT message where AWS produces one constant string, so even a client that learns the emulator's wording cannot match it generically.

Fix: the ListCustomVerificationEmailTemplates handler's PageSize validation — the place that builds the BadRequestException must emit the constant SES sentence rather than formatting the received value and the bounds into a message. If that bounds check is shared with other paged SESv2 list operations, the constant belongs with the shared validator so the other list paths keep their own AWS wording.

Traces: fixture sesv2-custom-verification-email-template-create-rejected-and-list-page-size, steps task#3 and task#4 (one cluster, divergence_key service=sesv2|ListCustomVerificationEmailTemplates|status=400->400|keys=$.message).

Not covered by any open issue: no open sesv2 issue carries this replay key (the cluster's owned_by is empty). The nearest open issues concern different surfaces — 20261118T223027Z-sesv2-8-net-new-causes-the-smtp-submission.md covers SMTP submission and seven contact-list/identity/template/tenant validations, and 20261127T121249Z-sesv2-sts-sesv2-createtenantresourceassociation-re-words-the-malformed-resourcearn-badrequestexception.md covers a re-worded BadRequestException on CreateTenantResourceAssociation; neither mentions ListCustomVerificationEmailTemplates or PageSize.

## Evidence
Wire corpus simparity-wire-aws-v1 replayed against the emulator: 396 steps, 351 passed, 45 mismatched, score 88.6%, emulator_up true (/__admin/health answered 200).

Cluster (verdict mismatch, expected_status 400, actual_status 400, owned_by empty, stub_path empty):
  fixture sesv2-custom-verification-email-template-create-rejected-and-list-page-size, step task#3 (also affected: task#4)
  detail: $.message: value_mismatch (expected 'The page size must be between 1 and 50', got 'PageSize 0 is outside the supported range of 1 to 50.')

Expected (AWS): HTTP 400, BadRequestException, message exactly 'The page size must be between 1 and 50' — entirely fixed text, no value from the request, no trailing period.
Actual (emulator): HTTP 400, BadRequestException, message 'PageSize 0 is outside the supported range of 1 to 50.' — the '0' is the PageSize taken from the request (a per-request value, not part of AWS's template) and the wording plus the trailing period differ from AWS's sentence.

Status and error type agree; the message text is the sole divergence, and it diverges for every out-of-range PageSize in the cluster.

Model evidence (smithy_query on services/service-com-amazonaws-sesv2-simpleemailservice-v2/smithy-model/com-amazonaws-sesv2-simpleemailservice-v2.json): ListCustomVerificationEmailTemplates input PageSize -> MaxItems via httpQuery 'PageSize'; MaxItems is a plain integer with no @range constraint; errors BadRequestException (httpError 400) and TooManyRequestsException (429).

## Steps to Reproduce
1. Build and boot the emulator from this checkout.
2. Replay fixture 'sesv2-custom-verification-email-template-create-rejected-and-list-page-size' and watch steps task#3 and task#4.
3. Equivalently by hand: call ListCustomVerificationEmailTemplates with a PageSize outside 1..50 (e.g. GET /v2/email/custom-verification-email-templates?PageSize=0, and again with a PageSize above 50).
4. Observe HTTP 400 BadRequestException with message 'PageSize 0 is outside the supported range of 1 to 50.' (the submitted value interpolated, trailing period).
5. Expected in each case: HTTP 400 BadRequestException with the constant message 'The page size must be between 1 and 50' — identical text for every out-of-range PageSize, no echoed request value, no trailing period.
6. A PageSize inside 1..50 must continue to return 200 with the template list, as it does today.
