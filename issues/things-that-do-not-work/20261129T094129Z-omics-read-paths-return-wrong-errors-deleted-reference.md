Issue-Source: trace-sweep-divergence
Issue-Trace: omics-reference-reads-after-reference-store-deleted-not-found
Issue-Step: task#8
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: omics-reference-reads-after-reference-store-deleted-not-found omics-get-read-set-rejects-out-of-range-part-and-unknown-file
Issue-Shape-Id: com.amazonaws.omics#Omics
Issue-Key: omics|GetReferenceStore|4xx->2xx|$.message
Issue-Key: omics|GetReferenceStore|4xx->2xx|$headers.x-amzn-errortype
Issue-Key: omics|GetReferenceStore|4xx->2xx|status
Issue-Key: omics|GetReadSet|4xx->4xx|$.message
Issue-Commit: f5c1e73006ec5e598e8ad2065ef08f64fd4623c8

# omics read paths return wrong errors: deleted reference store still served 200, GetReadSet ValidationException echoes the rejected value

> _Note: this issue was identified against the code base at commit `f5c1e73006ec5e598e8ad2065ef08f64fd4623c8`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetReferenceStore

## Description
Two net-new causes on the omics read paths: the emulator does not surface AWS's error response for a resource that no longer exists, and its ValidationException message text does not match AWS's wording. Both are error-response fidelity defects on read (GET) operations, so a client's error handling is what breaks in each case.

Cause 1 of 2: GetReferenceStore keeps serving a deleted reference store with 200 instead of ResourceNotFoundException.
AWS: Smithy (com-amazonaws-omics-omics): GetReferenceStore GET /referencestore/{id} binds errors AccessDeniedException(403), InternalServerException(500), RequestTimeoutException(408), ResourceNotFoundException(404), ThrottlingException(429), ValidationException(400); DeleteReferenceStore DELETE /referencestore/{id} is @idempotent and returns an empty output. After a successful DeleteReferenceStore the store id is gone, so a subsequent GetReferenceStore on that id is a 404 ResourceNotFoundException. Recorded response: HTTP 404 with the x-amzn-errortype error header set and body message 'The specified reference store does not exist.' — that sentence is entirely fixed text for this error class on reference stores (no request- or state-derived substitution).
Emulator: the same GetReferenceStore call after the delete answers HTTP 200 with a normal GetReferenceStoreResponse body: no `message` member and no x-amzn-errortype header at all (replay: 'status: expected 404, got 200', '$.message: missing', '$headers.x-amzn-errortype: missing'). The store record is evidently not removed from (or not marked deleted in) the emulator's state by DeleteReferenceStore, or the read path does not consult that state.
Why: a client that deletes a reference store and then polls GetReferenceStore to confirm removal never observes the deletion — it sees a live store forever, so teardown/cleanup loops never terminate, and SDK error handling for ResourceNotFoundException is never exercised. Worse, any code that reads through a deleted store gets stale resource data instead of an error, so reads against removed resources silently succeed.
Fix: the reference-store state model plus the GetReferenceStore handler — DeleteReferenceStore must retire the store from state, and GetReferenceStore must map an unknown/retired id to ResourceNotFoundException (404, modeled error shape with the x-amzn-errortype header and the fixed message above). Reference-store reads downstream of the store (reference reads) must fail the same way.
Traces: omics-reference-reads-after-reference-store-deleted-not-found#task#8 (GetReferenceStore, expected 404, got 200).

Cause 2 of 2: GetReadSet's ValidationException message interpolates the rejected value into AWS's fixed sentence.
AWS: Smithy (com-amazonaws-omics-omics): GetReadSet input member `id` targets ReadSetId with @httpLabel, @required, @length(min 10, max 36) and @pattern '^[0-9]+$'; the operation binds ValidationException (httpError 400). A non-numeric read-set id therefore fails the pattern constraint. Recorded response: HTTP 400 with body message "1 validation error detected: Value at 'id' failed to satisfy constraint: Member must satisfy regular expression pattern: [0-9]+". The fixed text of this message class is "<n> validation error(s) detected: Value at '<member>' failed to satisfy constraint: Member must satisfy regular expression pattern: <pattern>"; its variable parts are the error count, the member name taken from the request binding ('id') and the pattern taken from the model. Notably, for this member AWS does NOT echo the supplied value — the sentence goes straight from 'Value' to "at '<member>'".
Emulator: the emulator answers 400 (status correct) but renders the message as "1 validation error detected: Value 'readset1234' at 'id' failed to satisfy constraint: Member must satisfy regular expression pattern: [0-9]+" — it splices the rejected request value in after 'Value'. The recorded id string itself is just one run's value; the defect is the extra value-echo segment, which must not be present for this member.
Why: clients and test suites that assert on, log-match or diff AWS's validation sentence see an extra quoted token and treat the emulator's 400 as a different error; and echoing a caller-supplied path value back in the message is a shape AWS deliberately does not emit here.
Fix: the omics input-validation / ValidationException message formatter for @pattern violations on GetReadSet's `id` label — emit the no-value form of the sentence for this member while keeping the count, member name and pattern substitutions.
Traces: omics-get-read-set-rejects-out-of-range-part-and-unknown-file#task#10 (GetReadSet, 400 -> 400, $.message mismatch).

Neither cause is covered by an open issue. The nearest open issues are 20261126T233811Z-omics-getreadset-serves-the-read-set-part-with.md (GetReadSet success-path Content-Type), 20261128T015833Z-omics-completemultipartreadsetupload-refusals-carry-emulator-authored-messages-instead.md (CompleteMultipartReadSetUpload refusal wording) and 20261121T101952Z-omics-getreadset-stub.md; none of them carry the replay keys above or address reference-store deletion state or GetReadSet's pattern-validation wording.

## Evidence
Cause 1 — fixture omics-reference-reads-after-reference-store-deleted-not-found, step task#8, GetReferenceStore:
  Expected: HTTP 404, body $.message = 'The specified reference store does not exist.', header x-amzn-errortype present (shaped).
  Actual:   HTTP 200, $.message missing (None), header x-amzn-errortype missing.
  Replay detail: "status: expected 404, got 200 | $.message: missing (expected 'The specified reference store does not exist.', got None) | $headers.x-amzn-errortype: missing".

Cause 2 — fixture omics-get-read-set-rejects-out-of-range-part-and-unknown-file, step task#10, GetReadSet:
  Expected status 400, actual status 400 (correct).
  Expected $.message: "1 validation error detected: Value at 'id' failed to satisfy constraint: Member must satisfy regular expression pattern: [0-9]+"
  Actual   $.message: "1 validation error detected: Value 'readset1234' at 'id' failed to satisfy constraint: Member must satisfy regular expression pattern: [0-9]+"
  Divergence is the inserted "'<value>' " segment; the rest of the sentence matches.

Model citations: GetReferenceStore errors include ResourceNotFoundException httpError 404; DeleteReferenceStore is @idempotent with empty output; GetReadSet.id -> ReadSetId @pattern '^[0-9]+$' @length(10,36), ValidationException httpError 400.

## Steps to Reproduce
Cause 1: replay fixture omics-reference-reads-after-reference-store-deleted-not-found. It creates a reference store, imports/reads a reference, calls DeleteReferenceStore on the store, then at step task#8 calls GetReferenceStore with the deleted store's id. AWS answers 404 ResourceNotFoundException with message 'The specified reference store does not exist.'; the emulator answers 200 with a full store body.

Cause 2: replay fixture omics-get-read-set-rejects-out-of-range-part-and-unknown-file. At step task#10 it issues GET /sequencestore/{sequenceStoreId}/readset/{id}?partNumber=1 with a non-numeric read-set id (pattern '^[0-9]+$' violated). Both AWS and the emulator return 400, but compare $.message: the emulator inserts the rejected value after 'Value', AWS does not.
