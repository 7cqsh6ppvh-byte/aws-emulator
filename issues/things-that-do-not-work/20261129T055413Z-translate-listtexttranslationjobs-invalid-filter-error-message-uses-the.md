Issue-Source: trace-sweep-divergence
Issue-Trace: translate-text-translation-job-errors
Issue-Step: task#6
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: translate-text-translation-job-errors
Issue-Shape-Id: com.amazonaws.translate#AWSShineFrontendService_20170701
Issue-Key: translate|ListTextTranslationJobs|4xx->4xx|$.Message
Issue-Commit: 9abeaa4bce3f1711f44e3003477813dc19d8241c

# Translate ListTextTranslationJobs invalid-filter error message uses the Smithy doc sentence instead of AWS wording

> _Note: this issue was identified against the code base at commit `9abeaa4bce3f1711f44e3003477813dc19d8241c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListTextTranslationJobs

## Description
One net-new cause.

Cause 1 of 1: ListTextTranslationJobs rejects an invalid job filter with the right HTTP status and error code but the wrong error message text (fixture translate-text-translation-job-errors, step task#6).

AWS: ListTextTranslationJobs is modelled with InvalidFilterException (Smithy: ListTextTranslationJobs errors = InternalServerException 500, InvalidFilterException 400 (client), InvalidRequestException 400, TooManyRequestsException 429; input member Filter targets TextTranslationJobFilter). When the supplied Filter cannot be honoured (for example a JobStatus/JobName/submitted-time combination the service does not accept), AWS answers HTTP 400 with the error code InvalidFilterException and the message 'Request failed due to invalid job filter.' — this is the AWS wording the recording shows for this error class, and it is entirely fixed text: it carries no name, id, value or limit interpolated from the request or from emulator state. The shape's modelled documentation string ('The filter specified for the operation is not valid. Specify a different filter.') is prose describing the exception, not the wire message AWS emits.

Emulator: replay of this step got HTTP 400 (matching) but $.Message = 'The filter specified for the operation is not valid. Specify a different filter.' instead of the expected 'Request failed due to invalid job filter.' The emulator is evidently emitting the Smithy @documentation sentence of InvalidFilterException as the runtime error message.

Why: clients and SDK-level test suites that branch on, log, or assert the error message for an invalid job filter see text that never appears in AWS. Message-based error handling and golden-output comparisons break, and the substitution is systematic rather than per-run, so anything built against the emulator's wording is wrong against the real service.

Fix: the ListTextTranslationJobs handler's filter-validation path in the translate service crate — the InvalidFilterException construction must carry AWS's fixed message text 'Request failed due to invalid job filter.' rather than reusing the modelled documentation string. If other translate error paths are built the same way (doc string reused as message), the shared error-construction helper is the right place to correct it.

Traces: translate-text-translation-job-errors#task#6 (expected $.Message 'Request failed due to invalid job filter.', got 'The filter specified for the operation is not valid. Specify a different filter.'; expected status 400, actual 400).

Related but not covering this: open issue 20261128T151051Z-translate-translatedocument-unsupported-contenttype-error-message-does-not-match.md reports the same class of defect for TranslateDocument/ContentType; it does not carry this step's replay key and does not cover ListTextTranslationJobs.

## Evidence
Fixture translate-text-translation-job-errors, step task#6, operation ListTextTranslationJobs.
Expected: HTTP 400, $.Message = 'Request failed due to invalid job filter.'
Actual:   HTTP 400, $.Message = 'The filter specified for the operation is not valid. Specify a different filter.'
Divergence key: service=translate|ListTextTranslationJobs|status=400->400|keys=$.Message (verdict: mismatch).
Fixed vs variable text: the AWS message is 100% fixed text for this error class — no request value or state value is interpolated. The emulator's string is verbatim the Smithy @documentation of InvalidFilterException ('The filter specified for the operation is not valid. Specify a different filter.'), confirming the doc string is being used as the wire message.
Status (400) and error code (InvalidFilterException) matched; only the message diverged.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the wire corpus (trace set simparity-wire-aws-v1).
2. Replay fixture translate-text-translation-job-errors up to step task#6, which calls Translate ListTextTranslationJobs with a job Filter the service must reject.
3. Observe the response: HTTP 400 as expected, but the JSON body's Message field reads 'The filter specified for the operation is not valid. Specify a different filter.' where AWS returns 'Request failed due to invalid job filter.'
