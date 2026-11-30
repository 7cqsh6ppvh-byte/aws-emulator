Issue-Source: trace-sweep-divergence
Issue-Trace: authorizer-ttl-zero-waives-identity-source-requirement
Issue-Step: task#2
Issue-Severity: LOW
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: authorizer-ttl-zero-waives-identity-source-requirement client-certificate-patch-op-outside-enum apigateway-iam-auth-agreement-endpoint-method-discovery apigw-envelope-test-invoke-request-validator-body apigw-envelope-test-invoke-selection-pattern-mapped-status
Issue-Shape-Id: com.amazonaws.apigateway#BackplaneControlService
Issue-Key: apigateway|CreateAuthorizer|2xx->2xx|$.id
Issue-Key: apigateway|GenerateClientCertificate|2xx->2xx|$.clientCertificateId
Issue-Key: apigateway|TestInvokeMethod|2xx->2xx|$.log
Issue-Commit: c24de9ee54eb0a1fc4ccf6438467bcfaa70a88f6

# apigateway 2xx bodies carry emulator-minted ids and execution logs of the wrong shape (3 causes)

> _Note: this issue was identified against the code base at commit `c24de9ee54eb0a1fc4ccf6438467bcfaa70a88f6`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateAuthorizer

## Description
THREE net-new causes on the apigateway (REST, BackplaneControlService) wire surface sharing ONE fault: the status is right and the body is well-formed, but a field the emulator MINTS itself has a different shape from the value AWS puts there — two generated identifiers and one execution log. The literal value of any one run is never the requirement; its shape is. All three causes must be closed before this issue is submitted.

Cause 1 of 3: CreateAuthorizer mints an authorizer id of the wrong shape (fixture authorizer-ttl-zero-waives-identity-source-requirement, step task#2).
AWS: Smithy CreateAuthorizer — POST /restapis/{restApiId}/authorizers, success code 201, output Authorizer{id, name, type, providerARNs, authType, authorizerUri, authorizerCredentials, identitySource, identityValidationExpression, authorizerResultTtlInSeconds}; errors BadRequestException 400, ConflictException 409, NotFoundException 404, LimitExceededException/TooManyRequestsException 429, UnauthorizedException 401. The model documents `id` only as the authorizer's identifier, so this is RECORDED BEHAVIOR ONLY: the recording shape-asserts $.id and the recorded token is a SHORT API Gateway sub-resource identifier of the form the service mints for authorizers (a 6-character lowercase alphanumeric token), not the 10-character form used for rest-api ids.
Emulator: answers 201 with a 10-character token (this run 'qt1vwbr6qr'), reported value_mismatch against the shape-asserted recording. Note the same emulator DOES mint 6-character ids for resources elsewhere in this corpus, so the minter is simply using the rest-api id shape for authorizers.
Why: the id is echoed into ARNs, authorizer references on methods, CloudFormation physical ids and client-side caches; tests and tooling that pin or size-validate an API Gateway sub-resource id see a token of a shape the service never emits.
Fix: the CreateAuthorizer handler's id minter (the shared apigateway identifier generator, selecting the per-resource-kind shape) — mint authorizer ids in the shape AWS uses for authorizers.
Traces: authorizer-ttl-zero-waives-identity-source-requirement#task#2 (CreateAuthorizer, 201 vs 201, key $.id; cluster also covers #task#7).

Cause 2 of 3: GenerateClientCertificate mints a clientCertificateId of the wrong shape (fixture client-certificate-patch-op-outside-enum, step setup#1).
AWS: Smithy GenerateClientCertificate — POST /clientcertificates, success code 201, output ClientCertificate{clientCertificateId, description, pemEncodedCertificate, createdDate, expirationDate, tags}; errors BadRequestException 400, ConflictException 409, LimitExceededException/TooManyRequestsException 429, UnauthorizedException 401. RECORDED BEHAVIOR ONLY, as cause 1: the recording shape-asserts $.clientCertificateId and the recorded token is a short API Gateway sub-resource identifier (6-character lowercase alphanumeric), not the 10-character rest-api id form.
Emulator: answers 201 with a 10-character token (this run 'ymau9uaj00'), reported value_mismatch against the shape assertion.
Why: the client-certificate id is what callers put in Stage$clientCertificateId and in UpdateClientCertificate paths; a token of a non-service shape breaks fixtures and validators that assert the identifier form.
Fix: the GenerateClientCertificate handler's id minter — same per-resource-kind identifier shape selection as cause 1.
Traces: client-certificate-patch-op-outside-enum#setup#1 (GenerateClientCertificate, 201 vs 201, key $.clientCertificateId).

Cause 3 of 3: TestInvokeMethod's execution log does not have the shape AWS emits (fixture apigateway-iam-auth-agreement-endpoint-method-discovery, step task#12).
AWS: Smithy TestInvokeMethod — POST /restapis/{restApiId}/resources/{resourceId}/methods/{httpMethod}, success code 200, output TestInvokeMethodResponse{status, body, headers, multiValueHeaders, log, latency}; errors BadRequestException 400, NotFoundException 404, TooManyRequestsException 429, UnauthorizedException 401. The model documents `log` only as the execution log for the test invoke, so this is RECORDED BEHAVIOR ONLY: the recording shape-asserts $.log (its per-run request id and timestamps are explicitly NOT asserted) and the emulator's rendering still fails that shape assertion, i.e. the log's LINE STRUCTURE — which lines are emitted and how their values are rendered — differs from the service's.
Emulator: answers 200 with a log whose per-line structure diverges from the recording. Observable differences in the emulated text, with the per-run request id and clock times ignored: method request headers are rendered as a JSON ARRAY ('Method request headers: []') where AWS renders a header map; an 'Integration type: MOCK' line is emitted; and the transformation lines AWS emits around the integration call are not in AWS's recorded sequence. Hypothesis: the emulator builds this log from its own templates rather than reproducing AWS's fixed line set and renderings for the integration type under test — the status (200) and every other TestInvokeMethodResponse member agree, so only the log text is at issue.
Why: the execution log is the whole point of TestInvokeMethod: console users and CI scripts grep it for the lines that prove which integration ran, what the request looked like after transformation and why a method failed. A log whose lines differ makes those greps miss and makes the emulator's test-invoke output unusable as a debugging artifact.
Fix: the TestInvokeMethod handler's execution-log builder — emit AWS's fixed line set, in AWS's order, with AWS's renderings (header maps as maps, the transformation lines the service logs for the integration type), keeping only the request id and timestamps per-run.
Traces: apigateway-iam-auth-agreement-endpoint-method-discovery#task#12 (TestInvokeMethod, 200 vs 200, key $.log; cluster also covers apigw-envelope-test-invoke-request-validator-body#task#9 and #task#10 and apigw-envelope-test-invoke-selection-pattern-mapped-status#task#10 and #task#11).

Excluded deliberately: the TestInvokeMethod `$.latency` cluster (fixture apigateway-resource-method-integration-full-lifecycle#task#23, expected 3, got 1) is a per-run timing value and is NOT filed here, and neither are the three clusters whose expected value is an unresolved fixture capture of a generated id.

Related but NOT covering: open issue 20261127T065843Z-apigateway-200-response-bodies-carry-emulator-minted-endpoints.md covers the GetExport servers[].url host and the GetApiKeys pagination `position` token (both reported under owned_by in this replay) — it does not cover authorizer/client-certificate id shapes or the TestInvokeMethod log. Open issue 20261129T031519Z-apigateway-2xx-bodies-carry-emulator-minted-endpoints-portal.md covers minted endpoints, portal domains and status messages, again not these three fields. All three clusters here are reported with stub_path "" and owned_by [].

## Evidence
Replay summary: trace_set_id simparity-wire-aws-v1, emulator_up true (health 200, data listener :45187 accepts), 238 fixtures replayed, 2301 steps (2242 passed, 59 mismatched, 0 errored, 0 blocked), score 97.4%, 42 divergence clusters, bootstrap_signal false. All three clusters: stub_path "", owned_by [].

Cause 1 — fixture authorizer-ttl-zero-waives-identity-source-requirement, step task#2, operation CreateAuthorizer, verdict mismatch, divergence_key service=apigateway|CreateAuthorizer|status=201->201|keys=$.id, affected_count 2 (also #task#7):
  status: expected 201, got 201 (no error involved)
  $.id: value_mismatch — expected '<shaped-not-asserted>' (a short API Gateway authorizer identifier, 6 lowercase alphanumeric characters in the recording), actual 'qt1vwbr6qr' (10 characters, this run's value; the FORM, not the literal, is the defect).

Cause 2 — fixture client-certificate-patch-op-outside-enum, step setup#1, operation GenerateClientCertificate, divergence_key service=apigateway|GenerateClientCertificate|status=201->201|keys=$.clientCertificateId:
  status: expected 201, got 201
  $.clientCertificateId: value_mismatch — expected '<shaped-not-asserted>' (short API Gateway identifier form), actual 'ymau9uaj00' (10 characters).
  For contrast, the same corpus shows the emulator minting a 6-character resource id ('70ftvv') in the GetResources cluster, so the shapes are selectable.

Cause 3 — fixture apigateway-iam-auth-agreement-endpoint-method-discovery, step task#12, operation TestInvokeMethod, divergence_key service=apigateway|TestInvokeMethod|status=200->200|keys=$.log, affected_count 5 (also apigw-envelope-test-invoke-request-validator-body#task#9, #task#10, apigw-envelope-test-invoke-selection-pattern-mapped-status#task#10, #task#11):
  status: expected 200, got 200; every other member of TestInvokeMethodResponse agrees.
  $.log: value_mismatch against a shape assertion ('<shaped-not-asserted>'). The emulator's log reads (per-run request id and timestamps elided):
    'Execution log for request <uuid>' / '<ts> : Starting execution for request: <uuid>' / '<ts> : HTTP Method: GET, Resource Path: /data-agreements/{agreementId}' / '<ts> : Method request path: {agreementId=dua-analytics-001}' / '<ts> : Method request query string: {}' / '<ts> : Method request headers: []' / '<ts> : Method request body before transformations: ' / '<ts> : Integration type: MOCK' / '<ts> : Method response body after transformations: {"agreementId": "dua-analytics-001", "served": "GET"}' / '<ts> : Method response headers: [Content-Type=application/json, X-Amzn-Trace-Id=...]' / '<ts> : Successfully completed execution' / '<ts> : Method completed with status: 200'
  The request id, the clock times and the X-Amzn-Trace-Id in that text are per-run values and are NOT the defect; the failing assertion is on the log's shape (line set and renderings — e.g. 'Method request headers: []' rendering a header map as an array, and the 'Integration type: MOCK' line).
  Smithy: TestInvokeMethod POST /restapis/{restApiId}/resources/{resourceId}/methods/{httpMethod}, code 200, output {status, body, headers, multiValueHeaders, log, latency}.

## Steps to Reproduce
1. git_clone(), then replay_wire_corpus(); the three clusters are in Evidence (all service=apigateway, verdict mismatch, 2xx on both sides).
2. Cause 1: POST /restapis/{restApiId}/authorizers with {"name":"a","type":"REQUEST","authType":"custom","authorizerUri":"<lambda invoke arn>","identitySource":"method.request.header.Auth","authorizerResultTtlInSeconds":0} and read $.id. Expect a short API Gateway authorizer identifier (6 lowercase alphanumeric characters, as recorded); actual a 10-character token.
3. Cause 2: POST /clientcertificates and read $.clientCertificateId. Expect the same short identifier form; actual a 10-character token. Compare with a resource id from GET /restapis/{id}/resources, which the emulator already mints 6 characters long.
4. Cause 3: create a resource + method with a MOCK integration, then POST /restapis/{id}/resources/{rid}/methods/GET with a pathWithQueryString, and read $.log. Compare its line set and renderings with the recorded AWS log for the same invoke (ignoring the request id and timestamps): the emulator renders 'Method request headers: []' for a header map, adds an 'Integration type: MOCK' line, and does not reproduce AWS's transformation-line sequence. Replay fixtures apigw-envelope-test-invoke-request-validator-body (steps task#9, task#10) and apigw-envelope-test-invoke-selection-pattern-mapped-status (steps task#10, task#11) to see the same cluster from the other two angles.
