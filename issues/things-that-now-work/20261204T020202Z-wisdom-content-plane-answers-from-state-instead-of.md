Issue-Source: trace-sweep-divergence
Issue-Trace: qconnect-kb-search-delete-refusals
Issue-Step: task#7
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: qconnect-kb-search-delete-refusals qconnect-search-content-validation
Issue-Shape-Id: com.amazonaws.qconnect#WisdomService
Issue-Key: wisdom|DeleteContent|4xx->4xx|$.message
Issue-Key: wisdom|DeleteContent|4xx->4xx|$headers.x-amzn-errortype
Issue-Key: wisdom|DeleteContent|4xx->4xx|status
Issue-Key: wisdom|SearchContent|4xx->2xx|$.message
Issue-Key: wisdom|SearchContent|4xx->2xx|$headers.x-amzn-errortype
Issue-Key: wisdom|SearchContent|4xx->2xx|status
Issue-Commit: d9073b1eca86538ab0d745e423582e3de0ff5960

# wisdom content plane answers from state instead of AWS's pre-resolution 400 refusals (DeleteContent ARN label, SearchContent filter list)

> _Note: this issue was identified against the code base at commit `d9073b1eca86538ab0d745e423582e3de0ff5960`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DeleteContent

## Description
TWO net-new root causes found by replaying the wire corpus (trace set simparity-wire-aws-v1) against the `wisdom` service - the qconnect/Wisdom restJson1 surface, crate services/service-com-amazonaws-qconnect-wisdomservice. They share ONE fault: a request AWS refuses with a fixed-text HTTP 400 *before* it resolves or searches anything is instead carried into the emulator's store, so the caller gets a state-derived answer (a 404 not-found, or a 200 page) where AWS answers a 400 refusal. BOTH causes must be closed before this issue is submitted.

=== Cause 1 of 2: DeleteContent accepts an ARN in a URL path label and answers the 404 content-not-found, where AWS refuses the URL with 400 'Invalid ARN' ===

AWS: Smithy (services/service-com-amazonaws-qconnect-wisdomservice/smithy-model/com-amazonaws-qconnect-wisdomservice.json) - DeleteContent is DELETE /knowledgeBases/{knowledgeBaseId}/contents/{contentId}, success 204; both `knowledgeBaseId` and `contentId` are required httpLabel members targeting `UuidOrArn`, whose pattern admits TWO alternatives, a bare uuid and an `arn:...:wisdom:...` resource arn. The model's own documentation for each member states the restriction the pattern cannot express: "The identifier of the content. Can be either the ID or the ARN. **URLs cannot contain the ARN.**" (same sentence on knowledgeBaseId). So an identifier in its ARN alternative satisfies the member pattern yet is NOT a legal value for a URI path label of this operation. The operation models ValidationException (httpError 400), ResourceNotFoundException (404), ConflictException (409), UnauthorizedException (401), AccessDeniedException (403). The CLASSIFICATION and wording of that refusal are recorded behavior only: the recording shows AWS answers HTTP 400 with body message `Invalid ARN`. That message is 100% FIXED text - it names neither the offending value, nor the member, nor the label; there is no request- or state-derived part to render. The fixture does not assert x-amzn-errortype, but the recorded refusal is a 400, so it is NOT ResourceNotFoundException.

Emulator: the ARN-form label is accepted by the request walk (correct: it matches the pattern) and then handed to state resolution, which resolves the knowledge base and looks the content up by the literal label value. Nothing is found, so the emulator answers HTTP 404, x-amzn-errortype `ResourceNotFoundException`, body message `Content does not exist.` - a state-derived not-found instead of AWS's pre-resolution 400 `Invalid ARN`.

Why: a client gets the wrong error CLASS for a mistake it made in the URL. A caller that mistakenly passes an ARN where only the id is legal (the very mistake this restriction exists to catch, and an easy one because the SDK shape accepts both forms) is told on the emulator that the content does not exist - a 404 many clients treat as "already deleted" and swallow as success for an idempotent delete - whereas AWS tells it the request itself is malformed with a 400 it must fix. Retry logic also differs: a 404 on a delete is commonly terminal-but-benign, a 400 is a hard client error. Conversely a caller matching the fixed text `Invalid ARN` to detect the bad-URL case never matches on the emulator.

Fix: the label-handling/validation layer in front of the content plane for this crate - the id-or-ARN handling the handler services/service-com-amazonaws-qconnect-wisdomservice/src/ops/delete_content.rs relies on (its `handle` preamble states "Both path labels' `UuidOrArn` patterns are refused BEFORE this handler runs, so reaching here means each is a well-formed id or ARN"), together with the shared resolution it calls, `crate::state::content_plane_knowledge_base` and the content lookup `remove_content`. An identifier supplied in its ARN alternative for a member bound to a URI path LABEL of this operation must be refused with HTTP 400 and the fixed body `{\"message\":\"Invalid ARN\"}` (and the recorded, non-ResourceNotFoundException error type) BEFORE any knowledge-base or content resolution runs - for either label. Keep accepting the ARN form where the model allows it off the URI, and keep the 404 `Content does not exist.` for a well-formed ID that names no stored content (those steps pass in this corpus).

Traces: qconnect-kb-search-delete-refusals#task#7.

=== Cause 2 of 2: SearchContent answers a 200 page for a searchExpression AWS refuses with 400 'Invalid parameter' ===

AWS: Smithy (same model) - SearchContent is POST /knowledgeBases/{knowledgeBaseId}/search, success 200, required `searchExpression` -> SearchExpression, whose required `filters` is `FilterList` (a list of `Filter`, with NO modeled length or cardinality bound); `Filter` requires `field` (enum FilterField, values [NAME]), `operator` (enum FilterOperator, values [EQUALS]) and `value` (NonEmptyString, length 1..4096). Errors: ValidationException 400, ResourceNotFoundException 404, UnauthorizedException 401, AccessDeniedException 403. The model therefore states NO rule that this step's expression breaks - the refusal is recorded behavior only: the recording shows AWS answers this step HTTP 400 with body message `Invalid parameter`, which is again 100% FIXED text carrying no value from the request (no member path, no rejected value, no limit). Hypothesis: the service supports only one filter per search expression (field NAME compared with EQUALS), a cardinality the FilterList shape does not express, so a filters list the service will not evaluate - an empty one, or one holding more than that single supported filter - is rejected by the front door with that fixed parameter refusal before any search runs.

Emulator: no such refusal exists. `satisfies_search_expression` treats `filters` as an unbounded conjunction (every filter must accept the content; an expression with no filter selects the whole collection), so the request is searched and answered HTTP 200 with a `contentSummaries` envelope. The replay reports status expected 400, got 200, with `$.message` missing (expected 'Invalid parameter') and `$headers.x-amzn-errortype` missing.

Why: this is a missing refusal, the worst-shaped divergence for a client: the emulator SUCCEEDS where AWS fails. Code written and tested against the emulator ships a search expression AWS will not accept and fails in production on first contact, and the result it gets back on the emulator (a page of matches, possibly the whole collection when the expression is empty) is data AWS never returns for that request. A caller that keys on the 400 to fall back to a supported single-filter search never takes that branch locally.

Fix: the SearchContent input path for this crate - the request walk's validation of `searchExpression` ahead of the handler, or the preamble of services/service-com-amazonaws-qconnect-wisdomservice/src/ops/search_content.rs `handle` (which today documents only the member-level constraints as refused before it runs and then goes straight to knowledge-base resolution and paging). A `searchExpression.filters` list the service does not evaluate must be refused with HTTP 400 and the fixed body `{\"message\":\"Invalid parameter\"}` and the recorded error type, before the knowledge base is resolved and before any page is built. Do not change the shape of a search the service does accept: the single NAME/EQUALS filter searches and the cursor/paging behavior of this fixture's other steps pass in this corpus and must stay passing.

Traces: qconnect-search-content-validation#task#6.

=== Relation to open issues ===
Neither cause is covered by an open issue: the replay reported both clusters with an EMPTY `owned_by` and no `stub_path`. Nearby open issues cover DIFFERENT causes on the same crate and must not be assumed to fix these: 20261129T064201Z-wisdom-searchcontent-refuses-an-out-of-set-searchexpression.md covers how an out-of-set `filters[].field` enum token is CLASSIFIED (400 vs 400, ValidationException sentence vs 'Invalid request body') at step task#4 of the same fixture, not the 400-vs-200 missing refusal at task#6; 20261128T130600Z-wisdom-content-apis-skip-the-quick-responses-knowledge.md covers the QUICK_RESPONSES knowledge-base TYPE gate; 20261129T165116Z-wisdom-input-constraint-rejections-return-unmodeled-badrequestexception-invalid.md and 20261129T193503Z-wisdom-retrieve-skips-retrievalconfiguration-input-validation-and-uses.md own the Retrieve/SendMessage constraint-rendering clusters of this same replay (they are listed as those clusters' owners and are excluded here); 20261127T201644Z-wisdom-eight-divergences-in-the-content-upload-plane.md covers the content-upload plane and QueryAssistant/SearchContent PAGING, not an unsupported filter list or an ARN-in-URL refusal.

## Evidence
Replay of trace set simparity-wire-aws-v1: 21 fixtures, 198 steps - 161 passed, 36 mismatched, 1 blocked, 6 divergence clusters, score 81.3%, emulator_up=true, bootstrap_signal=false. All 6 clusters are service `wisdom`; 4 carry a non-empty `owned_by` and are skipped. The 2 bundled here carry stub_path="" and owned_by=[], affected_count 1 each.

Cause 1 - qconnect-kb-search-delete-refusals#task#7, DeleteContent, divergence_key `service=wisdom|DeleteContent|status=400->404|keys=$.message,$headers.x-amzn-errortype,status`:
  status:                    expected 400, actual 404
  $.message expected (AWS):  'Invalid ARN'
  $.message actual (emul.):  'Content does not exist.'
  $headers.x-amzn-errortype: shape_mismatch (expected '<shaped-not-asserted>', got 'ResourceNotFoundException')
Fixed vs variable parts: AWS's 'Invalid ARN' is entirely fixed text - no request- or state-derived component. The emulator's 'Content does not exist.' is likewise fixed text, but it is the WRONG refusal (it is the content-plane not-found message, correct only for a well-formed id naming no stored content) and it is carried on the wrong status (404) and the wrong error code (ResourceNotFoundException, with `resourceName` set to the label value).
Model grounding (smithy_query on services/service-com-amazonaws-qconnect-wisdomservice/smithy-model/com-amazonaws-qconnect-wisdomservice.json): DeleteContent http = {method DELETE, uri /knowledgeBases/{knowledgeBaseId}/contents/{contentId}, code 204}, idempotent; input = knowledgeBaseId (UuidOrArn, httpLabel, required) + contentId (UuidOrArn, httpLabel, required); UuidOrArn pattern = `^[a-f0-9]{8}-...-[a-f0-9]{12}$|^arn:[a-z-]*?:wisdom:[a-z0-9-]*?:[0-9]{12}:[a-z-]*?/<uuid>(?:/<uuid>){0,2}$`; member docs for BOTH labels: "Can be either the ID or the ARN. URLs cannot contain the ARN."; errors = AccessDenied 403, Conflict 409, ResourceNotFound 404, Unauthorized 401, Validation 400. The model gives the restriction (no ARN in a URL) but not the refusal's status/message, so 400 + 'Invalid ARN' is taken from the recording.
Code grounding: services/service-com-amazonaws-qconnect-wisdomservice/src/ops/delete_content.rs lines 168-171 assert that reaching `handle` means each label "is a well-formed id or ARN"; lines 187-198 resolve the knowledge base via `crate::state::content_plane_knowledge_base`; lines 203-211 call `remove_content` and, on miss, return `not_found(crate::state::MESSAGE_CONTENT_NOT_FOUND, &input.content_id)` - the 404 observed here.

Cause 2 - qconnect-search-content-validation#task#6, SearchContent, divergence_key `service=wisdom|SearchContent|status=400->200|keys=$.message,$headers.x-amzn-errortype,status`:
  status:                    expected 400, actual 200
  $.message expected (AWS):  'Invalid parameter'   (actual: missing - the emulator sent a success envelope)
  $headers.x-amzn-errortype: missing (expected '<shaped-not-asserted>')
Fixed vs variable parts: AWS's 'Invalid parameter' is entirely fixed text; there is no value from the request or state in it. The emulator sends no message at all because it answers 200 `{"contentSummaries":[...]}`.
Model grounding (same model): SearchContent http = POST /knowledgeBases/{knowledgeBaseId}/search (code 200, defaulted), readonly, paginated {inputToken nextToken, outputToken nextToken, pageSize maxResults, items contentSummaries}; input = knowledgeBaseId (UuidOrArn, httpLabel, required), searchExpression (SearchExpression, required), maxResults (range 1..100, httpQuery), nextToken (length 1..2048, httpQuery); SearchExpression.filters (required) -> FilterList, a list of Filter with NO length/uniqueItems constraint; Filter = field (FilterField, values [NAME], required), operator (FilterOperator, values [EQUALS], required), value (NonEmptyString length 1..4096, required); errors = AccessDenied 403, ResourceNotFound 404, Unauthorized 401, Validation 400. No modeled constraint is violated by this step, which is why the request walk passes it through.
Code grounding: services/service-com-amazonaws-qconnect-wisdomservice/src/ops/search_content.rs lines 154-157 list what is refused before the handler (knowledgeBaseId pattern, maxResults range, nextToken length, each filter member's own constraints) - filter-list cardinality is not among them; lines 225-242 then filter via `satisfies_search_expression` and return the 200 page. Lines 279-292 define that predicate as `filters.iter().all(...)`, documenting that "an expression carrying no filter selects the whole collection and one carrying two filters selects only what both accept" - i.e. the emulator deliberately evaluates filter lists AWS refuses outright.

## Steps to Reproduce
Boot the emulator from this checkout and replay trace set simparity-wire-aws-v1.

Cause 1 - fixture qconnect-kb-search-delete-refusals, step task#7 (DeleteContent). Minimal reproduction:
1) CreateKnowledgeBase(name=<any>, knowledgeBaseType='CUSTOM') -> note knowledgeBaseId; CreateContent in it -> note contentId and the content's ARN.
2) Send DELETE /knowledgeBases/<knowledgeBaseId>/contents/<ARN-form identifier> - i.e. put the resource ARN (the ARN alternative of UuidOrArn, e.g. arn:aws:wisdom:<region>:<account>:content/<kb-uuid>/<content-uuid>) in the URL label instead of the bare uuid.
3) Emulator: HTTP 404, x-amzn-errortype ResourceNotFoundException, body message 'Content does not exist.'.
4) AWS: HTTP 400 with body {"message":"Invalid ARN"} (error type is not ResourceNotFoundException) - URLs cannot contain the ARN, so the request is refused before resolution. The same must hold for an ARN in the knowledgeBaseId label.

Cause 2 - fixture qconnect-search-content-validation, step task#6 (SearchContent). Minimal reproduction:
1) CreateKnowledgeBase(knowledgeBaseType='CUSTOM') -> knowledgeBaseId; create one or more contents in it.
2) POST /knowledgeBases/<knowledgeBaseId>/search with a searchExpression whose `filters` list is one the service does not evaluate while still satisfying every modeled member constraint - i.e. a list that is not the single supported NAME/EQUALS filter (empty, or carrying more than one such filter).
3) Emulator: HTTP 200 with a `contentSummaries` page (and a nextToken when more matches remain).
4) AWS: HTTP 400 with body {"message":"Invalid parameter"} and no result envelope.

To confirm the fix, re-replay BOTH recorded units: qconnect-kb-search-delete-refusals#task#7 and qconnect-search-content-validation#task#6. Also re-replay the rest of those two fixtures to check for regressions: the well-formed-id 404 deletes, the repeated/cross-knowledge-base delete not-founds, and the single-filter SearchContent searches, paging and cursor refusals all pass today and must keep passing.
