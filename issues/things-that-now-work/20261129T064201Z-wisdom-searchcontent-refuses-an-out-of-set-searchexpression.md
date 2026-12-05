Issue-Source: trace-sweep-divergence
Issue-Trace: qconnect-search-content-validation
Issue-Step: task#4
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: qconnect-search-content-validation
Issue-Shape-Id: com.amazonaws.qconnect#WisdomService
Issue-Key: wisdom|SearchContent|4xx->4xx|$.message
Issue-Key: wisdom|SearchContent|4xx->4xx|$headers.x-amzn-errortype
Issue-Commit: f149ccaac175d7797f73a7e77a53fe8d2b0807bb

# wisdom SearchContent refuses an out-of-set searchExpression filter field with the ValidationException enum sentence instead of the 400 Invalid request body refusal

> _Note: this issue was identified against the code base at commit `f149ccaac175d7797f73a7e77a53fe8d2b0807bb`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
SearchContent

## Description
ONE net-new root cause found by replaying the wire corpus (trace set simparity-wire-aws-v1) against the `wisdom` service - the qconnect/Wisdom restJson1 surface, crate services/service-com-amazonaws-qconnect-wisdomservice.

=== Cause 1 of 1: an out-of-set enum value inside the SearchContent request BODY is refused as a shaped ValidationException constraint violation instead of AWS's body-deserialization refusal ===

AWS: Smithy (services/service-com-amazonaws-qconnect-wisdomservice/smithy-model/com-amazonaws-qconnect-wisdomservice.json) - SearchContent is POST /knowledgeBases/{knowledgeBaseId}/search, its required `searchExpression` targets SearchExpression, whose required `filters` is a FilterList of Filter, whose required `field` targets the enum `FilterField` with values [NAME]; the operation models ValidationException (httpError 400), ResourceNotFoundException (404), UnauthorizedException (401) and AccessDeniedException (403). The CLASSIFICATION of an out-of-set enum member in the request body is recorded behavior only: the recording shows the live service refuses a `searchExpression.filters[].field` value outside the enum set with HTTP 400 and body message `Invalid request body` - the message is entirely FIXED text, carrying no value from the request: it names neither the rejected value, nor the member path, nor the admissible value set. The response's x-amzn-errortype is not asserted by the fixture, but it is NOT the shaped per-member constraint exception the emulator sends. Hypothesis: the live front door rejects the body at JSON deserialization, when the unknown enum token cannot be bound to the FilterField shape, BEFORE any member-level constraint renderer runs - so this refusal is the deserialization-boundary refusal rather than the validation one.

Emulator: the status class is right (400) but the error code and the message are not: it answers x-amzn-errortype `ValidationException` with the shared constraint sentence `1 validation error detected: Value 'TITLE' at 'searchExpression.filters.1.member.field' failed to satisfy constraint: Member must satisfy enum value set: [NAME]` - i.e. the centralized request walk's boundary validator renders an enum-constraint violation for a body member where AWS refuses the body outright. (Note the emulator's member path also injects a synthetic `.member` segment for the list element - `filters.1.member.field` - which AWS never emits in any constraint clause; it is additional evidence the refusal is being produced by the wrong layer, and must not be reproduced if this refusal is ever rendered as a constraint message.)

Why: a client's error handling keys on the error CODE, not just the status. A caller that catches the modeled `ValidationException` sees a per-member constraint failure on the emulator and a different, unmodeled body-level refusal in production, so the branch it takes - and anything it reports to its own user, since it re-renders the message - differs between the emulator and AWS. Conversely a caller written against AWS, matching the fixed text `Invalid request body` (or the recorded error code) to detect a malformed body, never matches on the emulator. The emulator is also strictly more informative than the service, which lets a client ship a dependency on member paths and value sets that AWS does not send.

Fix: the SearchContent input path for this service - the request walk that deserializes and validates `searchExpression` before the handler (the handler services/service-com-amazonaws-qconnect-wisdomservice/src/ops/search_content.rs explicitly documents, around its `handle` preamble, that `field`'s and `operator`'s value sets "are refused before this handler runs", i.e. by the shared boundary validator). An enum token in the request BODY that binds to no value of its target enum must be refused at the deserialization boundary with HTTP 400 and the fixed body `{"message":"Invalid request body"}` and the recorded (non-ValidationException) error type, instead of being handed to the shared constraint renderer. Keep the shaped ValidationException for the constraints AWS does render that way (this service's httpLabel/pattern, range and length refusals, which pass in this corpus).

Traces: qconnect-search-content-validation#task#4.

Not covered by any open issue: the replay reported this cluster with an EMPTY owned_by and no stub_path. Open issue 20261127T234914Z-wisdom-seven-wire-divergences-in-the-knowledge-base.md contains the MIRROR-IMAGE defect for a DIFFERENT service crate (its cause 7: the Wisdom-model StartImportJob answers BadRequestException `Invalid request body` where AWS renders the ValidationException enum sentence); the direction, the operation and the crate are different, so fixing one must not be assumed to fix the other - the two operations genuinely differ in which layer AWS refuses. Open issues 20261128T130600Z-wisdom-content-apis-skip-the-quick-responses-knowledge.md and the SearchContent cause of the issue above cover the QUICK_RESPONSES knowledge-base TYPE gate (status 400 vs 200) on the other steps of this same fixture - a different cause from this one, which is about how an invalid filter field is classified.

## Evidence
Replay of trace set simparity-wire-aws-v1: 21 fixtures, 198 steps - 149 passed, 48 mismatched, 1 blocked, score 75.3%, emulator_up=true, bootstrap_signal=false. 8 divergence clusters, every one service `wisdom`. This cluster carries stub_path="" and owned_by=[] (net-new), affected_count 1.

qconnect-search-content-validation#task#4, SearchContent, divergence_key wisdom|SearchContent|status=400->400|keys=$.message,$headers.x-amzn-errortype - status matched (400 expected, 400 actual), body and error type diverged:

  $.message expected (AWS, recorded): 'Invalid request body'
  $.message actual   (emulator):      "1 validation error detected: Value 'TITLE' at 'searchExpression.filters.1.member.field' failed to satisfy constraint: Member must satisfy enum value set: [NAME]"
  $headers.x-amzn-errortype: shape_mismatch (expected '<shaped-not-asserted>', got 'ValidationException')

Fixed vs variable parts: AWS's message here is 100% fixed text ('Invalid request body'); there is no request- or state-derived part to render. In the emulator's message the fixed text is '1 validation error detected: Value ' / ' at ' / ' failed to satisfy constraint: Member must satisfy enum value set: ', while 'TITLE' is the rejected value from the request, 'searchExpression.filters.1.member.field' is the member path (with the extra synthetic '.member' segment and the 1-based list index), and '[NAME]' is the modeled FilterField value set - none of which AWS sends for this refusal.

Model grounding (smithy_query, services/service-com-amazonaws-qconnect-wisdomservice/smithy-model/com-amazonaws-qconnect-wisdomservice.json): SearchContent http = POST /knowledgeBases/{knowledgeBaseId}/search, input = {knowledgeBaseId (UuidOrArn, httpLabel, required), searchExpression (SearchExpression, required), maxResults (range 1..100, httpQuery), nextToken (length 1..2048, httpQuery)}; SearchExpression.filters required -> FilterList of Filter; Filter.field required -> FilterField, an enum whose values are [NAME]; errors = AccessDeniedException 403, ResourceNotFoundException 404, UnauthorizedException 401, ValidationException 400. The model does not say which layer refuses an unbindable enum token, so the 'Invalid request body' refusal is taken from the recording.

Code grounding: services/service-com-amazonaws-qconnect-wisdomservice/src/ops/search_content.rs lines ~154-157 state that each filter member's own constraints, "including `field`'s and `operator`'s value sets", are refused before the handler runs - the handler itself never inspects the filter field, so the diverging refusal is produced entirely by the shared validation boundary.

## Steps to Reproduce
Boot the emulator from this checkout and replay the fixture qconnect-search-content-validation of trace set simparity-wire-aws-v1, step task#4. Minimal reproduction:

1) CreateKnowledgeBase(name=<any>, knowledgeBaseType='CUSTOM'); note the returned knowledgeBaseId.
2) POST /knowledgeBases/<that id>/search with a searchExpression whose filters list contains an element whose `field` is an enum value the FilterField set does not contain, e.g.
   {"searchExpression":{"filters":[{"field":"NAME","operator":"EQUALS","value":"anything"},{"field":"TITLE","operator":"EQUALS","value":"anything"}]}}
3) Observe the emulator's response: HTTP 400, header x-amzn-errortype: ValidationException, body message "1 validation error detected: Value 'TITLE' at 'searchExpression.filters.1.member.field' failed to satisfy constraint: Member must satisfy enum value set: [NAME]".
4) AWS answers HTTP 400 with body {"message":"Invalid request body"} and an error type that is NOT ValidationException.

Re-replay qconnect-search-content-validation#task#4 to confirm the fix. Check it did not regress the steps of that fixture that already pass (its httpLabel/pattern, maxResults range and nextToken length refusals must keep answering the shaped ValidationException).
