Issue-Source: trace-sweep-divergence
Issue-Trace: apigateway-documentation-parts-location-status-enum-rejected
Issue-Step: task#3
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: apigateway-documentation-parts-location-status-enum-rejected apigateway-rest-api-endpoint-access-mode-enum-rejected-on-create-and-patch rest-api-create-security-policy-outside-enum gateway-response-delete-type-outside-enum-rejected gateway-response-read-type-outside-enum integration-response-transfer-mode-outside-enum-rejected usage-plan-quota-period-outside-enum-rejected documentation-part-status-code-pattern-rejected apigateway-rest-api-key-source-enum-rejected-on-create-and-patch
Issue-Shape-Id: com.amazonaws.apigateway#BackplaneControlService
Issue-Key: apigateway|GetDocumentationParts|4xx->4xx|$.message
Issue-Key: apigateway|CreateRestApi|4xx->4xx|$.message
Issue-Key: apigateway|DeleteGatewayResponse|4xx->4xx|$.message
Issue-Key: apigateway|GetGatewayResponse|4xx->4xx|$.message
Issue-Key: apigateway|PutIntegration|4xx->4xx|$.message
Issue-Key: apigateway|CreateUsagePlan|4xx->4xx|$.message
Issue-Key: apigateway|CreateDocumentationPart|4xx->4xx|$.message
Issue-Key: apigateway|UpdateRestApi|4xx->4xx|$.message
Issue-Commit: c24de9ee54eb0a1fc4ccf6438467bcfaa70a88f6

# apigateway 400 validation refusal messages diverge from AWS text (8 causes)

> _Note: this issue was identified against the code base at commit `c24de9ee54eb0a1fc4ccf6438467bcfaa70a88f6`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetDocumentationParts

## Description
EIGHT net-new causes on the apigateway (REST, BackplaneControlService) wire surface sharing ONE fault: the emulator refuses the request with the right HTTP status (400 BadRequestException) but renders the refusal MESSAGE differently from AWS. An error message is a requirement, so each of these eight is a separate divergence that must be closed before this issue is submitted.

Six of the eight are the same renderer bug: AWS renders the bracketed enum value set of a constraint-violation message in the service's own fixed order, and the emulator renders it in Smithy model DECLARATION order. For the two- and three-value enums the recorded AWS order is exactly the REVERSE of model order; for GatewayResponseType it is a different fixed permutation entirely, so the requirement is the recorded per-enum order, not 'reversed model order'. In every case the fixed text is '<N> validation error detected: Value '<value>' at '<member path>' failed to satisfy constraint: Member must satisfy enum value set: [<values>]' and the variable parts (value, member path) come from the request — only the bracketed list diverges.

Cause 1 of 8: GetDocumentationParts rejects an out-of-enum locationStatus with the value set in the wrong order (fixture apigateway-documentation-parts-location-status-enum-rejected, step task#3).
AWS: Smithy apigateway GetDocumentationParts — GET /restapis/{restApiId}/documentation/parts, code 200, input member locationStatus @httpQuery('locationStatus') targeting enum LocationStatusType; error BadRequestException 400. Recorded refusal message: "1 validation error detected: Value 'PARTIAL' at 'locationStatus' failed to satisfy constraint: Member must satisfy enum value set: [UNDOCUMENTED, DOCUMENTED]". Fixed text is everything but the quoted value, the member path and the bracketed list order; 'PARTIAL' and 'locationStatus' come from the request.
Emulator: same 400 and same text, but renders '[DOCUMENTED, UNDOCUMENTED]' — the LocationStatusType declaration order in the model (values: DOCUMENTED, UNDOCUMENTED).
Why: clients, SDK integration tests and CLI users read and assert on this message to discover the accepted value set; a message whose value list is ordered differently from AWS breaks golden-output comparisons and any documentation generated from the refusal.
Fix: the shared constraint-violation message renderer used by the apigateway input validator — the enum-value-set formatter must emit each enum's AWS-recorded order rather than iterating the model's declared member order.
Traces: apigateway-documentation-parts-location-status-enum-rejected#task#3 (GetDocumentationParts, 400 vs 400, key $.message).

Cause 2 of 8: CreateRestApi rejects an out-of-enum endpointAccessMode with the value set in the wrong order (fixture apigateway-rest-api-endpoint-access-mode-enum-rejected-on-create-and-patch, step task#1).
AWS: Smithy CreateRestApi — POST /restapis, code 201, input member endpointAccessMode targeting enum EndpointAccessMode (model values BASIC, STRICT); error BadRequestException 400. Recorded message: "1 validation error detected: Value 'RELAXED' at 'createRestApiInput.endpointAccessMode' failed to satisfy constraint: Member must satisfy enum value set: [STRICT, BASIC]".
Emulator: 400 with '[BASIC, STRICT]' (model declaration order).
Why: as cause 1.
Fix: as cause 1 (enum-value-set formatter).
Traces: apigateway-rest-api-endpoint-access-mode-enum-rejected-on-create-and-patch#task#1; the cluster also covers rest-api-create-security-policy-outside-enum#task#1 and #task#2.

Cause 3 of 8: DeleteGatewayResponse rejects an out-of-enum responseType with the 21 GatewayResponseType values in the wrong order (fixture gateway-response-delete-type-outside-enum-rejected, step task#3).
AWS: Smithy DeleteGatewayResponse — DELETE /restapis/{restApiId}/gatewayresponses/{responseType}, code 202, responseType an @httpLabel enum GatewayResponseType; error BadRequestException 400. Recorded message lists the set as [REQUEST_TOO_LARGE, RESOURCE_NOT_FOUND, AUTHORIZER_CONFIGURATION_ERROR, MISSING_AUTHENTICATION_TOKEN, BAD_REQUEST_BODY, INVALID_SIGNATURE, INVALID_API_KEY, BAD_REQUEST_PARAMETERS, AUTHORIZER_FAILURE, UNAUTHORIZED, INTEGRATION_TIMEOUT, ACCESS_DENIED, DEFAULT_4XX, DEFAULT_5XX, WAF_FILTERED, QUOTA_EXCEEDED, THROTTLED, API_CONFIGURATION_ERROR, UNSUPPORTED_MEDIA_TYPE, INTEGRATION_FAILURE, EXPIRED_TOKEN].
Emulator: 400 listing the model's declaration order (DEFAULT_4XX, DEFAULT_5XX, RESOURCE_NOT_FOUND, UNAUTHORIZED, INVALID_API_KEY, ACCESS_DENIED, ...). Note this permutation is NOT the reverse of model order, so a generic 'reverse the list' fix does not close it.
Why: as cause 1.
Fix: as cause 1 — GatewayResponseType needs its AWS-recorded ordering table.
Traces: gateway-response-delete-type-outside-enum-rejected#task#3.

Cause 4 of 8: GetGatewayResponse rejects an out-of-enum responseType with the same wrongly-ordered GatewayResponseType set (fixture gateway-response-read-type-outside-enum, step task#2).
AWS: Smithy GetGatewayResponse — GET /restapis/{restApiId}/gatewayresponses/{responseType}, code 200, responseType @httpLabel enum; error BadRequestException 400; recorded message as in cause 3.
Emulator: 400 with the model declaration order.
Why / Fix: as cause 3.
Traces: gateway-response-read-type-outside-enum#task#2 (cluster also covers #task#3).

Cause 5 of 8: PutIntegration rejects an out-of-enum responseTransferMode with the value set in the wrong order (fixture integration-response-transfer-mode-outside-enum-rejected, step task#3).
AWS: Smithy PutIntegration — PUT /restapis/{restApiId}/resources/{resourceId}/methods/{httpMethod}/integration, code 201, input member responseTransferMode targeting enum ResponseTransferMode (model values BUFFERED, STREAM); error BadRequestException 400. Recorded message: "1 validation error detected: Value 'CHUNKED' at 'putIntegrationInput.responseTransferMode' failed to satisfy constraint: Member must satisfy enum value set: [STREAM, BUFFERED]".
Emulator: 400 with '[BUFFERED, STREAM]'.
Why / Fix: as cause 1.
Traces: integration-response-transfer-mode-outside-enum-rejected#task#3.

Cause 6 of 8: CreateUsagePlan rejects an out-of-enum quota.period with the value set in the wrong order (fixture usage-plan-quota-period-outside-enum-rejected, step task#1).
AWS: Smithy CreateUsagePlan — POST /usageplans, code 201, input quota: QuotaSettings whose period targets enum QuotaPeriodType (model values DAY, WEEK, MONTH); error BadRequestException 400. Recorded message: "1 validation error detected: Value 'HOUR' at 'createUsagePlanInput.quota.period' failed to satisfy constraint: Member must satisfy enum value set: [MONTH, WEEK, DAY]".
Emulator: 400 with '[DAY, WEEK, MONTH]'.
Why / Fix: as cause 1.
Traces: usage-plan-quota-period-outside-enum-rejected#task#1 (cluster also covers #task#2).

Cause 7 of 8: CreateDocumentationPart's pattern-violation message quotes the regular expression without its anchors (fixture documentation-part-status-code-pattern-rejected, step task#2).
AWS: Smithy CreateDocumentationPart — POST /restapis/{restApiId}/documentation/parts, code 201; input location: DocumentationPartLocation whose statusCode member targets DocumentationPartLocationStatusCode with @pattern "^([1-5]\\d\\d|\\*|\\s*)$"; error BadRequestException 400. AWS quotes the pattern EXACTLY as the model declares it, anchors included: "1 validation error detected: Value '600' at 'createDocumentationPartInput.location.statusCode' failed to satisfy constraint: Member must satisfy regular expression pattern: ^([1-5]\\d\\d|\\*|\\s*)$". Fixed text is the sentence plus the model's pattern; the quoted value and member path come from the request.
Emulator: 400 with the same sentence but the pattern rendered as '([1-5]\\d\\d|\\*|\\s*)' — leading '^' and trailing '$' stripped.
Why: the quoted pattern is what a client (or a generated docs page, or a test asserting the constraint) copies to validate input locally; an unanchored pattern matches any string containing a legal substring, so a client that re-uses the advertised pattern accepts values the service rejects.
Fix: the apigateway input validator's pattern-violation message renderer — emit the @pattern trait's literal string, not a stripped/recompiled form.
Traces: documentation-part-status-code-pattern-rejected#task#2 (CreateDocumentationPart, 400 vs 400, key $.message).

Cause 8 of 8: UpdateRestApi's refusal of an invalid /endpointAccessMode patch uses the emulator's own wording instead of AWS's (fixture apigateway-rest-api-endpoint-access-mode-enum-rejected-on-create-and-patch, step task#4).
AWS: Smithy UpdateRestApi — PATCH /restapis/{restApiId}, code 200, input patchOperations: ListOfPatchOperation; error BadRequestException 400. A patch replacing /endpointAccessMode with a value outside EndpointAccessMode is refused 400 with the whole message being the fixed text 'Invalid endpoint access mode' — no value, member path or value list is interpolated on this path (unlike the create-time validator in cause 2).
Emulator: 400 with '/endpointAccessMode takes one of BASIC, STRICT, got "RELAXED"' — a generated message in the emulator's own patch-validator vocabulary.
Why: patch refusals are the messages infrastructure tooling surfaces to operators; a client or test matching AWS's 'Invalid endpoint access mode' sees an unrecognised string, and the emulator's form additionally leaks its internal JSON-pointer/'takes one of' phrasing into a public API.
Fix: the UpdateRestApi handler's patch-operation validator — emit AWS's fixed BadRequestException text for an invalid endpointAccessMode patch instead of the generic '<pointer> takes one of ... , got ...' template.
Traces: apigateway-rest-api-endpoint-access-mode-enum-rejected-on-create-and-patch#task#4 (cluster also covers apigateway-rest-api-key-source-enum-rejected-on-create-and-patch#task#4, the same generic template for /apiKeySource).

Related but NOT covering: open issue 20261128T021230Z-apigateway-badrequestexception-messages-diverge-from-aws-wording-on.md owns the CreateStage stage-variable-NAME message cluster (the replay reports that one under owned_by) and four other control-plane wordings; it does not carry any of the eight clusters above — all eight are reported with stub_path "" and owned_by []. Open issue 20261128T021230Z-apigateway-unrecognised-enum-values-on-api-integration-stage.md concerns apigatewayv2 enum coercion, not these REST message texts.

## Evidence
Replay summary: trace_set_id simparity-wire-aws-v1, emulator_up true (health 200, data listener :45187 accepts), 238 fixtures replayed, 2301 steps (2242 passed, 59 mismatched, 0 errored, 0 blocked), score 97.4%, 42 divergence clusters, bootstrap_signal false. Every cluster below carries stub_path "" and owned_by [].

Cause 1 — fixture apigateway-documentation-parts-location-status-enum-rejected, step task#3, operation GetDocumentationParts, verdict mismatch, divergence_key service=apigateway|GetDocumentationParts|status=400->400|keys=$.message; status 400 expected and 400 actual.
  Expected $.message: "1 validation error detected: Value 'PARTIAL' at 'locationStatus' failed to satisfy constraint: Member must satisfy enum value set: [UNDOCUMENTED, DOCUMENTED]"
  Actual   $.message: "1 validation error detected: Value 'PARTIAL' at 'locationStatus' failed to satisfy constraint: Member must satisfy enum value set: [DOCUMENTED, UNDOCUMENTED]"
  Smithy: LocationStatusType values [DOCUMENTED, UNDOCUMENTED] — i.e. the emulator emits declaration order.

Cause 2 — fixture apigateway-rest-api-endpoint-access-mode-enum-rejected-on-create-and-patch, step task#1, operation CreateRestApi, divergence_key service=apigateway|CreateRestApi|status=400->400|keys=$.message, affected_count 3 (also rest-api-create-security-policy-outside-enum#task#1, #task#2).
  Expected: "... at 'createRestApiInput.endpointAccessMode' ... enum value set: [STRICT, BASIC]"
  Actual:   "... enum value set: [BASIC, STRICT]"
  Smithy: EndpointAccessMode values [BASIC, STRICT].

Cause 3 — fixture gateway-response-delete-type-outside-enum-rejected, step task#3, operation DeleteGatewayResponse, divergence_key service=apigateway|DeleteGatewayResponse|status=400->400|keys=$.message.
  Expected list order: [REQUEST_TOO_LARGE, RESOURCE_NOT_FOUND, AUTHORIZER_CONFIGURATION_ERROR, MISSING_AUTHENTICATION_TOKEN, BAD_REQUEST_BODY, INVALID_SIGNATURE, INVALID_API_KEY, BAD_REQUEST_PARAMETERS, AUTHORIZER_FAILURE, UNAUTHORIZED, INTEGRATION_TIMEOUT, ACCESS_DENIED, DEFAULT_4XX, DEFAULT_5XX, WAF_FILTERED, QUOTA_EXCEEDED, THROTTLED, API_CONFIGURATION_ERROR, UNSUPPORTED_MEDIA_TYPE, INTEGRATION_FAILURE, EXPIRED_TOKEN]
  Actual list order:   [DEFAULT_4XX, DEFAULT_5XX, RESOURCE_NOT_FOUND, UNAUTHORIZED, INVALID_API_KEY, ACCESS_DENIED, AUTHORIZER_FAILURE, AUTHORIZER_CONFIGURATION_ERROR, INVALID_SIGNATURE, EXPIRED_TOKEN, MISSING_AUTHENTICATION_TOKEN, INTEGRATION_FAILURE, INTEGRATION_TIMEOUT, API_CONFIGURATION_ERROR, UNSUPPORTED_MEDIA_TYPE, BAD_REQUEST_PARAMETERS, BAD_REQUEST_BODY, REQUEST_TOO_LARGE, THROTTLED, QUOTA_EXCEEDED, WAF_FILTERED] — identical to Smithy GatewayResponseType declaration order.

Cause 4 — fixture gateway-response-read-type-outside-enum, step task#2, operation GetGatewayResponse, divergence_key service=apigateway|GetGatewayResponse|status=400->400|keys=$.message, affected_count 2 (also #task#3); same expected/actual orderings as cause 3.

Cause 5 — fixture integration-response-transfer-mode-outside-enum-rejected, step task#3, operation PutIntegration, divergence_key service=apigateway|PutIntegration|status=400->400|keys=$.message.
  Expected: "... at 'putIntegrationInput.responseTransferMode' ... enum value set: [STREAM, BUFFERED]"; Actual: "[BUFFERED, STREAM]". Smithy ResponseTransferMode values [BUFFERED, STREAM].

Cause 6 — fixture usage-plan-quota-period-outside-enum-rejected, step task#1, operation CreateUsagePlan, divergence_key service=apigateway|CreateUsagePlan|status=400->400|keys=$.message, affected_count 2 (also #task#2).
  Expected: "... at 'createUsagePlanInput.quota.period' ... enum value set: [MONTH, WEEK, DAY]"; Actual: "[DAY, WEEK, MONTH]". Smithy QuotaPeriodType values [DAY, WEEK, MONTH].

Cause 7 — fixture documentation-part-status-code-pattern-rejected, step task#2, operation CreateDocumentationPart, divergence_key service=apigateway|CreateDocumentationPart|status=400->400|keys=$.message.
  Expected: "... failed to satisfy constraint: Member must satisfy regular expression pattern: ^([1-5]\\d\\d|\\*|\\s*)$"
  Actual:   "... regular expression pattern: ([1-5]\\d\\d|\\*|\\s*)"
  Smithy: DocumentationPartLocation$statusCode -> DocumentationPartLocationStatusCode @pattern "^([1-5]\\d\\d|\\*|\\s*)$" — the anchors are part of the declared pattern.

Cause 8 — fixture apigateway-rest-api-endpoint-access-mode-enum-rejected-on-create-and-patch, step task#4, operation UpdateRestApi, divergence_key service=apigateway|UpdateRestApi|status=400->400|keys=$.message, affected_count 2 (also apigateway-rest-api-key-source-enum-rejected-on-create-and-patch#task#4).
  Expected $.message: 'Invalid endpoint access mode'
  Actual   $.message: '/endpointAccessMode takes one of BASIC, STRICT, got "RELAXED"'
  Smithy: UpdateRestApi PATCH /restapis/{restApiId}, code 200, errors BadRequestException 400 / ConflictException 409 / NotFoundException 404 / LimitExceededException 429 / TooManyRequestsException 429 / UnauthorizedException 401.

In all eight the status (400) and the error class (BadRequestException) agree; only the message text diverges. No per-run value is asserted in any of these messages — the quoted values ('PARTIAL', 'RELAXED', 'CHUNKED', 'HOUR', '600', 'DEFAULT_6XX') are request inputs reproduced verbatim by both sides.

## Steps to Reproduce
1. git_clone(), then replay_wire_corpus() and read the eight clusters with keys=$.message listed in Evidence (all under service=apigateway, verdict mismatch, 400 vs 400).
2. Enum-order causes (1-6), by hand against the emulator's apigateway endpoint:
   - GET /restapis/{restApiId}/documentation/parts?locationStatus=PARTIAL
   - POST /restapis with body {"name":"x","endpointAccessMode":"RELAXED"}
   - DELETE /restapis/{restApiId}/gatewayresponses/DEFAULT_6XX and GET /restapis/{restApiId}/gatewayresponses/DEFAULT_6XX
   - PUT /restapis/{id}/resources/{rid}/methods/GET/integration with {"type":"MOCK","responseTransferMode":"CHUNKED"}
   - POST /usageplans with {"name":"x","quota":{"limit":1,"period":"HOUR"}}
   Each answers 400; compare the bracketed enum list in $.message with the expected order in Evidence. The emulator's order equals the Smithy declaration order every time.
3. Pattern cause (7): POST /restapis/{restApiId}/documentation/parts with location {"type":"RESPONSE","statusCode":"600"} and properties "{}". Expect the message to quote ^([1-5]\\d\\d|\\*|\\s*)$ including anchors; actual drops them.
4. Patch cause (8): PATCH /restapis/{restApiId} with patchOperations [{"op":"replace","path":"/endpointAccessMode","value":"RELAXED"}]. Expect 400 with exactly 'Invalid endpoint access mode'; actual is '/endpointAccessMode takes one of BASIC, STRICT, got "RELAXED"'. Repeat with /apiKeySource to see the same generic template.
