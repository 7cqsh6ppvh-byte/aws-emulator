Issue-Source: trace-sweep-divergence
Issue-Trace: s3vectors-vbi-list-vectors-paging
Issue-Step: task#8
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: s3vectors-vbi-list-vectors-paging
Issue-Shape-Id: com.amazonaws.s3vectors#S3Vectors
Issue-Key: s3vectors|ListVectors|4xx->4xx|$.fieldList
Issue-Commit: 0dda0d7dbaa21b121c55e53e4848ba357a077c75

# s3vectors ListVectors ValidationException omits the fieldList member on an invalid nextToken

> _Note: this issue was identified against the code base at commit `0dda0d7dbaa21b121c55e53e4848ba357a077c75`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListVectors

## Description
ONE net-new root cause found by the WIRE replay of trace set simparity-wire-aws-v1. This is the residue of a partially-landed fix: the invalid-page-token refusal on ListVectors now produces the right HTTP status (400) and the right top-level message, but the ValidationException it serializes is missing its `fieldList` member entirely, so the per-field detail AWS returns alongside the sentence is gone. The replay reported this cluster with an EMPTY stub_path and an EMPTY owned_by: the only open issue in the area, 20261103T033818Z-s3vectors-read-paths-serve-internal-values-on-the.md, carries the replay keys for the earlier `4xx->2xx` form of this step (status + $.message + $headers.x-amzn-errortype + $.fieldList, when the emulator answered 200 with a page); it does NOT carry this `400->400 | $.fieldList` key, which is what remains after the status/message half was fixed. That issue is named here for context only — it does not cover this cause.

Model consulted: services/service-com-amazonaws-s3vectors-s3vectors/smithy-model/com-amazonaws-s3vectors-s3vectors.json (S3Vectors, protocol restJson1).

=== Cause 1 of 1: ValidationException for a nextToken this service never minted carries no fieldList ===
AWS: Smithy models ValidationException (errorKind client, httpError 400) with TWO members: `message` (String, required) and `fieldList` (ValidationExceptionFieldList), documented as "A list of specific validation failures that are encountered during input processing. Each entry in the list contains a path to the field that failed validation and a detailed message that explains ...". Each ValidationExceptionField has required `path` and required `message`. ListVectors models `nextToken` as ListVectorsNextToken (@length 1..2048) and is @paginated (inputToken/outputToken nextToken, items vectors, pageSize maxResults); ValidationException is one of its modeled errors. For a page token the service did not issue, the recorded response is HTTP 400 ValidationException whose top-level `message` is the fixed sentence "Invalid page token" and whose `fieldList` is exactly one entry: path = the offending input member name, i.e. "nextToken" (a value taken from the request's member name, not a literal of any one run), and message = the same fixed sentence "Invalid page token". Both strings are fixed text; the only variable part is the member path, which comes from the request. The rejected token itself is NOT echoed.
Emulator: HTTP 400 is now returned and the top-level fields of the error match, but `$.fieldList` is ABSENT from the body (replay detail: "$.fieldList: missing (expected [{'path': 'nextToken', 'message': 'Invalid page token'}], got None)"). The error is being constructed with only its required `message` member; the optional-but-always-populated `fieldList` is never filled in for this refusal path.
Why: fieldList is how a client attributes a ValidationException to a specific input member. An SDK consumer, a paginating helper or a diagnostic layer that reads `e.fieldList` to decide WHICH member it must fix sees an empty/None list and cannot distinguish "the page token is bad" from any other validation failure on the same call; code that iterates fieldList to surface per-field errors reports nothing, and a test asserting the modeled field-level detail passes against AWS and fails against the emulator. The refusal is correct, but it is unattributable.
Fix: the ListVectors handler's pagination-token validation and the ValidationException construction/serializer it uses (services/service-com-amazonaws-s3vectors-s3vectors/src/ops/list_vectors.rs plus the shared ValidationException builder in the crate's error module) — when the decode of nextToken fails, populate fieldList with one ValidationExceptionField whose path names the rejected input member and whose message is the same fixed sentence as the top-level message, and make sure the serializer emits the member rather than dropping an empty list.
Traces: s3vectors-vbi-list-vectors-paging#task#8.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout: fixtures_replayed 77, steps_total 499, steps_passed 495, steps_mismatched 4, steps_blocked 0, steps_errored 0 (score_pct 99.2, emulator_up true, bootstrap_signal false). Of the four divergence clusters, three (GetVectorBucket $.vectorBucket.creationTime, GetIndex $.index.creationTime, ListVectors $.nextToken) were reported with owned_by = 20261103T033818Z-s3vectors-read-paths-serve-internal-values-on-the.md and are skipped. The cluster below was reported with stub_path = "" and owned_by = [].

Cause 1 (representative, and the only cause) — fixture s3vectors-vbi-list-vectors-paging, step task#8, operation ListVectors, verdict mismatch:
  divergence_key: service=s3vectors|ListVectors|status=400->400|keys=$.fieldList
  expected_status 400, actual_status 400 (the status itself now agrees)
  detail: $.fieldList: missing (expected [{'path': 'nextToken', 'message': 'Invalid page token'}], got None)
  affected: ["s3vectors-vbi-list-vectors-paging#task#8"], affected_count 1

Requirement vs per-run values: the error class is ValidationException, the status is 400, the message is the fixed sentence "Invalid page token", and the single fieldList entry is {path: <the rejected input member name, "nextToken" for this call>, message: "Invalid page token"}. The fixed text is "Invalid page token"; the only variable part is the member path, which is derived from the request. No token value, id, timestamp or request id from this recording is part of the requirement.

## Steps to Reproduce
0. git_clone, then replay_wire_corpus and read the s3vectors clusters. The grounding wire step is s3vectors-vbi-list-vectors-paging#task#8; re-replay it to confirm the fix.
1. Setup as the fixture does: CreateVectorBucket(<fresh lower-case name>), CreateIndex(dataType=float32, dimension=123, distanceMetric=cosine), then PutVectors of several vectors with distinct keys.
2. POST /ListVectors with vectorBucketName/indexName and nextToken set to a token this listing never minted (a hand-written string, a truncated copy of a real token, or a token minted for a different index).
3. Observe HTTP 400 with x-amzn-errortype naming ValidationException and $.message == "Invalid page token" (both correct today), but $.fieldList absent from the JSON body.
4. Expected: the same 400 ValidationException body ALSO carrying $.fieldList == [{"path": "nextToken", "message": "Invalid page token"}].
