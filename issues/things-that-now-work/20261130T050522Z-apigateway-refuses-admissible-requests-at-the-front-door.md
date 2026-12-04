Issue-Source: trace-sweep-divergence
Issue-Trace: apigateway-unsigned-presigned-and-iso-8859-1-header-requests-to-a-rest-api
Issue-Step: task#2
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: apigateway-unsigned-presigned-and-iso-8859-1-header-requests-to-a-rest-api apigateway-http-origin-header-on-signed-requests
Issue-Shape-Id: com.amazonaws.apigateway#BackplaneControlService
Issue-Key: apigateway|GetRestApi|4xx->4xx|$.message
Issue-Key: apigateway|GetRestApi|4xx->4xx|$headers.content-type
Issue-Key: apigateway|GetRestApi|4xx->4xx|$headers.x-amzn-errortype
Issue-Key: apigateway|GetRestApi|4xx->4xx|status
Issue-Key: apigateway|GetResources|4xx->4xx|$.message
Issue-Key: apigateway|GetResources|4xx->4xx|$headers.content-type
Issue-Key: apigateway|GetResources|4xx->4xx|$headers.x-amzn-errortype
Issue-Key: apigateway|GetResources|4xx->4xx|status
Issue-Key: apigateway|GetRestApi|2xx->4xx|$.apiKeySource
Issue-Key: apigateway|GetRestApi|2xx->4xx|$.apiStatus
Issue-Key: apigateway|GetRestApi|2xx->4xx|$.createdDate
Issue-Key: apigateway|GetRestApi|2xx->4xx|$.disableExecuteApiEndpoint
Issue-Key: apigateway|GetRestApi|2xx->4xx|$.endpointConfiguration
Issue-Key: apigateway|GetRestApi|2xx->4xx|$.id
Issue-Key: apigateway|GetRestApi|2xx->4xx|$.name
Issue-Key: apigateway|GetRestApi|2xx->4xx|$.rootResourceId
Issue-Key: apigateway|GetRestApi|2xx->4xx|$.securityPolicy
Issue-Key: apigateway|GetRestApi|2xx->4xx|$.tags
Issue-Key: apigateway|GetRestApi|2xx->4xx|status
Issue-Key: apigateway|GetApiKeys|2xx->4xx|$.item
Issue-Key: apigateway|GetApiKeys|2xx->4xx|status
Issue-Commit: c24de9ee54eb0a1fc4ccf6438467bcfaa70a88f6

# apigateway refuses admissible requests at the front door and leaks the router's own error (5 clusters)

> _Note: this issue was identified against the code base at commit `c24de9ee54eb0a1fc4ccf6438467bcfaa70a88f6`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetRestApi

## Description
THREE net-new causes (five divergence clusters) on the apigateway (REST, BackplaneControlService) wire surface sharing ONE fault: the emulator decides whether to ADMIT a request on criteria AWS does not use, so requests AWS serves (or refuses with a specific modeled error) come back with the wrong status, the wrong error type and a message from the emulator's own plumbing. ALL five clusters must pass before this issue is submitted.

Cause 1 of 3: an UNSIGNED request to the apigateway endpoint is answered 404 UnknownService by the emulator's request router instead of 403 'Missing Authentication Token' (fixture apigateway-unsigned-presigned-and-iso-8859-1-header-requests-to-a-rest-api, steps task#2 and task#4).
AWS: Smithy apigateway GetRestApi — GET /restapis/{restApiId}, code 200; GetResources — GET /restapis/{restApiId}/resources, code 200; both model UnauthorizedException 401 and the service's REST front door answers an unauthenticated request 403. Recorded refusal: HTTP 403, Content-Type 'application/json', body {"message":"Missing Authentication Token"} with an x-amzn-errortype header (shape-asserted). The whole message is fixed text — nothing is interpolated from the request.
Emulator: answers 404 with Content-Type 'application/x-amz-json-1.1', x-amzn-errortype 'UnknownService' and message 'could not resolve a target service from the request (no SigV4 credential scope, X-Amz-Target, or Host header)'. That is the emulator's multi-service dispatcher reporting that it could not pick a service because there was no SigV4 credential scope to read — an internal routing diagnostic surfaced as the API's error.
Why: every SDK and every browser/curl client distinguishes 'you are not authenticated' (403, retry with credentials) from 'no such API' (404, give up) — and REST clients parse application/json error bodies, not the JSON-1.1 RPC envelope. A client probing an endpoint without credentials concludes the API does not exist, SDK error mapping produces an UnknownService-shaped failure no apigateway client models, and the internal 'could not resolve a target service' wording leaks emulator internals onto the wire.
Fix: the front-door/router error path — when a request addresses the apigateway REST surface (path shape or Host) but carries no usable authentication, answer 403 with Content-Type application/json, the modeled error type header, and the fixed body {"message":"Missing Authentication Token"}, instead of falling through to the dispatcher's UnknownService 404.
Traces: apigateway-unsigned-presigned-and-iso-8859-1-header-requests-to-a-rest-api#task#2 (GetRestApi, 403 vs 404; cluster also covers #task#3) and #task#4 (GetResources, 403 vs 404).

Cause 2 of 3: a correctly authorized request in this fixture's presigned / ISO-8859-1-header form is refused 403 instead of served 200 (fixture apigateway-unsigned-presigned-and-iso-8859-1-header-requests-to-a-rest-api, step task#8).
AWS: Smithy GetRestApi — GET /restapis/{restApiId}, code 200, output RestApi{id, name, createdDate, apiKeySource, endpointConfiguration, disableExecuteApiEndpoint, rootResourceId, securityPolicy, apiStatus, tags, ...}; errors BadRequestException 400, NotFoundException 404, TooManyRequestsException 429, UnauthorizedException 401. Recorded behavior: AWS authorizes this request and answers 200 with the full RestApi view (apiKeySource 'HEADER', apiStatus 'AVAILABLE', disableExecuteApiEndpoint false, endpointConfiguration {types:['EDGE'], ipAddressType:'ipv4'}, securityPolicy 'TLS_1_0', tags {}; the id, name, rootResourceId and createdDate are per-run values). Per the fixture's own subject, the authorization this step uses is the non-standard-but-valid form AWS accepts — query-string (presigned) credentials and/or header values carrying ISO-8859-1 bytes — which the SigV4 canonicalisation rules admit.
Emulator: answers 403 and the body carries none of the RestApi members, i.e. it rejects the credential form outright.
Why: presigned/query-authorized requests and non-ASCII header values are both legitimate on AWS. A client that signs this way (or merely sends a Latin-1 description header) is locked out of the whole control plane against the emulator while the identical call succeeds on AWS.
Fix: the SigV4 verification path at the front door — accept query-string credential presentation and canonicalise non-ASCII (ISO-8859-1) header values per the signing spec rather than failing the signature and answering 403.
Traces: apigateway-unsigned-presigned-and-iso-8859-1-header-requests-to-a-rest-api#task#8 (GetRestApi, 200 vs 403, keys $.id,$.name,$.apiKeySource,$.apiStatus,$.createdDate,$.disableExecuteApiEndpoint,$.endpointConfiguration,$.rootResourceId,$.securityPolicy,$.tags,status).

Cause 3 of 3: a SigV4-signed control-plane request carrying an Origin header is refused 403 AccessDenied as cross-site instead of being served (fixture apigateway-http-origin-header-on-signed-requests, steps task#1 and task#2).
AWS: Smithy GetRestApi — GET /restapis/{restApiId}; GetApiKeys — GET /apikeys, code 200, output ApiKeys{warnings, items jsonName 'item', position}. Recorded behavior: AWS ignores the Origin header on a signed request and processes it normally — step task#1 asks for an api id that is really an API NAME, so AWS answers 404 NotFoundException with message 'Invalid API identifier specified 000000000000:sim2real-probe-apigw-orig-00edc250', whose fixed text is 'Invalid API identifier specified ' followed by '<accountId>:<identifier>' taken from the caller's account and the request's path label; step task#2 answers 200 with an empty api-key collection (item []).
Emulator: answers both 403 with x-amzn-errortype 'AccessDenied' and message 'Requests a browser sends from another site are refused' — a CORS/cross-site policy applied to signed, non-browser traffic.
Why: Origin is a header any proxy, console, test harness or SDK middleware may attach; AWS does not use it to authorize SigV4 traffic. The emulator turns a legitimate signed call into AccessDenied, so a caller behind such a proxy cannot use the control plane at all, and the negative case (a bad identifier) reports the wrong status, wrong error type and wrong message.
Fix: the front door's cross-site/Origin check — do not apply browser-origin refusal to SigV4-signed requests; let the operation run and return its own result (200, or NotFoundException 404 with 'Invalid API identifier specified <accountId>:<identifier>').
Traces: apigateway-http-origin-header-on-signed-requests#task#1 (GetRestApi, 404 vs 403, keys $.message,$headers.x-amzn-errortype,status), #task#2 (GetApiKeys, 200 vs 403, keys $.item,status).

All five clusters are the emulator's own refusals — nothing here is a runner tooling, TLS or name-resolution failure, and no per-run value is asserted (the 403/404 statuses, the error types, the fixed message texts and the presence of the success bodies are).

Related but NOT covering: open issue 20261127T214652Z-apigateway-7-net-new-execute-api-causes-sigv4.md concerns the execute-api DATA plane (SigV4 credential scope not checked on invokes, resource-policy deny, gateway responses) — different surface and different clusters. The replay reports all five clusters below with stub_path "" and owned_by [].

## Evidence
Replay summary: trace_set_id simparity-wire-aws-v1, emulator_up true (health 200, data listener :45187 accepts), 238 fixtures replayed, 2301 steps (2242 passed, 59 mismatched, 0 errored, 0 blocked), score 97.4%, 42 divergence clusters, bootstrap_signal false. All five clusters: stub_path "", owned_by [].

Cause 1 — fixture apigateway-unsigned-presigned-and-iso-8859-1-header-requests-to-a-rest-api, step task#2, operation GetRestApi, divergence_key service=apigateway|GetRestApi|status=403->404|keys=$.message,$headers.content-type,$headers.x-amzn-errortype,status, affected_count 2 (also #task#3):
  status: expected 403, got 404
  $.message: expected 'Missing Authentication Token', got 'could not resolve a target service from the request (no SigV4 credential scope, X-Amz-Target, or Host header)'
  $headers.content-type: expected 'application/json', got 'application/x-amz-json-1.1'
  $headers.x-amzn-errortype: expected a shaped apigateway error type, got 'UnknownService'
  Same shape at step task#4, operation GetResources, divergence_key service=apigateway|GetResources|status=403->404|keys=$.message,$headers.content-type,$headers.x-amzn-errortype,status.

Cause 2 — same fixture, step task#8, operation GetRestApi, divergence_key service=apigateway|GetRestApi|status=200->403|keys=$.apiKeySource,$.apiStatus,$.createdDate,$.disableExecuteApiEndpoint,$.endpointConfiguration,$.id,$.name,$.rootResourceId,$.securityPolicy,$.tags,status:
  status: expected 200, got 403
  all RestApi members missing from the emulator's body; expected apiKeySource 'HEADER', apiStatus 'AVAILABLE', disableExecuteApiEndpoint false, endpointConfiguration {'ipAddressType':'ipv4','types':['EDGE']}, securityPolicy 'TLS_1_0', tags {}, createdDate shaped-not-asserted, and id/name/rootResourceId per-run values.

Cause 3 — fixture apigateway-http-origin-header-on-signed-requests, step task#1, operation GetRestApi, divergence_key service=apigateway|GetRestApi|status=404->403|keys=$.message,$headers.x-amzn-errortype,status:
  status: expected 404, got 403
  $.message: expected 'Invalid API identifier specified 000000000000:sim2real-probe-apigw-orig-00edc250' (fixed text 'Invalid API identifier specified ' + '<accountId>:<identifier from the path label>'; the account and the probe name are request/state values), got 'Requests a browser sends from another site are refused'
  $headers.x-amzn-errortype: expected a shaped apigateway error type, got 'AccessDenied'
  Same fixture, step task#2, operation GetApiKeys, divergence_key service=apigateway|GetApiKeys|status=200->403|keys=$.item,status: status expected 200, got 403; $.item missing (expected []).

Smithy for reference: GetRestApi GET /restapis/{restApiId} code 200, errors BadRequestException 400 / NotFoundException 404 / TooManyRequestsException 429 / UnauthorizedException 401; GetResources GET /restapis/{restApiId}/resources code 200; GetApiKeys GET /apikeys code 200, output ApiKeys{warnings, items jsonName 'item', position}.

## Steps to Reproduce
1. git_clone(), then replay_wire_corpus(); the five clusters are in Evidence (all service=apigateway, verdict mismatch).
2. Cause 1: send an UNSIGNED request to the emulator's apigateway endpoint, e.g. `curl -i <endpoint>/restapis/abc123` and `curl -i <endpoint>/restapis/abc123/resources` with no Authorization header. Expect HTTP 403, Content-Type application/json, body {"message":"Missing Authentication Token"} and an apigateway error type header. Actual: 404, application/x-amz-json-1.1, x-amzn-errortype UnknownService, message 'could not resolve a target service from the request (no SigV4 credential scope, X-Amz-Target, or Host header)'.
3. Cause 2: replay fixture apigateway-unsigned-presigned-and-iso-8859-1-header-requests-to-a-rest-api and stop at step task#8 — the authorized GetRestApi in that fixture's presigned / ISO-8859-1-header form. Expect 200 with the full RestApi body; actual 403 with no RestApi members. By hand: repeat GetRestApi with query-string (presigned) SigV4 credentials, and again with a header whose value contains ISO-8859-1 bytes, to see which form the 403 falls out of.
4. Cause 3: sign a normal GetRestApi (SigV4) and add `Origin: https://example.com`; do the same for GET /apikeys. Expect the operations to run — 404 'Invalid API identifier specified <account>:<identifier>' for an identifier that is not an api id, 200 {"item":[]} for the empty key collection. Actual: both 403 with x-amzn-errortype AccessDenied and message 'Requests a browser sends from another site are refused'.
