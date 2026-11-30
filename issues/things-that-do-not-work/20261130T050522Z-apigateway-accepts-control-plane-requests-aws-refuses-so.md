Issue-Source: trace-sweep-divergence
Issue-Trace: apigateway-import-rest-api-greedy-proxy-any-method-extension
Issue-Step: task#5
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: apigateway-import-rest-api-greedy-proxy-any-method-extension apigateway-integration-request-parameter-mapping-source-validation apigateway-stage-variable-name-value-and-length-constraints authorizer-ttl-zero-waives-identity-source-requirement rest-api-create-security-policy-outside-enum apigateway-stage-method-settings-duplicate-spelling
Issue-Shape-Id: com.amazonaws.apigateway#BackplaneControlService
Issue-Key: apigateway|ImportRestApi|4xx->2xx|$.message
Issue-Key: apigateway|ImportRestApi|4xx->2xx|$headers.x-amzn-errortype
Issue-Key: apigateway|ImportRestApi|4xx->2xx|status
Issue-Key: apigateway|GetRestApis|2xx->2xx|$.item[*]
Issue-Key: apigateway|PutIntegration|4xx->2xx|$.message
Issue-Key: apigateway|PutIntegration|4xx->2xx|$headers.x-amzn-errortype
Issue-Key: apigateway|PutIntegration|4xx->2xx|status
Issue-Key: apigateway|GetIntegration|2xx->2xx|$.requestParameters.integration.request.header.X
Issue-Key: apigateway|CreateStage|4xx->2xx|$.message
Issue-Key: apigateway|CreateStage|4xx->2xx|$headers.x-amzn-errortype
Issue-Key: apigateway|CreateStage|4xx->2xx|status
Issue-Key: apigateway|GetStage|4xx->2xx|$.message
Issue-Key: apigateway|GetStage|4xx->2xx|$headers.x-amzn-errortype
Issue-Key: apigateway|GetStage|4xx->2xx|status
Issue-Key: apigateway|CreateAuthorizer|4xx->2xx|$.message
Issue-Key: apigateway|CreateAuthorizer|4xx->2xx|$headers.x-amzn-errortype
Issue-Key: apigateway|CreateAuthorizer|4xx->2xx|status
Issue-Key: apigateway|GetAuthorizers|2xx->2xx|$.item[name="request-blank-source-ttl45"]
Issue-Key: apigateway|CreateRestApi|4xx->2xx|$.message
Issue-Key: apigateway|CreateRestApi|4xx->2xx|$headers.x-amzn-errortype
Issue-Key: apigateway|CreateRestApi|4xx->2xx|status
Issue-Key: apigateway|DeleteRestApi|4xx->2xx|status
Issue-Commit: c24de9ee54eb0a1fc4ccf6438467bcfaa70a88f6

# apigateway accepts control-plane requests AWS refuses, so refused objects enter state (10 clusters)

> _Note: this issue was identified against the code base at commit `c24de9ee54eb0a1fc4ccf6438467bcfaa70a88f6`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ImportRestApi

## Description
SIX net-new causes (ten divergence clusters) on the apigateway (REST, BackplaneControlService) wire surface sharing ONE fault: a control-plane write that AWS refuses 4xx is answered 2xx by the emulator, so an object AWS never created is created — and four further clusters are the reads that then show it. ALL ten clusters must pass before this issue is submitted; each cause below names its own fixture and step.

Cause 1 of 6: ImportRestApi with failOnWarnings does not fail on an unknown integration type — the API is created instead of refused (fixture apigateway-import-rest-api-greedy-proxy-any-method-extension, step task#5; consequence cluster step task#6).
AWS: Smithy ImportRestApi — POST /restapis?mode=import, success code 201, input failOnWarnings @httpQuery('failonwarnings') default false, parameters @httpQueryParams, body @httpPayload blob required; errors BadRequestException 400, ConflictException 409, NotFoundException 404, LimitExceededException/TooManyRequestsException 429, UnauthorizedException 401. When the imported document carries a warning and failOnWarnings is set, AWS refuses the import 400 and reports the warnings in the message. Recorded message: "Warnings found during import:\n\tUnknown integration type 'bogus_proxy' for 'ANY /{proxy+}'. Ignoring." — fixed text is 'Warnings found during import:' followed by one tab-indented warning line per warning, and the warning line's own fixed text is "Unknown integration type '<type>' for '<method> <path>'. Ignoring." with the type, method and path taken from the imported document. No API is created.
Emulator: answers 201 and creates the API (x-amzn-errortype and $.message absent). The step-task#6 GetRestApis cluster then lists that extra API, which AWS's collection does not contain.
Why: failOnWarnings is the import gate CI pipelines and IaC tooling rely on to stop a bad OpenAPI document from being deployed. A client that imports with failonwarnings=true believes the document was clean, keeps going, and ends up with an API whose integrations were silently dropped; the stray API also pollutes GetRestApis for every later caller.
Fix: the ImportRestApi handler — the OpenAPI/Swagger ingest must collect warnings (unknown x-amazon-apigateway-integration type among them) and, when failonwarnings is true, abort the whole import with BadRequestException 400 carrying the 'Warnings found during import:' message instead of committing the API.
Traces: apigateway-import-rest-api-greedy-proxy-any-method-extension#task#5 (ImportRestApi, 400 vs 201), #task#6 (GetRestApis, 200 vs 200, key $.item[1] unexpected_present).

Cause 2 of 6: PutIntegration accepts a request-parameter mapping whose source is not a declared method request parameter (fixture apigateway-integration-request-parameter-mapping-source-validation, step task#5; consequence cluster step task#6).
AWS: Smithy PutIntegration — PUT /restapis/{restApiId}/resources/{resourceId}/methods/{httpMethod}/integration, code 201, input requestParameters: MapOfStringToString; error BadRequestException 400. A mapping value naming a method request parameter the method does not declare is refused 400. Recorded message: 'Invalid mapping expression specified: Validation Result: warnings : [], errors : [Invalid mapping expression parameter specified: method.request.querystring.notdeclared]' — fixed text is 'Invalid mapping expression specified: Validation Result: warnings : [], errors : [Invalid mapping expression parameter specified: <expression>]', with <expression> the offending mapping source from the request.
Emulator: answers 201 and stores the mapping; the follow-up GetIntegration (step task#6) then returns requestParameters carrying the integration.request.header.X entry AWS's recording does not have.
Why: the mapping validator is what tells an author their template references a parameter that will never be populated. Accepting it defers the failure to invoke time (where the header silently arrives empty), and makes an emulator-passing API fail at deploy time on real AWS.
Fix: PutIntegration's (and UpdateIntegration's patch path's) requestParameters validation — resolve each method.request.* source against the method's declared requestParameters and refuse unknown sources with the recorded BadRequestException message.
Traces: apigateway-integration-request-parameter-mapping-source-validation#task#5 (PutIntegration, 400 vs 201; cluster also covers #task#7), #task#6 (GetIntegration, 200 vs 200, key $.requestParameters.integration.request.header.X; cluster also covers #task#8).

Cause 3 of 6: CreateStage accepts a stage-variable key longer than 64 characters (fixture apigateway-stage-variable-name-value-and-length-constraints, step task#13; consequence cluster step task#14).
AWS: Smithy CreateStage — POST /restapis/{restApiId}/stages, code 201, input variables: MapOfStringToString; error BadRequestException 400. A variable key over the 64-character limit is refused 400 with message "The stage variable key '<key>' is too long.  The maximum length is 64." — fixed text is "The stage variable key '" ... "' is too long.  The maximum length is 64." (note the two spaces before 'The maximum'), with <key> the offending key from the request and 64 the documented limit.
Emulator: answers 201 and creates the stage. The step-task#14 GetStage cluster then answers 200 for a stage AWS never created, where AWS answers 404 NotFoundException with message 'Invalid stage identifier specified'.
Why: a client that relies on the service to bound stage-variable keys writes an over-long key, and the configuration then behaves differently (or is rejected) on real AWS; the extra stage also makes the emulator's GetStage report success where AWS reports not-found, so negative tests invert.
Fix: CreateStage's (and UpdateStage's patch path's) stage-variable validation — enforce the 64-character key limit and emit the recorded BadRequestException message; the stage must not be committed.
Traces: apigateway-stage-variable-name-value-and-length-constraints#task#13 (CreateStage, 400 vs 201), #task#14 (GetStage, 404 vs 200 — $.message 'Invalid stage identifier specified' missing).

Cause 4 of 6: CreateAuthorizer accepts a REQUEST authorizer with a blank identitySource and a non-zero result TTL (fixture authorizer-ttl-zero-waives-identity-source-requirement, step task#5; consequence cluster step task#11).
AWS: Smithy CreateAuthorizer — POST /restapis/{restApiId}/authorizers, code 201, input type: AuthorizerType required (TOKEN, REQUEST, COGNITO_USER_POOLS, JWT), identitySource: String, authorizerResultTtlInSeconds: NullableInteger; error BadRequestException 400. Recorded behavior: a REQUEST authorizer whose authorizerResultTtlInSeconds is non-zero (45 in the recording) and whose identitySource is blank/whitespace is refused 400 with the fixed message 'Invalid request input' (no interpolated values); the same fixture shows the create SUCCEEDING when the TTL is 0, i.e. caching is what makes an identity source mandatory.
Emulator: answers 201 and creates the authorizer; the step-task#11 GetAuthorizers cluster then lists it (name 'request-blank-source-ttl45', identitySource ' ', authorizerResultTtlInSeconds 45) where AWS's collection has no such entry.
Why: the rule exists because a cached authorizer with no identity source has no cache key. A client built against the emulator ships an authorizer configuration that real AWS refuses outright, and the emulator's authorizer collection diverges for every later read.
Fix: the CreateAuthorizer handler's cross-member validation — for type REQUEST, require a non-blank identitySource unless authorizerResultTtlInSeconds is 0, refusing with BadRequestException 400 'Invalid request input'.
Traces: authorizer-ttl-zero-waives-identity-source-requirement#task#5 (CreateAuthorizer, 400 vs 201), #task#11 (GetAuthorizers, 200 vs 200, key $.item[name="request-blank-source-ttl45"] extra).

Cause 5 of 6: CreateRestApi accepts a securityPolicy value the REST service does not support (fixture rest-api-create-security-policy-outside-enum, step task#3).
AWS: Smithy CreateRestApi — POST /restapis, code 201, input securityPolicy targeting enum SecurityPolicy (model values include TLS_1_0 and TLS_1_2); error BadRequestException 400. Although TLS_1_2 is a member of the modeled enum, the service refuses it on this path: recorded 400 with message 'Specified security policy is not supported: TLS_1_2' — fixed text 'Specified security policy is not supported: ' followed by the requested value from the request. (Contrast cause 2 of the message-text issue: a value OUTSIDE the enum gets the generic 'validation error detected' message; a modeled-but-unsupported value gets this one.)
Emulator: answers 201 and creates the API with that security policy.
Why: securityPolicy governs the TLS floor of the API's endpoint. A client that successfully sets an unsupported policy against the emulator both gets a configuration real AWS rejects and loses the signal that the policy it asked for is not in force.
Fix: the CreateRestApi handler's securityPolicy validation — accept only the values the REST surface supports and refuse the rest with the recorded BadRequestException message.
Traces: rest-api-create-security-policy-outside-enum#task#3 (CreateRestApi, 400 vs 201).

Cause 6 of 6: DeleteRestApi answers 202 for a REST API that does not exist instead of 404 (fixture apigateway-stage-method-settings-duplicate-spelling, step teardown#12).
AWS: Smithy DeleteRestApi — DELETE /restapis/{restApiId}, success code 202, output Unit; errors BadRequestException 400, ConflictException 409, NotFoundException 404, TooManyRequestsException 429, UnauthorizedException 401. A delete naming an id that is not present (already deleted, or never created) is refused 404 NotFoundException. The recording asserts the 404 status; it does not assert a message body for this step, so the message is not part of this requirement.
Emulator: answers 202 — the delete is idempotent, and the caller cannot tell a real deletion from a no-op.
Why: 404-vs-202 is how clients and IaC engines detect that a resource is already gone versus that their delete took effect; teardown logic and 'delete if exists' flows take the wrong branch, and a typo'd id looks like a successful delete.
Fix: the DeleteRestApi handler — look the restApiId up in state and return NotFoundException 404 when it is absent, rather than unconditionally returning the 202 success code.
Traces: apigateway-stage-method-settings-duplicate-spelling#teardown#12 (DeleteRestApi, 404 vs 202, key status).

Related but NOT covering: open issue 20261127T214652Z-apigateway-5-net-new-control-plane-validation-causes.md covers accessLogSettings/format and ImportRestApi/PutRestApi body and requestTemplates SIZE caps — different validators and different clusters; the ten clusters here are all reported with stub_path "" and owned_by []. Open issue 20261128T021230Z-apigateway-badrequestexception-messages-diverge-from-aws-wording-on.md is about message wording on validations the emulator DOES perform, not these missing ones.

## Evidence
Replay summary: trace_set_id simparity-wire-aws-v1, emulator_up true (health 200, data listener :45187 accepts), 238 fixtures replayed, 2301 steps (2242 passed, 59 mismatched, 0 errored, 0 blocked), score 97.4%, 42 divergence clusters, bootstrap_signal false. All ten clusters below: stub_path "", owned_by [].

Cause 1 — fixture apigateway-import-rest-api-greedy-proxy-any-method-extension, step task#5, operation ImportRestApi, divergence_key service=apigateway|ImportRestApi|status=400->201|keys=$.message,$headers.x-amzn-errortype,status:
  status: expected 400, got 201
  $.message: missing — expected "Warnings found during import:\n\tUnknown integration type 'bogus_proxy' for 'ANY /{proxy+}'. Ignoring.", got None
  $headers.x-amzn-errortype: missing (expected shaped error type, got None)
  Consequence cluster — same fixture, step task#6, operation GetRestApis, divergence_key service=apigateway|GetRestApis|status=200->200|keys=$.item[1]: $.item[1] unexpected_present — the emulator lists an extra RestApi (the one the import should have refused; its id/name/createdDate are per-run values and not the requirement).

Cause 2 — fixture apigateway-integration-request-parameter-mapping-source-validation, step task#5, operation PutIntegration, divergence_key service=apigateway|PutIntegration|status=400->201|keys=$.message,$headers.x-amzn-errortype,status, affected_count 2 (also #task#7):
  status: expected 400, got 201
  $.message: missing — expected 'Invalid mapping expression specified: Validation Result: warnings : [], errors : [Invalid mapping expression parameter specified: method.request.querystring.notdeclared]', got None
  Consequence cluster — same fixture, step task#6, operation GetIntegration, divergence_key service=apigateway|GetIntegration|status=200->200|keys=$.requestParameters.integration.request.header.X, affected_count 2 (also #task#8): the integration returned by the emulator carries the integration.request.header.X mapping that the refused PutIntegration would have created; AWS's recorded integration does not have that entry.

Cause 3 — fixture apigateway-stage-variable-name-value-and-length-constraints, step task#13, operation CreateStage, divergence_key service=apigateway|CreateStage|status=400->201|keys=$.message,$headers.x-amzn-errortype,status:
  status: expected 400, got 201
  $.message: missing — expected "The stage variable key 'kkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkk' is too long.  The maximum length is 64." (65-char key from the request; the literal key is a request value, the sentence and the limit are fixed text), got None
  Consequence cluster — same fixture, step task#14, operation GetStage, divergence_key service=apigateway|GetStage|status=404->200|keys=$.message,$headers.x-amzn-errortype,status: status expected 404 got 200; $.message expected 'Invalid stage identifier specified', got None (the emulator serves the stage it should not have created).

Cause 4 — fixture authorizer-ttl-zero-waives-identity-source-requirement, step task#5, operation CreateAuthorizer, divergence_key service=apigateway|CreateAuthorizer|status=400->201|keys=$.message,$headers.x-amzn-errortype,status:
  status: expected 400, got 201; $.message: missing — expected 'Invalid request input', got None
  Consequence cluster — same fixture, step task#11, operation GetAuthorizers, divergence_key service=apigateway|GetAuthorizers|status=200->200|keys=$.item[name="request-blank-source-ttl45"]: extra item {name 'request-blank-source-ttl45', type 'REQUEST', identitySource ' ', authorizerResultTtlInSeconds 45} present in the emulator's collection and absent from AWS's (the item's id and the Lambda ARN in it are per-run values).

Cause 5 — fixture rest-api-create-security-policy-outside-enum, step task#3, operation CreateRestApi, divergence_key service=apigateway|CreateRestApi|status=400->201|keys=$.message,$headers.x-amzn-errortype,status:
  status: expected 400, got 201; $.message: missing — expected 'Specified security policy is not supported: TLS_1_2', got None
  Smithy: SecurityPolicy enum includes TLS_1_0 and TLS_1_2, so this is a service-level support refusal, not an enum-membership one.

Cause 6 — fixture apigateway-stage-method-settings-duplicate-spelling, step teardown#12, operation DeleteRestApi, divergence_key service=apigateway|DeleteRestApi|status=404->202|keys=status:
  status: expected 404, got 202 (no body asserted)
  Smithy: DeleteRestApi DELETE /restapis/{restApiId}, success code 202, NotFoundException 404 modeled.

No per-run value is part of any requirement above: generated rest-api/authorizer/resource ids, timestamps and ARNs appear in the recorded bodies but the asserted divergences are the status codes, the presence of the refusal messages, and the presence/absence of objects in collections.

## Steps to Reproduce
1. git_clone(), then replay_wire_corpus(); the ten clusters are listed in Evidence (all service=apigateway, verdict mismatch).
2. Cause 1: POST /restapis?mode=import&failonwarnings=true with an OpenAPI document whose ANY /{proxy+} method declares x-amazon-apigateway-integration type 'bogus_proxy'. Expect 400 with "Warnings found during import:\n\tUnknown integration type 'bogus_proxy' for 'ANY /{proxy+}'. Ignoring."; actual 201. Then GET /restapis and confirm the API that should not exist is listed.
3. Cause 2: create a REST API + resource + method whose requestParameters do NOT declare method.request.querystring.notdeclared, then PUT .../integration with requestParameters {"integration.request.header.X":"method.request.querystring.notdeclared"}. Expect 400 'Invalid mapping expression specified: ...'; actual 201. GET the integration and see the mapping stored.
4. Cause 3: POST /restapis/{id}/stages with variables {"<65-character key>":"v"}. Expect 400 "The stage variable key '<key>' is too long.  The maximum length is 64."; actual 201. Then GET /restapis/{id}/stages/<stageName>: expect 404 'Invalid stage identifier specified', actual 200.
5. Cause 4: POST /restapis/{id}/authorizers with {"name":"request-blank-source-ttl45","type":"REQUEST","authType":"custom","authorizerUri":"<lambda invoke arn>","identitySource":" ","authorizerResultTtlInSeconds":45}. Expect 400 'Invalid request input'; actual 201. Repeat with authorizerResultTtlInSeconds 0 to confirm AWS (and the emulator) accept that form. GET /restapis/{id}/authorizers and see the extra entry.
6. Cause 5: POST /restapis with {"name":"x","securityPolicy":"TLS_1_2"}. Expect 400 'Specified security policy is not supported: TLS_1_2'; actual 201.
7. Cause 6: DELETE /restapis/{id} twice (or DELETE a never-created id). Expect the second call to answer 404 NotFoundException; actual 202.
