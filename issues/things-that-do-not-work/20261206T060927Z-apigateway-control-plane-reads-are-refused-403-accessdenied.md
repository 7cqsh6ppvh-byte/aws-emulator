Issue-Source: trace-sweep-divergence
Issue-Trace: apigateway-http-origin-header-on-signed-requests
Issue-Step: task#1
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: apigateway-http-origin-header-on-signed-requests apigateway-unsigned-presigned-and-iso-8859-1-header-requests-to-a-rest-api
Issue-Shape-Id: com.amazonaws.apigateway#BackplaneControlService
Issue-Key: apigateway|GetRestApi|4xx->4xx|$.message
Issue-Key: apigateway|GetRestApi|4xx->4xx|$headers.x-amzn-errortype
Issue-Key: apigateway|GetRestApi|4xx->4xx|status
Issue-Key: apigateway|GetApiKeys|2xx->4xx|$.item
Issue-Key: apigateway|GetApiKeys|2xx->4xx|status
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
Issue-Commit: 896c9a2655cd78b129d44a2c86b24cb202d2bc66

# apigateway control-plane reads are refused 403 AccessDenied where AWS serves the request (3 causes)

> _Note: this issue was identified against the code base at commit `896c9a2655cd78b129d44a2c86b24cb202d2bc66`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetRestApi

## Description
Three net-new causes in the API Gateway REST control plane, all the same fault: the emulator's front door refuses a control-plane request with HTTP 403 / x-amzn-ErrorType: AccessDenied and the emulator-authored sentence "Requests a browser sends from another site are refused", on the strength of request HEADERS alone, where AWS admits the request and answers the modelled result (a 200 body, or the operation's own modelled 404). No open issue carries these replay keys: 20261130T050522Z-apigateway-accepts-control-plane-requests-aws-refuses-so.md is the inverse fault (requests AWS refuses that the emulator accepts) and 20261127T214652Z-apigateway-7-net-new-execute-api-causes-sigv4.md concerns the execute-api data plane, not control-plane admission.

Cause 1 of 3: an Origin request header on a SigV4-signed GetRestApi is treated as a cross-site browser request and refused, instead of the operation resolving the identifier.
AWS: Smithy - GetRestApi GET /restapis/{restApiId}, output RestApi, errors BadRequestException(400), NotFoundException(404), TooManyRequestsException(429), UnauthorizedException(401). There is no AccessDenied error in the operation's closure and no CORS/Origin gate on the control plane: the Origin header is not part of the authorization decision, so a correctly signed request is admitted and the operation decides. Recorded response for a restApiId that names no API: HTTP 404 with x-amzn-ErrorType NotFoundException and message "Invalid API identifier specified <accountId>:<restApiId>" - fixed text "Invalid API identifier specified " followed by the caller's account id and the restApiId taken verbatim from the request path, colon-separated (in the recording that rendered as "Invalid API identifier specified 000000000000:sim2real-probe-apigw-orig-6c320814"; the account id and identifier are request/state values, not part of the requirement).
Emulator: answers HTTP 403, x-amzn-errortype "AccessDenied", message "Requests a browser sends from another site are refused" - a status, error code and message that exist nowhere in the model or in AWS's behaviour for this operation. The identifier is never resolved, so no 404 is produced.
Why: any SDK call made from, or proxied by, something that sets Origin (a browser console, a dev proxy, a signed request replayed with its original headers) gets an authorization failure instead of the resource or its NotFoundException. Clients branch on 403/AccessDenied as a credentials/permissions problem and stop retrying or start re-authenticating, where AWS tells them the API id is simply wrong.
Fix: the apigateway service's request-admission layer (the front door / CORS-origin gate that runs before operation dispatch) must not reject a control-plane request because an Origin header is present; once admitted, GetRestApi's handler emits its modelled NotFoundException with the "Invalid API identifier specified <accountId>:<restApiId>" message.
Traces: apigateway-http-origin-header-on-signed-requests#task#1 (expected 404, got 403).

Cause 2 of 3: the same Origin gate also refuses GetApiKeys, so a collection read that AWS answers 200 returns no collection at all.
AWS: Smithy - GetApiKeys GET /apikeys, output ApiKeys{warnings, items (jsonName "item"), position}, errors BadRequestException/NotFoundException/TooManyRequestsException/UnauthorizedException; again no AccessDenied and no Origin-based refusal. Recorded response: HTTP 200 with "item": [] for an account with no API keys.
Emulator: HTTP 403 AccessDenied with the same "Requests a browser sends from another site are refused" message; the body carries no "item" member.
Why: a client listing keys (or paginating them) sees a permissions failure rather than an empty page, so inventory, reconciliation and CDK/Terraform refresh paths abort instead of concluding "no keys exist".
Fix: same admission layer as cause 1 - the gate is operation-independent, so removing it must restore GetApiKeys' modelled 200 envelope (empty "item" list) as well.
Traces: apigateway-http-origin-header-on-signed-requests#task#2 (expected 200 with item: [], got 403).

Cause 3 of 3: after a sequence of unsigned, presigned-query and ISO-8859-1-header requests aimed at a REST API, a control-plane GetRestApi for an API that exists is refused 403 instead of returning the API.
AWS: Smithy - GetRestApi GET /restapis/{restApiId} returns RestApi{id, name, createdDate, apiKeySource, endpointConfiguration, disableExecuteApiEndpoint, rootResourceId, securityPolicy, tags, apiStatus, ...}. Recorded response: HTTP 200 carrying the whole RestApi view (apiKeySource "HEADER", apiStatus "AVAILABLE", disableExecuteApiEndpoint false, endpointConfiguration types ["EDGE"] with ipAddressType "ipv4", securityPolicy "TLS_1_0", empty tags, plus the API's own id/name/rootResourceId - those identifiers are state values, not requirements). Unusual request framing elsewhere in the session (an unsigned data-plane call, a presigned query-auth call, a header whose bytes are ISO-8859-1) does not change how a signed control-plane read is answered.
Emulator: HTTP 403 with every RestApi member absent.
Why: a client that provisions an API and then reads it back - the normal create-then-verify and the CloudFormation/CDK refresh path - is told it is not authorized to see an API it just created, and cannot distinguish that from a real credential failure.
Fix: the same apigateway admission layer plus its header decoding: a non-ASCII (ISO-8859-1) request header or a preceding presigned/unsigned request must not make the connection or the following signed control-plane request unauthorized. Hypothesis: the gate that produced causes 1 and 2 is also what fires here, since the refusal status is identical and the operation body is never reached.
Traces: apigateway-unsigned-presigned-and-iso-8859-1-header-requests-to-a-rest-api#task#8 (expected 200, got 403).

## Evidence
Cause 1 - fixture apigateway-http-origin-header-on-signed-requests, step task#1, GetRestApi: expected status 404 with $.message "Invalid API identifier specified <accountId>:<restApiId>" and x-amzn-errortype NotFoundException; got status 403, $.message "Requests a browser sends from another site are refused", $headers.x-amzn-errortype "AccessDenied".

Cause 2 - same fixture, step task#2, GetApiKeys: expected status 200 with $.item = []; got status 403 and $.item missing.

Cause 3 - fixture apigateway-unsigned-presigned-and-iso-8859-1-header-requests-to-a-rest-api, step task#8, GetRestApi: expected status 200 with $.apiKeySource "HEADER", $.apiStatus "AVAILABLE", $.disableExecuteApiEndpoint false, $.endpointConfiguration {ipAddressType: "ipv4", types: ["EDGE"]}, $.securityPolicy "TLS_1_0", $.tags {}, plus id/name/rootResourceId and a createdDate; got status 403 with all of those members absent.

In all three the diverging status/error code/message is emulator-authored: 403 + x-amzn-ErrorType AccessDenied + "Requests a browser sends from another site are refused" is not a modelled apigateway error (GetRestApi/GetApiKeys model only BadRequestException, NotFoundException, TooManyRequestsException, UnauthorizedException).

## Steps to Reproduce
Cause 1:
1. Send a correctly SigV4-signed GET /restapis/<an-identifier-that-names-no-api> to the apigateway control plane with an additional header `Origin: https://example.com`.
2. Expect 404, x-amzn-ErrorType: NotFoundException, message "Invalid API identifier specified <accountId>:<restApiId>"; observe 403, x-amzn-errortype AccessDenied, message "Requests a browser sends from another site are refused".

Cause 2:
3. With the same Origin header, send a signed GET /apikeys.
4. Expect 200 with body {"item": []}; observe 403 AccessDenied with the same message.

Cause 3:
5. CreateRestApi, then in the same session exercise the API with an unsigned request, a presigned (query-auth) request and a request carrying an ISO-8859-1-encoded header.
6. Send a signed GET /restapis/<id> for the API just created.
7. Expect 200 with the full RestApi view; observe 403.
