Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: medical-imaging.list-image-set-versions-unissued-next-token-rejected medical-imaging.search-image-sets-unissued-next-token-rejected
Issue-Shape-Id: com.amazonaws.medicalimaging#AHIGatewayService
Issue-Key: medical-imaging.list-image-set-versions-unissued-next-token-rejected|run#13|AssertionError|code == "ValidationException"
Issue-Key: medical-imaging.search-image-sets-unissued-next-token-rejected|run#13|AssertionError|code == "ValidationException"
Issue-Commit: 5a293a6ea6f9ca50fdc3656a90acd7c68fb296fc

# medical-imaging: ListImageSetVersions and SearchImageSets answer an unissued nextToken with the control-plane NextToken sentence instead of AWS's "Pagination token exception in operation '<Op>'" wording (2 causes)

> _Note: this issue was identified against the code base at commit `5a293a6ea6f9ca50fdc3656a90acd7c68fb296fc`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListImageSetVersions

## Description
Two causes, one per operation. Both are refusal-message defects on the invalid-pagination-token path of the HealthImaging image-set data plane: the emulator serves the generic control-plane NextToken sentence where AWS serves its data-plane pagination-token diagnostic. They share a code path (the crate's pagination-token decode -> ValidationException mapping), but each operation has its own message instance (the operation name is interpolated) and its own failing check, so both must be closed.

Related open issue, NOT a duplicate: 20261130T025513Z-medical-imaging-listdatastores-invalid-nexttoken-refusal-leaks-an-internal-pagination.md reports the OPPOSITE direction for ListDatastores (AWS there serves the fixed sentence "Failed to perform requested operation due to invalid NextToken. Please try again.") and recommends applying that mapping to "every paginated medical-imaging operation". That generalisation is what these two checks contradict: recorded AWS behaviour for the runtime-/data-plane listings is the "Pagination token exception ..." wording, so the two wordings must stay per-operation, not unified.

Cause 1 of 2: ListImageSetVersions honours no unissued token but words the refusal with the control-plane sentence.
Failing check: medical-imaging.list-image-set-versions-unissued-next-token-rejected
AWS: Smithy (com.amazonaws.medicalimaging#AHIGatewayService) ListImageSetVersions is POST /datastore/{datastoreId}/imageSet/{imageSetId}/listImageSetVersions on hostPrefix "runtime-", paginated {inputToken: nextToken, outputToken: nextToken, pageSize: maxResults, items: imageSetPropertiesList}; nextToken targets NextToken with @length min 1 max 8192 and @pattern ^\p{ASCII}{0,8192}$; modeled client errors include ValidationException (errorKind client, httpError 400). The model does not state the refusal text, so for the message this is recorded behavior only: the recorded refusal is error code ValidationException (HTTP 400) with a message whose FIXED text is "Pagination token exception in operation '" ... "': invalid payload wrapping schema " and whose VARIABLE parts are (a) the operation name, taken from the request's operation (ListImageSetVersions), and (b) the wrapping-schema number, which AWS reads out of the supplied token itself — the big-endian uint16 formed by the first two bytes of the base64-decoded token. Nothing from service state and no echo of the token appear in it. The status (400) and the error code (ValidationException) already match; only the message diverges.
Emulator: answers 400 ValidationException with the message "Failed to perform requested operation due to invalid NextToken. Please try again." — the ListDatastores/control-plane sentence, with no operation name and no schema number.
Why: a client that resumed a listing with a token that was truncated, re-encoded, carried across datastores or minted by another listing gets a refusal whose text does not match what AWS emits for this operation. Any message assertion, log scraper or user-facing surfacing keyed on the data-plane wording fails, and the schema number — which is AWS's statement of WHICH token encoding it read out of the caller's bytes, and so the only part of the refusal that distinguishes "token from a different paginator" from "token truncated" — is lost entirely.
Fix: the ListImageSetVersions handler's nextToken decode path and the shared pagination-token codec's error mapping in the medical-imaging crate: a token-decode failure on this operation must raise the 400 ValidationException whose message carries the operation name and the wrapping-schema value parsed from the token's first two bytes (big-endian), rather than falling back to the control-plane NextToken sentence.
Traces: behavioral check medical-imaging.list-image-set-versions-unissued-next-token-rejected (the check first lists two versions one per page, confirming the issued token still works after the refusal — only the refusal wording diverges).

Cause 2 of 2: SearchImageSets words the same refusal with the control-plane sentence.
Failing check: medical-imaging.search-image-sets-unissued-next-token-rejected
AWS: Smithy SearchImageSets is POST /datastore/{datastoreId}/searchImageSets on hostPrefix "runtime-", paginated {inputToken: nextToken, outputToken: nextToken, pageSize: maxResults, items: imageSetsMetadataSummaries}; nextToken targets NextToken with @length min 1 max 8192 and @pattern ^\p{ASCII}{0,8192}$; modeled client errors include ValidationException (httpError 400). Message is recorded behavior only, with the same anatomy as Cause 1: fixed text "Pagination token exception in operation '" + <operation name from the request, here SearchImageSets> + "': invalid payload wrapping schema " + <big-endian uint16 of the first two bytes of the base64-decoded token supplied by the caller>. Error code ValidationException, HTTP 400.
Emulator: answers 400 ValidationException with "Failed to perform requested operation due to invalid NextToken. Please try again.".
Why: identical client impact as Cause 1 on the most-used data-plane listing — a search resumed with a foreign or corrupted token is refused with text AWS never emits for SearchImageSets, so the refusal cannot be matched or explained, and the token-encoding information AWS gives is absent.
Fix: the SearchImageSets handler's nextToken decode path and the same shared pagination-token codec error mapping; keep the control-plane sentence for the control-plane listing (ListDatastores) rather than unifying the two wordings.
Traces: behavioral check medical-imaging.search-image-sets-unissued-next-token-rejected (the check verifies the issued token still pages the second of two image sets after the refusal; only the refusal wording diverges).

## Evidence
Behavioral suite replay, service heading ### medical-imaging (33/43 overall; medical-imaging 32/40).

[mismatch] medical-imaging.list-image-set-versions-unissued-next-token-rejected
  check_medical_imaging_list_image_set_versions_unissued_next_token_rejected.py line 356
  assertion: code == "ValidationException" and message.startswith("Pagination token exception in operation '") and message.endswith("': invalid payload wrapping schema <schema>")
  AssertionError: unissued nextToken answered ('ValidationException', 'Failed to perform requested operation due to invalid NextToken. Please try again.')

[mismatch] medical-imaging.search-image-sets-unissued-next-token-rejected
  check_medical_imaging_search_image_sets_unissued_next_token_rejected.py line 310
  same assertion, same actual:
  AssertionError: unissued nextToken answered ('ValidationException', 'Failed to perform requested operation due to invalid NextToken. Please try again.')

Expected vs actual (both operations):
  expected status 400, code ValidationException — MATCHES
  expected message template: "Pagination token exception in operation '<OperationName>': invalid payload wrapping schema <N>"
  actual message:            "Failed to perform requested operation due to invalid NextToken. Please try again."

Message anatomy (expected):
  FIXED text: "Pagination token exception in operation '" ... "': invalid payload wrapping schema "
  VARIABLE: <OperationName> = the operation being called (ListImageSetVersions / SearchImageSets); <N> = the wrapping-schema value AWS reads from the caller's token, i.e. the big-endian uint16 of the first two bytes of base64.b64decode(nextToken). The checks derive <N> from their own forged token rather than hard-coding it (struct.unpack(">H", base64.b64decode(token)[:2])[0]), so <N> is request-derived and must not be a constant in the emulator.

Model evidence (smithy_query, com-amazonaws-medicalimaging-ahigatewayservice):
  ListImageSetVersions: POST /datastore/{datastoreId}/imageSet/{imageSetId}/listImageSetVersions, hostPrefix runtime-, nextToken @httpQuery/@length 1..8192/@pattern ^\p{ASCII}{0,8192}$, errors include ValidationException (client, 400), paginated items imageSetPropertiesList.
  SearchImageSets: POST /datastore/{datastoreId}/searchImageSets, hostPrefix runtime-, nextToken @httpQuery/@length 1..8192/@pattern ^\p{ASCII}{0,8192}$, errors include ValidationException (client, 400), paginated items imageSetsMetadataSummaries.
  Neither operation's model states the refusal text; both recordings do.

Both checks confirm the surrounding pagination works: the token the emulator DID issue still returns the remaining page after the refusal, so the defect is confined to the refusal message.

## Steps to Reproduce
Against the emulator's medical-imaging (AWS HealthImaging) endpoint:

1. Create a data store, import DICOM instances, and let the image sets settle (as the checks do).
2. Cause 2 — SearchImageSets: call SearchImageSets(datastoreId=<ds>, searchCriteria={filters:[{operator:EQUAL, values:[{DICOMPatientId:<pid>}]}]}, maxResults=1) and confirm a nextToken is returned. Then call the same search again with nextToken="c2ltMnJlYWwtbmV2ZXItaXNzdWVk" (base64 of "sim2real-never-issued", a token this service never issued).
   Observed: 400 ValidationException, message "Failed to perform requested operation due to invalid NextToken. Please try again."
   AWS: 400 ValidationException, message "Pagination token exception in operation 'SearchImageSets': invalid payload wrapping schema <N>", where <N> is the big-endian uint16 of the first two decoded bytes of the supplied token.
3. Cause 1 — ListImageSetVersions: update one image set's metadata so it has two versions, call ListImageSetVersions(datastoreId=<ds>, imageSetId=<is>, maxResults=1) and confirm a nextToken is returned. Then repeat with nextToken="c2ltMnJlYWwtbmV2ZXItaXNzdWVk".
   Observed: the same control-plane sentence.
   AWS: "Pagination token exception in operation 'ListImageSetVersions': invalid payload wrapping schema <N>".
4. Re-check that ListDatastores keeps its own recorded wording ("Failed to perform requested operation due to invalid NextToken. Please try again.") — the two wordings are per-operation and must not be unified.
5. Re-replay behavioral checks medical-imaging.list-image-set-versions-unissued-next-token-rejected and medical-imaging.search-image-sets-unissued-next-token-rejected to confirm the fix.
