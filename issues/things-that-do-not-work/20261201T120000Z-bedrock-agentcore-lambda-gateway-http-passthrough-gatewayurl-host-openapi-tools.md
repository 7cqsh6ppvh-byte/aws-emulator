Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: bedrock-agentcore__lambda.gateway-http-request-interceptor-method-change-rejected bedrock-agentcore__lambda.gateway-http-target-interceptor-reads-gateway-client-context bedrock-agentcore__lambda.gateway-http-target-request-interceptor-input-is-http-version-1-0 bedrock-agentcore__lambda.gateway-http-target-request-interceptor-refusal-short-circuits-target-rejected bedrock-agentcore__lambda.gateway-http-target-response-interceptor-body-null-under-response-body-filter bedrock-agentcore__lambda.gateway-http-target-response-interceptor-receives-buffered-target-response bedrock-agentcore__lambda.gateway-passthrough-targets-reach-each-iam-auth-function-url-signed-by-the-gateway-role bedrock-agentcore__lambda.response-interceptor-payload-filter-nulls-response-body bedrock-agentcore__lambda.gateway-lambda-target-context-carries-message-version bedrock-agentcore__lambda.gateway-request-interceptor-short-circuit-never-reaches-lambda-target bedrock-agentcore__lambda.gateway-response-interceptor-receives-request-and-target-response bedrock-agentcore__lambda.gateway-openapi-target-signs-function-url-as-gateway-role bedrock-agentcore__lambda.gateway-authenticate-only-tool-call-without-ticket-rejected-by-interceptor bedrock-agentcore__lambda.gateway-authenticate-only-defers-to-request-interceptor-denial-rejected bedrock-agentcore__lambda.gateway-interceptor-authorization-header-reaches-lambda-target bedrock-agentcore__lambda.gateway-request-interceptor-output-without-version-is-refused bedrock-agentcore__lambda.code-based-evaluator-missing-lambda-function-rejected bedrock-agentcore__lambda.session-level-code-evaluator-given-trace-ids-rejected
Issue-Key: bedrock-agentcore__lambda.gateway-http-request-interceptor-method-change-rejected|run#25|AssertionError|assert status == 200, f"the passed-on request answered HTTP {status}: {seen!r}"
Issue-Key: bedrock-agentcore__lambda.gateway-http-target-interceptor-reads-gateway-client-context|run#29|AssertionError|assert status == 200, f"POST to the HTTP target answered HTTP {status}: {text[:300]!r}"
Issue-Key: bedrock-agentcore__lambda.gateway-http-target-request-interceptor-input-is-http-version-1-0|_echo#39|AssertionError|assert status == 200, f"POST through the gateway returned HTTP {status}: {text[:400]!r}"
Issue-Key: bedrock-agentcore__lambda.gateway-http-target-request-interceptor-refusal-short-circuits-target-rejected|run#35|AssertionError|assert control_answer is not None and control_answer.status_code == 200, (
Issue-Key: bedrock-agentcore__lambda.gateway-http-target-response-interceptor-body-null-under-response-body-filter|report#39|AssertionError|assert status == 200, f"POST through the gateway returned HTTP {status}: {text[:400]!r}"
Issue-Key: bedrock-agentcore__lambda.gateway-http-target-response-interceptor-receives-buffered-target-response|run#29|AssertionError|assert answer is not None and answer.status_code == 200, (
Issue-Key: bedrock-agentcore__lambda.gateway-passthrough-targets-reach-each-iam-auth-function-url-signed-by-the-gateway-role|run#14|AssertionError|assert status == 200, (
Issue-Key: bedrock-agentcore__lambda.response-interceptor-payload-filter-nulls-response-body|run#32|AssertionError|assert code == 203, (
Issue-Key: bedrock-agentcore__lambda.gateway-lambda-target-context-carries-message-version|_create_gateway#7|AssertionError|assert published.scheme == "https" and gateway_id in (published.hostname or ""), (
Issue-Key: bedrock-agentcore__lambda.gateway-request-interceptor-short-circuit-never-reaches-lambda-target|_create_gateway#11|AssertionError|assert published.scheme == "https" and gateway_id in (published.hostname or ""), (
Issue-Key: bedrock-agentcore__lambda.gateway-response-interceptor-receives-request-and-target-response|_create_gateway#8|AssertionError|assert published.scheme == "https" and gateway_id in (published.hostname or ""), (
Issue-Key: bedrock-agentcore__lambda.gateway-openapi-target-signs-function-url-as-gateway-role|run#29|AssertionError|assert tool in names, f"tools/list does not advertise {tool!r}: {names!r}"
Issue-Key: bedrock-agentcore__lambda.gateway-authenticate-only-tool-call-without-ticket-rejected-by-interceptor|run#35|AssertionError|assert status == 401, f"an unsigned call answered HTTP {status}, expected 401: {text[:300]!r}"
Issue-Key: bedrock-agentcore__lambda.gateway-authenticate-only-defers-to-request-interceptor-denial-rejected|run#54|AssertionError|assert bare_status == 401, (
Issue-Key: bedrock-agentcore__lambda.gateway-interceptor-authorization-header-reaches-lambda-target|run#44|AssertionError|assert got.get("authorization") == f"Bearer {seed[::-1]}", (
Issue-Key: bedrock-agentcore__lambda.gateway-request-interceptor-output-without-version-is-refused|run#46|JSONDecodeError|refused = json.loads(text)
Issue-Key: bedrock-agentcore__lambda.code-based-evaluator-missing-lambda-function-rejected|run#15|AssertionError|assert refused == ("ValidationException", (
Issue-Key: bedrock-agentcore__lambda.session-level-code-evaluator-given-trace-ids-rejected|_latency#37|AssertionError|raise AssertionError(f"the positive control saw nothing in {budget_s}s")
Issue-Commit: 9a637af8785040ebf21b1ec59675669c7bcc1963

# bedrock-agentcore__lambda: the gateway's HTTP passthrough path is not served, gatewayUrl's host does not name the gateway, an openapi/function-URL target contributes no tools, and four refusals still diverge (6 causes)

> _Note: these causes are the part of the bundle
> `20261127T140224Z-bedrock-agentcore-lambda-10-causes-code-based-evaluators.md` that its fix did
> NOT address. That bundle's other causes (code-based evaluators, gateway interceptors on the MCP
> surface, the Lambda-target client context, AUTHENTICATE_ONLY inbound auth) are fixed and the
> report is filed under `things-that-now-work`; everything below is still open and is filed here so
> no fix is claimed for it._

## Operation
tools/call

## Description

Cause 1 of 6: the gateway's non-MCP HTTP passthrough path is not served.
AWS: recorded behavior only: a gateway with an HTTP/openapi passthrough target serves
`POST <gatewayUrl-host>/<target>/<path>` by forwarding to the target (signing as the gateway role
for IAM-auth function URLs) and returning the target's response, with the gateway's request and
response interceptors applied — and the interceptor input for such a target is the HTTP flavour of
the contract (version `1.0`, the request/response under an `http` member rather than the `mcp` one),
whose `transformedHttpRequest` may not change the method and whose refusal short-circuits the target.
Emulator: those requests answer HTTP 404 — `{"__type":"UnknownService","message":"no emulated service
is registered for 'bedrock-agentcore'"}` for the host form, and
`{"__type":"ResourceNotFoundException","message":"This gateway serves no resource at this path"}` for
the gateway endpoint's own path, which serves `/mcp` and nothing else
(`service/mcp.rs::AddressedGateway::addresses_mcp_path`).
Why: HTTP passthrough targets are unreachable, and the `UnknownService` form tells the client the
service does not exist rather than naming the gateway or the path.
Fix: route and serve the gateway's passthrough HTTP paths in the gateway data plane, reusing the
interceptor pipeline (`service/mcp/interceptors.rs`) with the `http` flavour of its contract and
`service/mcp/role_signed_call.rs` for the forwarding.
Traces: bedrock-agentcore__lambda.gateway-http-request-interceptor-method-change-rejected,
bedrock-agentcore__lambda.gateway-http-target-interceptor-reads-gateway-client-context,
bedrock-agentcore__lambda.gateway-http-target-request-interceptor-input-is-http-version-1-0,
-refusal-short-circuits-target-rejected,
bedrock-agentcore__lambda.gateway-http-target-response-interceptor-body-null-under-response-body-filter,
-receives-buffered-target-response,
bedrock-agentcore__lambda.gateway-passthrough-targets-reach-each-iam-auth-function-url-signed-by-the-gateway-role,
bedrock-agentcore__lambda.response-interceptor-payload-filter-nulls-response-body.

Cause 2 of 6: CreateGateway announces a gatewayUrl whose host does not name the gateway.
AWS: recorded behavior only: the `gatewayUrl` is an https URL whose host names the gateway (the
gateway id plus the service's regional domain), so the MCP endpoint is addressable from the URL
alone.
Emulator: `https://127.0.0.1:<port>/_aws/bedrock-agentcore-gateway/<gatewayId>/mcp` — a loopback
host with the gateway id moved into the path. The choice is the tree-wide one every data plane
shares (`service_common::data_plane_addressing::reached_emulator_endpoint`, read by
`state::published_gateway_url`), so it cannot be changed for this service alone without diverging
from the other planes or publishing a host the loopback client cannot dial.
Why: a client that parses the host (for SigV4 host signing, SNI, or allow-listing) cannot derive the
gateway from the announced URL. Related: the resolved
20261102T055559Z-bedrock-agentcore-control-creategateway-and-getgateway-gateway-representation-diverges-gatewayurl-carries.md
covers the trailing `/mcp` path; the HOST naming is what these checks fail on, at their setup step.
Fix: the published-address decision for a gateway endpoint, in the shared addressing reading and in
`state::published_gateway_url`.
Traces: bedrock-agentcore__lambda.gateway-lambda-target-context-carries-message-version,
bedrock-agentcore__lambda.gateway-request-interceptor-short-circuit-never-reaches-lambda-target,
bedrock-agentcore__lambda.gateway-response-interceptor-receives-request-and-target-response.

Cause 3 of 6: an OpenAPI target over a Lambda function URL contributes no tools to tools/list.
AWS: recorded behavior only: an openapi target backed by an IAM-auth function URL is projected as
`<targetName>___<operationId>` in `tools/list`, and calling it reaches the function URL signed as
the gateway role.
Emulator: `tools/list` answers `[]` for such a gateway (`tools/list does not advertise
'fnurl…___echoCaller': []`): `ServingGateway::of` projects tools for an inline Lambda tool schema, a
REST-API-stage target and a connector target, and nothing for an openapi target.
Why: OpenAPI/function-URL targets are undiscoverable and uncallable.
Fix: the `tools/list` projection for openapi targets in the gateway data plane.
Traces: bedrock-agentcore__lambda.gateway-openapi-target-signs-function-url-as-gateway-role.

Cause 4 of 6: an unsigned call to a gateway MCP endpoint is answered 403 by the emulator's own
request-authentication layer before the gateway's 401 can be served.
AWS: recorded behavior only: a request carrying no SigV4 signature is refused HTTP 401
(unauthenticated), not 403.
Emulator: the gateway's own inbound authorizer now answers 401 `UnauthorizedException`
(`service/mcp.rs::unauthenticated`, pinned by four suites), but in the assembled emulator the
framework's request-authentication layer answers `403 {"__type":"AccessDenied","message":"Sign the
request with the emulator credentials"}` first, because the surface declares the SigV4 scheme and
the request carries no credential. That layer is in the agent-immutable `vendor/` tree.
Why: a client distinguishing "not authenticated" (401, re-sign and retry) from "not authorized"
(403, give up) takes the wrong branch.
Fix: the framework's unauthenticated-request refusal for a data-plane surface whose service words
that refusal itself — a core change, not a service one.
Traces: bedrock-agentcore__lambda.gateway-authenticate-only-tool-call-without-ticket-rejected-by-interceptor,
bedrock-agentcore__lambda.gateway-authenticate-only-defers-to-request-interceptor-denial-rejected.

Cause 5 of 6: a REQUEST interceptor's transformed request HEADERS do not reach the Lambda target.
AWS: recorded behavior only: a request interceptor may add headers to the transformed gateway
request, and the target invoked afterwards observes them (the recording reads an `authorization`
header the interceptor set).
Emulator: the interceptor's transformed BODY is delivered (that half is fixed), but the target sees
`Authorization None`: `ServingGateway::tool_call` builds the Lambda event from the transformed
body's `params.arguments` alone, and the transformed headers are dropped.
Why: an interceptor that mints or rewrites a credential for the target cannot hand it over, so the
authorization pattern the interceptor exists for does not work.
Fix: carry the transformed request's headers into the target invocation in the gateway's Lambda-target
path.
Traces: bedrock-agentcore__lambda.gateway-interceptor-authorization-header-reaches-lambda-target,
bedrock-agentcore__lambda.gateway-request-interceptor-output-without-version-is-refused.

Cause 6 of 6: two refusal messages still diverge from AWS's wording.
AWS: recorded behavior only. `CreateEvaluator` naming a Lambda function that does not exist is
refused with a `ValidationException` whose message the recording carries; a session-level code-based
evaluator given `evaluationTarget.traceIds` is refused, and the check's own positive control then
expects the same evaluator to be evaluated with nothing targeted.
Emulator: the create IS refused, with this tree's shared sentence for a function reference that
resolves to nothing ("Lambda function not found: <arn>. Verify the function ARN is correct and
retry.", `state/evaluators.rs::evaluator_lambda_not_found`); the recorded sentence for THIS operation
is not disclosed by the replay harness, which reports only what the emulator answered, so the
wording could not be matched. In the session-level check the refusal is served and the positive
control that follows it observes no invocation.
Why: the message is a requirement of a refusal, and a client matching AWS's text does not recognise
this one.
Fix: the message `CreateEvaluator`/`UpdateEvaluator` word this refusal with, and the positive-control
leg of the session-level evaluation.
Traces: bedrock-agentcore__lambda.code-based-evaluator-missing-lambda-function-rejected,
bedrock-agentcore__lambda.session-level-code-evaluator-given-trace-ids-rejected.

## Evidence
Cause 1 — actual HTTP 404 `{"__type":"UnknownService","message":"no emulated service is registered
for 'bedrock-agentcore'"}` / `{"__type":"ResourceNotFoundException","message":"This gateway serves no
resource at this path"}`; expected the target's own 200 response.
Cause 2 — actual `gatewayUrl` `https://127.0.0.1:34841/_aws/bedrock-agentcore-gateway/<gatewayId>/mcp`;
expected an https URL whose host names the gateway. The checks fail at their `_create_gateway` setup
step.
Cause 3 — actual `tools/list` `[]`; expected `['<target>___echoCaller']`.
Cause 4 — actual HTTP 403 `{"__type":"AccessDenied","message":"Sign the request with the emulator
credentials"}`; expected 401.
Cause 5 — actual the target saw `Authorization None`; expected the interceptor's `Bearer <value>`.
Cause 6 — actual `('ValidationException', 'Lambda function not found: <arn>. Verify the function ARN
is correct and retry.')`; expected the recorded sentence for this operation.

## Steps to Reproduce
Cause 1: CreateGateway (MCP) + an HTTP/openapi passthrough target, then POST
`<gateway host>/<target>/<path>`.
Cause 2: CreateGateway and inspect `gatewayUrl`.
Cause 3: add an openapi target over an IAM-auth Lambda function URL and send `tools/list`.
Cause 4: POST to a gateway MCP endpoint with no SigV4 signature.
Cause 5: attach a REQUEST interceptor that adds an `authorization` header to the transformed gateway
request, send a signed `tools/call`, and read what the target function observed.
Cause 6: CreateEvaluator (code-based) naming a function ARN nothing created, and read the refusal's
message.
