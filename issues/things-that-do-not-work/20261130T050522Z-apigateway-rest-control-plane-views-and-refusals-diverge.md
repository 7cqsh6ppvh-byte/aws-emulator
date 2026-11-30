Issue-Source: trace-sweep-divergence
Issue-Trace: apigateway-mock-integration-connection-type-enum-rejected-on-put-and-patch
Issue-Step: task#5
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: apigateway-mock-integration-connection-type-enum-rejected-on-put-and-patch apigateway-stage-variable-name-value-and-length-constraints apigateway-import-rest-api-greedy-proxy-any-method-extension apigateway-documentation-parts-location-status-enum-rejected
Issue-Shape-Id: com.amazonaws.apigateway#BackplaneControlService
Issue-Key: apigateway|UpdateIntegration|2xx->4xx|$.cacheKeyParameters
Issue-Key: apigateway|UpdateIntegration|2xx->4xx|$.cacheNamespace
Issue-Key: apigateway|UpdateIntegration|2xx->4xx|$.requestTemplates
Issue-Key: apigateway|UpdateIntegration|2xx->4xx|$.responseTransferMode
Issue-Key: apigateway|UpdateIntegration|2xx->4xx|$.type
Issue-Key: apigateway|PutIntegration|2xx->2xx|$.connectionType
Issue-Key: apigateway|GetIntegration|2xx->2xx|$.connectionType
Issue-Key: apigateway|CreateStage|2xx->4xx|$.cacheClusterEnabled
Issue-Key: apigateway|CreateStage|2xx->4xx|$.cacheClusterStatus
Issue-Key: apigateway|CreateStage|2xx->4xx|$.deploymentId
Issue-Key: apigateway|CreateStage|2xx->4xx|$.methodSettings
Issue-Key: apigateway|CreateStage|2xx->4xx|$.tracingEnabled
Issue-Key: apigateway|CreateStage|2xx->4xx|$.variables
Issue-Key: apigateway|GetStage|2xx->4xx|$.cacheClusterEnabled
Issue-Key: apigateway|GetStage|2xx->4xx|$.cacheClusterStatus
Issue-Key: apigateway|GetStage|2xx->4xx|$.deploymentId
Issue-Key: apigateway|GetStage|2xx->4xx|$.methodSettings
Issue-Key: apigateway|GetStage|2xx->4xx|$.tracingEnabled
Issue-Key: apigateway|GetStage|2xx->4xx|$.variables
Issue-Key: apigateway|GetIntegration|4xx->4xx|$.message
Issue-Key: apigateway|GetResources|2xx->2xx|$.item[*]
Issue-Key: apigateway|GetDocumentationParts|2xx->2xx|$.item[*]
Issue-Related: 20261128T021230Z-apigateway-unrecognised-enum-values-on-api-integration-stage.md
Issue-Commit: c24de9ee54eb0a1fc4ccf6438467bcfaa70a88f6

# apigateway REST control-plane views and refusals diverge: legal requests rejected, wrong fields and order (8 clusters)

> _Note: this issue was identified against the code base at commit `c24de9ee54eb0a1fc4ccf6438467bcfaa70a88f6`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
UpdateIntegration

## Description
SEVEN net-new causes (eight divergence clusters) on the apigateway (REST, BackplaneControlService) wire surface sharing ONE fault: the emulator's integration / stage / resource / documentation-part views and write paths do not match AWS — it refuses two requests AWS serves, serves a member AWS omits, mis-words a not-found, and returns collections AWS orders or populates differently. ALL eight clusters must pass before this issue is submitted.

Cause 1 of 7: UpdateIntegration refuses 400 a patch AWS answers 200 (fixture apigateway-mock-integration-connection-type-enum-rejected-on-put-and-patch, step task#5).
AWS: Smithy UpdateIntegration — PATCH /restapis/{restApiId}/resources/{resourceId}/methods/{httpMethod}/integration, success code 200, input patchOperations: ListOfPatchOperation, output Integration; errors BadRequestException 400, ConflictException 409, NotFoundException 404, TooManyRequestsException 429, UnauthorizedException 401. Recorded behavior only: on the patch this step sends against the MOCK integration created two steps earlier, AWS answers 200 with the full Integration view — type 'MOCK', passthroughBehavior 'WHEN_NO_MATCH', requestTemplates {'application/json':'{"statusCode": 200}'}, cacheNamespace (the resource id), cacheKeyParameters [], responseTransferMode 'BUFFERED', timeoutInMillis 29000 — and with NO connectionType member (see cause 3).
Emulator: answers 400 and the body carries none of those Integration members, so the patch does not apply and the caller gets a refusal where AWS gets the updated resource.
Why: a false 400 on a legal patch stops integration updates dead — IaC engines and the console both patch integrations, and the client sees a validation error for a request real AWS accepts, with no way to proceed.
Fix: UpdateIntegration's patch-operation validator for the connectionType path on a MOCK integration — accept the patch AWS accepts and return the resulting Integration with code 200 instead of rejecting it.
Traces: apigateway-mock-integration-connection-type-enum-rejected-on-put-and-patch#task#5 (UpdateIntegration, 200 vs 400, keys $.type,$.passthroughBehavior,$.requestTemplates,$.cacheNamespace,$.cacheKeyParameters,$.responseTransferMode,$.timeoutInMillis,status).

Cause 2 of 7: CreateStage refuses 400 a stage whose variable VALUE contains a space, which AWS creates (fixture apigateway-stage-variable-name-value-and-length-constraints, step task#11; consequence cluster step task#12).
AWS: Smithy CreateStage — POST /restapis/{restApiId}/stages, success code 201, input variables: MapOfStringToString, output Stage; error BadRequestException 400. Recorded behavior only: AWS answers 201 for variables {'k':'has space'} and the returned Stage carries variables {'k':'has space'}, cacheClusterEnabled false, cacheClusterStatus 'NOT_AVAILABLE', methodSettings {}, tracingEnabled false and the requested stageName — i.e. the space in a variable VALUE is accepted on this path (contrast cause 3 of the missing-validation issue, where an over-long KEY is refused).
Emulator: answers 400, creates nothing, and the follow-up GetStage (step task#12) then answers 404 where AWS answers 200 with that Stage.
Why: the emulator is stricter than the service, so a deployment that works on AWS fails against the emulator, and every later step that depends on the stage (deployments, invokes, stage reads) fails too.
Fix: CreateStage's stage-variable validation — relax the value check to what the service enforces on this path (do not reject a space in a variable value) and commit the stage.
Traces: apigateway-stage-variable-name-value-and-length-constraints#task#11 (CreateStage, 201 vs 400), #task#12 (GetStage, 200 vs 404).

Cause 3 of 7: PutIntegration's MOCK integration response carries a connectionType AWS omits (fixture apigateway-mock-integration-connection-type-enum-rejected-on-put-and-patch, step task#4).
AWS: Smithy PutIntegration — PUT .../integration, code 201, output Integration with optional connectionType targeting enum ConnectionType (INTERNET, VPC_LINK). Recorded behavior only: for a MOCK integration AWS does NOT emit connectionType at all — the member is absent from the 201 body, because connection type only applies to HTTP/HTTP_PROXY/AWS-type integrations that reach a backend.
Emulator: answers 201 with connectionType 'INTERNET' present.
Why: clients round-trip the Integration view (read, modify, write) and diff it in tests; a member the service never sets shows up as a spurious difference, drives a pointless patch back to the service, and makes MOCK integrations indistinguishable from INTERNET-connected ones.
Fix: the Integration response serializer / PutIntegration handler — do not default connectionType for MOCK (and other types where AWS leaves it unset); omit the member instead of filling it with INTERNET.
Traces: apigateway-mock-integration-connection-type-enum-rejected-on-put-and-patch#task#4 (PutIntegration, 201 vs 201, key $.connectionType unexpected_present).

Cause 4 of 7: GetIntegration also returns the connectionType AWS omits for a MOCK integration (fixture apigateway-mock-integration-connection-type-enum-rejected-on-put-and-patch, step task#6).
AWS: Smithy GetIntegration — GET .../integration, code 200, output Integration; as cause 3 the recorded MOCK integration view has no connectionType member.
Emulator: answers 200 with connectionType 'INTERNET'.
Why / Fix: as cause 3 — the read path must omit it too (fixing only the write path leaves this cluster failing).
Traces: apigateway-mock-integration-connection-type-enum-rejected-on-put-and-patch#task#6 (GetIntegration, 200 vs 200, key $.connectionType unexpected_present).

Cause 5 of 7: GetIntegration's 404 blames the integration when it is the METHOD that does not exist (fixture apigateway-import-rest-api-greedy-proxy-any-method-extension, step task#3).
AWS: Smithy GetIntegration — GET /restapis/{restApiId}/resources/{resourceId}/methods/{httpMethod}/integration, code 200; error NotFoundException 404. When the addressed METHOD does not exist on the resource, AWS answers 404 with the fixed message 'Invalid Method identifier specified' (no interpolated values); the 'Invalid Integration identifier specified' message is the one for a method that exists but has no integration.
Emulator: answers 404 with 'Invalid Integration identifier specified' — right status and error class, wrong message, so the two distinct conditions are indistinguishable.
Why: that message is how a client (or a human reading a CLI error) tells 'you addressed a method that was never created' from 'this method has no integration yet' — the first means fix your resource/method, the second means call PutIntegration. Collapsing them sends clients down the wrong remediation path.
Fix: the GetIntegration handler's not-found path — look the method up first and emit 'Invalid Method identifier specified' when the method is absent, reserving the integration wording for a method with no integration.
Traces: apigateway-import-rest-api-greedy-proxy-any-method-extension#task#3 (GetIntegration, 404 vs 404, key $.message).

Cause 6 of 7: GetResources returns the collection in a different order from AWS (fixture apigateway-import-rest-api-greedy-proxy-any-method-extension, step task#2).
AWS: Smithy GetResources — GET /restapis/{restApiId}/resources, code 200, output Resources{items jsonName 'item', position}, @paginated(items=items). Recorded behavior only: after importing a greedy-proxy document, AWS's item[0] is the '/{proxy+}' child resource (with parentId, pathPart and its embedded resourceMethods) and item[1] is the '/' root resource; the emulator's own ids are not at issue — the recorded root id and the child's shape are reproduced on both sides.
Emulator: answers 200 with the SAME two resources in the opposite order — item[0] the '/' root, item[1] the '/{proxy+}' child.
Why: callers index this collection positionally (item[0] in scripts, the first row in a UI, assert-on-first-element tests) and page through it with position/limit; a different order makes paged reads return different slices and breaks any client that assumes AWS's ordering.
Fix: the GetResources handler's collection ordering (and the matching paginator) — emit items in the order AWS reports for a REST API's resource tree rather than root-first insertion order.
Traces: apigateway-import-rest-api-greedy-proxy-any-method-extension#task#2 (GetResources, 200 vs 200, keys $.item[0],$.item[1]).

Cause 7 of 7: GetResources... no — GetDocumentationParts returns an empty collection where AWS reports the API's undocumented entities (fixture apigateway-documentation-parts-location-status-enum-rejected, step task#5).
AWS: Smithy GetDocumentationParts — GET /restapis/{restApiId}/documentation/parts, code 200, input locationStatus @httpQuery('locationStatus') targeting LocationStatusType (DOCUMENTED, UNDOCUMENTED), output DocumentationParts{items jsonName 'item', position}. Recorded behavior only: the recording shows three items, each carrying ONLY a location — {'type':'API'}, {'type':'MODEL','name':'Empty'} and {'type':'MODEL','name':'Error'} — i.e. the service reports a documentation part for every documentable entity of the API that has no documentation content yet (the API itself plus the two models every REST API is created with). The item set is the requirement; no ids or properties are asserted.
Emulator: answers 200 with none of those items present (the three expected items are reported missing), so the collection is empty.
Why: this listing is how documentation tooling discovers what still needs documenting and how importers diff a documentation set before ImportDocumentationParts. An empty collection tells every such client the API is fully documented, so nothing is ever written.
Fix: the GetDocumentationParts handler — synthesize the location-only parts for the API's documentable entities (API, each MODEL, resources/methods) that carry no documentation, and apply the locationStatus filter to that set instead of listing only explicitly created parts.
Traces: apigateway-documentation-parts-location-status-enum-rejected#task#5 (GetDocumentationParts, 200 vs 200, keys $.item[0],$.item[1],$.item[2] missing).

Related but NOT covering: open issue 20261125T230843Z-apigateway-getbasepathmappings-answers-an-empty-collection-with-item.md owns a different empty-collection shape bug (GetBasePathMappings, reported under owned_by in this replay); open issue 20261128T021230Z-apigateway-unrecognised-enum-values-on-api-integration-stage.md concerns apigatewayv2 enum coercion, not these REST views. All eight clusters here are reported with stub_path "" and owned_by [].

## Evidence
Replay summary: trace_set_id simparity-wire-aws-v1, emulator_up true (health 200, data listener :45187 accepts), 238 fixtures replayed, 2301 steps (2242 passed, 59 mismatched, 0 errored, 0 blocked), score 97.4%, 42 divergence clusters, bootstrap_signal false. All eight clusters: stub_path "", owned_by [].

Cause 1 — fixture apigateway-mock-integration-connection-type-enum-rejected-on-put-and-patch, step task#5, operation UpdateIntegration, divergence_key service=apigateway|UpdateIntegration|status=200->400|keys=$.cacheKeyParameters,$.cacheNamespace,$.passthroughBehavior,$.requestTemplates,$.responseTransferMode,$.timeoutInMillis,$.type,status:
  status: expected 200, got 400
  $.type missing (expected 'MOCK'), $.passthroughBehavior missing (expected 'WHEN_NO_MATCH'), $.requestTemplates missing (expected {'application/json': '{"statusCode": 200}'}), $.cacheNamespace missing (expected the resource id — a per-run value), $.cacheKeyParameters missing (expected []), $.responseTransferMode missing (expected 'BUFFERED'), $.timeoutInMillis missing (expected 29000).

Cause 2 — fixture apigateway-stage-variable-name-value-and-length-constraints, step task#11, operation CreateStage, divergence_key service=apigateway|CreateStage|status=201->400|keys=$.cacheClusterEnabled,$.cacheClusterStatus,$.createdDate,$.deploymentId,$.lastUpdatedDate,$.methodSettings,$.stageName,$.tracingEnabled,$.variables,status:
  status: expected 201, got 400; expected body carried variables {'k': 'has space'}, stageName 'spaced-value', cacheClusterEnabled false, cacheClusterStatus 'NOT_AVAILABLE', methodSettings {}, tracingEnabled false, createdDate/lastUpdatedDate shaped-not-asserted, deploymentId a per-run value.
  Consequence cluster — same fixture, step task#12, operation GetStage, divergence_key service=apigateway|GetStage|status=200->404|keys=...,status: status expected 200, got 404; the same Stage members are missing.

Cause 3 — fixture apigateway-mock-integration-connection-type-enum-rejected-on-put-and-patch, step task#4, operation PutIntegration, divergence_key service=apigateway|PutIntegration|status=201->201|keys=$.connectionType: $.connectionType unexpected_present (expected None, got 'INTERNET'); status agrees (201).

Cause 4 — same fixture, step task#6, operation GetIntegration, divergence_key service=apigateway|GetIntegration|status=200->200|keys=$.connectionType: $.connectionType unexpected_present (expected None, got 'INTERNET').
  Smithy: Integration$connectionType -> ConnectionType enum [INTERNET, VPC_LINK]; IntegrationType enum [HTTP, AWS, MOCK, HTTP_PROXY, AWS_PROXY].

Cause 5 — fixture apigateway-import-rest-api-greedy-proxy-any-method-extension, step task#3, operation GetIntegration, divergence_key service=apigateway|GetIntegration|status=404->404|keys=$.message:
  Expected $.message: 'Invalid Method identifier specified' (whole message is fixed text)
  Actual   $.message: 'Invalid Integration identifier specified'
  Status 404 and the NotFoundException class agree.

Cause 6 — same fixture, step task#2, operation GetResources, divergence_key service=apigateway|GetResources|status=200->200|keys=$.item[0],$.item[1]:
  Expected item[0]: the '/{proxy+}' resource — {parentId: <root id>, path '/{proxy+}', pathPart '{proxy+}', resourceMethods.ANY with its HTTP_PROXY methodIntegration}; expected item[1]: {id: <root id>, path '/'}.
  Actual item[0]: {id: <root id>, path '/'}; actual item[1]: the '/{proxy+}' resource with the same embedded shape. Only the order differs (the ids themselves are per-run values).

Cause 7 — fixture apigateway-documentation-parts-location-status-enum-rejected, step task#5, operation GetDocumentationParts, divergence_key service=apigateway|GetDocumentationParts|status=200->200|keys=$.item[0],$.item[1],$.item[2]:
  $.item[0] missing (expected {'location': {'type': 'API'}})
  $.item[1] missing (expected {'location': {'name': 'Empty', 'type': 'MODEL'}})
  $.item[2] missing (expected {'location': {'name': 'Error', 'type': 'MODEL'}})
  Status 200 on both sides; the emulator's collection is empty.

Per-run values (resource/rest-api/deployment ids, timestamps) appear in the recorded bodies but are not the requirements asserted here; the asserted divergences are the statuses, the presence/absence of connectionType, the not-found message text, the collection order and the collection contents.

## Steps to Reproduce
1. git_clone(), then replay_wire_corpus(); the eight clusters are listed in Evidence (all service=apigateway, verdict mismatch).
2. Cause 3/4: PUT /restapis/{id}/resources/{rid}/methods/GET/integration with {"type":"MOCK","requestTemplates":{"application/json":"{\"statusCode\": 200}"}}. Expect a 201 body with NO connectionType member; actual carries connectionType 'INTERNET'. GET the same integration and see it again.
3. Cause 1: replay fixture apigateway-mock-integration-connection-type-enum-rejected-on-put-and-patch and stop at step task#5 — the PATCH on that MOCK integration. Expect 200 with the full Integration (type MOCK, passthroughBehavior WHEN_NO_MATCH, requestTemplates, cacheNamespace, cacheKeyParameters [], responseTransferMode BUFFERED, timeoutInMillis 29000, no connectionType); actual 400 with none of those members.
4. Cause 2: POST /restapis/{id}/stages with {"stageName":"spaced-value","deploymentId":"<id>","variables":{"k":"has space"}}. Expect 201 with variables {'k':'has space'}; actual 400. Then GET /restapis/{id}/stages/spaced-value: expect 200, actual 404.
5. Cause 5: GET /restapis/{id}/resources/{rid}/methods/POST/integration for a resource that has no POST method at all. Expect 404 'Invalid Method identifier specified'; actual 404 'Invalid Integration identifier specified'. Compare with a method that exists but has no integration, which must keep the 'Invalid Integration identifier specified' wording.
6. Cause 6: import a document with a greedy ANY /{proxy+} route, then GET /restapis/{id}/resources?embed=methods and compare the order of item[]: expect the '/{proxy+}' child first and '/' second; actual is root-first.
7. Cause 7: create a REST API (which also creates the Empty and Error models) and GET /restapis/{id}/documentation/parts?locationStatus=UNDOCUMENTED. Expect three location-only items ({type:API}, {type:MODEL,name:Empty}, {type:MODEL,name:Error}); actual is an empty collection.
