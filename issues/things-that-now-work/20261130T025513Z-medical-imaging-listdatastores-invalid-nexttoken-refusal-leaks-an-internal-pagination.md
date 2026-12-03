Issue-Source: trace-sweep-divergence
Issue-Trace: medical-imaging-list-datastores-validation-errors
Issue-Step: task#1
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: medical-imaging-list-datastores-validation-errors
Issue-Shape-Id: com.amazonaws.medicalimaging#AHIGatewayService
Issue-Key: medical-imaging|ListDatastores|4xx->4xx|$.message
Issue-Commit: 4eff60cc488985fc4d6052b502c103e479c07a01

# ListDatastores invalid-nextToken refusal leaks an internal pagination-decoder message instead of the AWS NextToken wording

> _Note: this issue was identified against the code base at commit `4eff60cc488985fc4d6052b502c103e479c07a01`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListDatastores

## Description
One cause.

Cause 1 of 1: ListDatastores refuses an undecodable nextToken with the emulator's internal pagination-decoder diagnostic rather than AWS's fixed invalid-NextToken message.

AWS: Smithy (com.amazonaws.medicalimaging#AHIGatewayService): ListDatastores is GET /datastore, paginated with inputToken/outputToken nextToken; nextToken targets NextToken with @length min 1 max 8192 and pattern ^\p{ASCII}{0,8192}$; the operation's modeled client errors are AccessDeniedException (403), ThrottlingException (429) and ValidationException (httpError 400). The model does not state the text used when a syntactically acceptable but non-decodable pagination token is supplied, so for the message this is recorded behavior only: the recorded response is HTTP 400 with message "Failed to perform requested operation due to invalid NextToken. Please try again." That message is entirely FIXED text — it interpolates nothing from the request or from service state (it does not echo the offending token, the operation name, or any internal structure). The recorded status (400) and the error class matched the emulator, so the error code itself is not at issue here; only the message diverges.

Emulator: answers HTTP 400 with message "Pagination token exception in operation 'ListDatastores': invalid payload wrapping schema 0". None of that is AWS wording: it is the emulator's own pagination-token decoder diagnostic, and it interpolates the operation name and an internal token-encoding/"wrapping schema" version number that has no counterpart in the AWS API.

Why: the error message is part of this API's contract on a refusal path clients hit routinely — a resumed listing whose saved token was truncated, re-encoded, carried across a region/datastore, or simply expired. A client (or an operator reading logs, or a test asserting on Error.Message) relying on AWS's behavior expects the stable sentence "Failed to perform requested operation due to invalid NextToken. Please try again.", whose explicit "Please try again" is what tells callers to drop the saved token and restart the scan from the first page. Instead it gets text naming an internal payload-wrapping schema, which (a) breaks any message match or user-facing surfacing of the refusal, (b) reads as an emulator/infrastructure bug rather than a bad-token condition, so retry-from-page-one logic is not triggered, and (c) leaks implementation detail of the emulator's token format into a response AWS never shaped that way.

Fix: the ListDatastores handler's nextToken validation path — where the opaque pagination token is decoded, the decoder's internal error must not be surfaced verbatim. Map any token-decode failure to the modeled 400 ValidationException-class refusal carrying the fixed AWS message above. Because the pagination-token codec is shared, the same mapping should cover every paginated medical-imaging operation that accepts nextToken (ListDatastores, ListImageSetVersions, ListDICOMImportJobs, SearchImageSets), not just this one.

Traces: fixture medical-imaging-list-datastores-validation-errors step task#1 (cluster of 1; the fixture's other validation steps passed, so only the invalid-NextToken message diverges). Not covered by any open issue: the open medical-imaging refusal-fidelity bundle (20261130T004410Z-medical-imaging-4-refusal-fidelity-defects-getimageset-serves.md) covers ListDatastores' maxResults @range violation wording, a different violation class in a different code path; the open SearchImageSets issue covers enum-value refusal wording; GetImageSetMetadata ChecksumType and the never-settling DICOM import job are unrelated.

## Evidence
Replay of fixture medical-imaging-list-datastores-validation-errors, step task#1 (operation ListDatastores, verdict mismatch):
  expected status: 400    actual status: 400 (status matches)
  divergence at $.message: value_mismatch
    expected: 'Failed to perform requested operation due to invalid NextToken. Please try again.'
    actual:   "Pagination token exception in operation 'ListDatastores': invalid payload wrapping schema 0"

Message anatomy:
  AWS's message is 100% fixed text — "Failed to perform requested operation due to invalid NextToken. Please try again." — with no request- or state-derived parts.
  The emulator's message is a template of its own: fixed text "Pagination token exception in operation '...': invalid payload wrapping schema <n>" with the operation name ('ListDatastores') taken from the request and <n> (0 here) an internal token-encoding version from emulator internals. Neither the operation name nor the schema number belongs in the response at all.

Model evidence (smithy_query, ListDatastores): input member nextToken -> httpQuery 'nextToken', target NextToken, @length {min 1, max 8192}, @pattern ^\p{ASCII}{0,8192}$; errors include ValidationException (errorKind client, httpError 400); paginated {inputToken: nextToken, outputToken: nextToken, pageSize: maxResults, items: datastoreSummaries}.

Other 37 steps of the corpus: 36 passed; the only other divergence (GetImageSetMetadata ChecksumType) is owned by an existing open issue and is not part of this report.

## Steps to Reproduce
Against the emulator's medical-imaging (AWS HealthImaging) endpoint:

1. Call ListDatastores with a nextToken value that satisfies the modeled constraints (1..8192 ASCII characters) but is not a token this service issued — e.g. GET /datastore?nextToken=not-a-real-token, or boto3 medicalimaging.list_datastores(nextToken='not-a-real-token').
2. Observe the refusal: HTTP 400 is returned (correct), but Error.Message is "Pagination token exception in operation 'ListDatastores': invalid payload wrapping schema 0".
3. AWS returns HTTP 400 with the fixed message "Failed to perform requested operation due to invalid NextToken. Please try again."
4. Replay fixture medical-imaging-list-datastores-validation-errors, step task#1, to confirm the fix.

Same check applies to the other paginated operations that accept nextToken (ListImageSetVersions, ListDICOMImportJobs, SearchImageSets): any corrupted/foreign token should yield the same AWS wording rather than the decoder's internal diagnostic.
