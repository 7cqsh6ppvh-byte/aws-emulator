Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: apigatewayv2.route-throttling-returns-429-while-twin-route-serves apigatewayv2.deploy-apigatewayv2-1-http-api-cors-removed-in-place-then-api-replaced
Issue-Shape-Id: com.amazonaws.apigatewayv2#ApiGatewayV2
Issue-Key: apigatewayv2.route-throttling-returns-429-while-twin-route-serves|_poll_until#17|Timeout|time.sleep(interval_s)
Issue-Key: apigatewayv2.deploy-apigatewayv2-1-http-api-cors-removed-in-place-then-api-replaced|_poll_http#65|Timeout|time.sleep(interval_s)
Issue-Commit: 929198105259aedecc9dc126a54f647e5f2abf10

# apigatewayv2: per-route throttling and the CFN CORS-removal / API-replacement flow both reach no verdict — each scenario spins to the 60 s cap (2 causes)

> _Note: this issue was identified against the code base at commit `929198105259aedecc9dc126a54f647e5f2abf10`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateStage

## Description
Two net-new root causes of the apigatewayv2 execute-api data plane, each grounded in one failing behavioral check that is killed at the suite's 60 s cap ("Check timed out after 60.0s") because the emulator never converges on the state the scenario polls for. Neither check is marked ALREADY FILED or OWNED, and neither of their replay keys is carried by an open issue (the nearest open reports — 20261027T053233Z-apigatewayv2-9-net-new-root-causes-api-mapping.md for CFN-declared CorsConfiguration, and 20261031T154120Z-apigatewayv2-deleteroutesettings-not-found-message-and-204-framing.md for DeleteRouteSettings framing — carry different keys and different causes).

Cause 1 of 2: per-route throttling on an HTTP API stage is not observable — the scenario never converges, so no 429 shedding, no per-route isolation and no post-DeleteRouteSettings restoration can be graded. Failing check: apigatewayv2.route-throttling-returns-429-while-twin-route-serves.

AWS: Smithy (com.amazonaws.apigatewayv2#ApiGatewayV2) CreateStage/UpdateStage carry RouteSettings (map of route key -> RouteSettings) and DefaultRouteSettings; RouteSettings.ThrottlingRateLimit (jsonName throttlingRateLimit, double, "Specifies the throttling rate limit") and RouteSettings.ThrottlingBurstLimit (jsonName throttlingBurstLimit, integer, "Specifies the throttling burst limit"); DeleteRouteSettings removes one route key's override (204, DELETE /v2/apis/{apiId}/stages/{stageName}/routesettings/{routeKey}). Documented behaviour (https://docs.aws.amazon.com/apigateway/latest/developerguide/http-api-throttling.html): a route whose settings override the stage default is throttled per ROUTE — requests over the token bucket are shed by the gateway BEFORE the integration runs, answered HTTP 429 with the gateway's own envelope whose message is "Too Many Requests" (fixed text; the body carries no integration output, so the backend's response body must not appear in it), while a sibling route of the same stage left on the stage default settings sheds nothing in the same instant; part of the burst still serves normally with the integration's 200. Once the route's override is deleted, the same burst sheds nothing. The rate/burst numbers and the backend marker of any one run are request-supplied values, not the requirement.

Emulator: the scenario reaches no verdict. Replay is killed at the cap with "Check timed out after 60.0s"; the check's non-polling assertion (GetStage reporting RouteSettings for 'GET /limited' ONLY) did not fail, so the control plane stored the override and the run is stuck in one of the execute-api data-plane loops. Hypothesis: either the limited/twin routes never settle on 200-with-the-backend-marker, or the stage-level throttle is applied where AWS applies none (so the "both routes serving the backend on every request of a slow run" probe can never converge, e.g. the override is enforced against the sibling route or against a shared stage bucket), or the override keeps shedding 429 after DeleteRouteSettings removed it. Whichever leg spins, the observable outcome is that none of AWS's throttling behaviour is reachable.

Why: a client that sets ThrottlingRateLimit/ThrottlingBurstLimit on one route key expects to see that route shed excess requests with 429 "Too Many Requests" without reaching the integration, its sibling routes untouched, and normal serving restored by DeleteRouteSettings. Against the emulator it can neither observe the shedding nor trust that the limit is scoped to the route it named, so throttle configuration is untestable and a client's retry/backoff path is never exercised.

Fix: the stage route-settings throttle enforcement in the execute-api data plane (the per-route token bucket consulted on route dispatch, the 429 "Too Many Requests" gateway envelope emitted before the integration is invoked) and the live-stage effect of DeleteRouteSettings on it, in the apigatewayv2 data-plane module and the stage route-settings state.

Traces: apigatewayv2.route-throttling-returns-429-while-twin-route-serves.

Cause 2 of 2: the CloudFormation CORS-removal / API-replacement flow for an HTTP API reaches no verdict — the scenario spins to the cap instead of showing CORS turning off in place and the Api being replaced. Failing check: apigatewayv2.deploy-apigatewayv2-1-http-api-cors-removed-in-place-then-api-replaced.

AWS: Smithy Cors (jsonName corsConfiguration on Api) with members AllowOrigins, AllowMethods, AllowHeaders, ExposeHeaders, AllowCredentials and MaxAge (jsonName maxAge, @range min -1 max 86400), documented "Represents a CORS configuration. Supported only for HTTP APIs." With a CorsConfiguration present, the stage stamps access-control-allow-origin on the actual GET response and answers an OPTIONS preflight 204 echoing the allowed origin, the allowed methods and access-control-max-age. A stack update that only drops CorsConfiguration (and changes Description) is an in-place Modify of AWS::ApiGatewayV2::Api (Replacement False): the physical ApiId is preserved, GetApi no longer returns corsConfiguration, GET keeps answering 200 WITHOUT any access-control-* header, and the preflight stops being answered — OPTIONS falls through to route matching and answers 404 with the gateway's {"message":"Not Found"} envelope and no CORS headers. Repointing a Route's ApiId at a new Api resource replaces the Route (ApiId RequiresRecreation Always) and adds a new Api; the removed Api is deleted in the update's cleanup phase, so GetApi on the old id answers NotFoundException and its endpoint no longer serves.

Emulator: no verdict — replay is killed with "Check timed out after 60.0s". Hypothesis: the poll that waits for "the CORS preflight to stop being answered after CORS was removed" (accept: status != 204, 120 s) never converges because the preflight keeps being answered 204 once the CorsConfiguration is gone, or a stack create/update in the flow never reaches a terminal state. Either way the in-place CORS removal and the Api replacement are both ungraded.

Why: a client that removes CORS from its template expects browsers to stop being granted the cross-origin preflight immediately after the update, with the API still serving. If the emulator keeps answering the preflight 204 (or never settles the update), a template change that revokes cross-origin access appears applied on the control plane while the data plane still grants it, which is exactly the misconfiguration this update is made to fix.

Fix: the HTTP API CORS evaluation in the execute-api data plane (preflight handling must be driven by the API's CURRENT CorsConfiguration, and fall through to route matching with the 404 {"message":"Not Found"} envelope when it is absent), and the CloudFormation AWS::ApiGatewayV2::Api update path that must clear a removed CorsConfiguration in place and carry the Api removal/replacement through to a terminal stack state.

Traces: apigatewayv2.deploy-apigatewayv2-1-http-api-cors-removed-in-place-then-api-replaced.

## Evidence
Behavioral suite replay against the emulator built from this checkout (330/403 passed; bootstrap_signal false — the emulator is serving, 191/222 apigatewayv2 checks pass, so these are not a dead-emulator artefact).

Cause 1:
  #### [mismatch] apigatewayv2.route-throttling-returns-429-while-twin-route-serves
  Error: Check timed out after 60.0s
The scenario: CreateApi(HTTP) + AWS_PROXY integration + routes 'GET /limited' and 'GET /twin' on one $default AutoDeploy stage with DefaultRouteSettings {ThrottlingRateLimit: 500.0, ThrottlingBurstLimit: 200} and RouteSettings {'GET /limited': {ThrottlingRateLimit: 1.0, ThrottlingBurstLimit: 1}}. GetStage reported RouteSettings for 'GET /limited' only (that assertion is not polling and did not fail), then the run hangs in the data-plane loops and is killed at the cap.
Expected (AWS): the interleaved burst answers >= one 429 on 'GET /limited' with a body containing "Too Many Requests" and NOT containing the backend's body, every non-429 on that route is a 200 carrying the backend body, 'GET /twin' answers zero 429s in the same instant, and after DeleteRouteSettings(RouteKey='GET /limited') the same burst sheds nothing.
Actual (emulator): no verdict at all — the scenario never converges within the cap, so no 429, no per-route isolation and no post-delete restoration is observed.

Cause 2:
  #### [mismatch] apigatewayv2.deploy-apigatewayv2-1-http-api-cors-removed-in-place-then-api-replaced
  Error: Check timed out after 60.0s
The scenario: deploy a stack with AWS::ApiGatewayV2::Api (CorsConfiguration AllowOrigins=[<origin>], AllowMethods=[GET], MaxAge=300) + Lambda integration + Route 'GET /a' + $default AutoDeploy stage; assert GET /a answers 200 with access-control-allow-origin: <origin> and OPTIONS answers 204 with the echoed origin, allow-methods GET and access-control-max-age 300; then update the stack with CorsConfiguration removed (change set: only the Api resource, action Modify, Replacement False, ApiId preserved) and poll until the preflight stops being 204, expecting 404 with no access-control-allow-origin while GET /a still answers 200 with no CORS headers; then repoint the Route at a new Api (Route Modify/Replacement True caused by ApiId RequiresRecreation Always, old Api Removed) and expect GetApi on the old id to answer NotFoundException.
Actual (emulator): the run is killed at the 60 s cap, so none of the post-update data-plane or replacement assertions are graded.

Per-run values in both scenarios (api ids, function and stack names, ports, the generated marker, the chosen rate/burst numbers and origin) are not part of the requirement; the statuses, the 429 "Too Many Requests" and 404 {"message":"Not Found"} envelopes and the per-route / current-configuration scoping are.

## Steps to Reproduce
Cause 1 (apigatewayv2.route-throttling-returns-429-while-twin-route-serves):
1. Boot the emulator from this checkout.
2. CreateApi(ProtocolType='HTTP'); CreateIntegration(IntegrationType='AWS_PROXY', IntegrationUri=<lambda arn>, IntegrationMethod='POST', PayloadFormatVersion='2.0'); CreateRoute for 'GET /limited' and 'GET /twin' over that integration.
3. CreateStage(StageName='$default', AutoDeploy=True, DefaultRouteSettings={'ThrottlingRateLimit': 500.0, 'ThrottlingBurstLimit': 200}, RouteSettings={'GET /limited': {'ThrottlingRateLimit': 1.0, 'ThrottlingBurstLimit': 1}}).
4. GET the invoke URL of both paths until each answers 200 with the backend's body, then fire 24 requests at each path strictly alternating.
5. Expect: at least one 429 on /limited whose body contains "Too Many Requests" and not the backend body, every other /limited response a 200 with the backend body, and zero 429 on /twin. Observe instead that the scenario never converges and the check is killed at 60 s.
6. DeleteRouteSettings(ApiId, StageName='$default', RouteKey='GET /limited') and repeat the burst: expect zero 429 on /limited.

Cause 2 (apigatewayv2.deploy-apigatewayv2-1-http-api-cors-removed-in-place-then-api-replaced):
1. Deploy the check's CloudFormation template (http-api-lambda-cors-update-replace.yaml) with Phase='cors'.
2. GET /a with an Origin header: expect 200 with access-control-allow-origin echoing it; OPTIONS /a with Origin/Access-Control-Request-Method/Access-Control-Request-Headers: expect 204 with the echoed origin, allow-methods containing GET and access-control-max-age 300.
3. Update the stack with Phase='nocors' (CorsConfiguration removed, Description changed): expect an in-place Modify of the Api only, the same ApiId, and GetApi without CorsConfiguration.
4. Re-issue the preflight: expect it to stop being 204 and answer 404 {"message":"Not Found"} with no access-control-* header, while GET /a still answers 200 with no CORS headers. Observe the scenario spinning to the 60 s cap instead.
5. Update the stack with Phase='replaced' (Route repointed at a new Api): expect a new ApiId, a replaced Route and GetApi(old ApiId) -> NotFoundException.

## Resolution

ONE divergence was found behind the two causes, and it is not in either contract as this report
states it: what a request to the address an api PUBLISHES was answered depended on how many OTHER
requests this process happened to be reading in the same instant. The endpoint serving every
core-owned socket of this service took one permit of a PROCESS-WIDE allowance per request and, when
it found it taken, answered `503` `text/plain` `This endpoint is serving as many requests as it can.
Try again.` itself — before the api's stage, its route or that route's `RouteSettings` were
consulted. A burst arriving at once (24 at each of two routes is one) therefore had most of it
answered a status, a media type and a body no AWS data plane produces, and a route the stage meters
NOTHING on shed as readily as the metered one; the allowance is one every api of the account, every
other resource this service serves on a socket and every other client in the process compete for, so
the same burst could be answered differently from one run to the next.

The allowance exists to bound the BODIES being read at once (its ceiling times the in-flight count),
so it is now taken by a request that declares a body and by no other, and a request that finds it
taken WAITS for its turn inside the one request deadline instead of being answered a refusal of the
endpoint's own (`src/service/websocket/endpoint_http.rs`). The memory bound and the deadline are
unchanged; what is gone is an answer the addressed api had no say in. 40 requests at once at a route
the stage meters nothing on are now every one of them served by the route's integration, bodies
included, and 40 at a metered route are served or shed `429` `{"message":"Too Many Requests"}` and
answered nothing else — pinned over a real socket at the published address, on an emulator started
from the built binary
(`core/router/tests/all/apigatewayv2_published_endpoint_enforcements_on_a_started_emulator.rs`).

Beyond that, both scenarios were driven end to end and every leg each report claims of AWS is served:
cause 2's whole CloudFormation lifetime — the api deployed with a `CorsConfiguration` serving an
Origin-bearing `GET` with the echoed origin and the gateway's own `204` preflight carrying the
configured `MaxAge`; the stack update that only drops the property previewing as an in-place `Modify`
with `Replacement` `False`, keeping the `ApiId`, leaving `GetApi` with no configuration, the `GET`
served bare and the preflight falling through to `404` `{"message":"Not Found"}` with no
`Access-Control-*` field; and the update that repoints the route previewing the route's replacement
and the api's removal, after which `GetApi` on the old id is refused `NotFoundException` — is new
coverage, through `UpdateStack` and through the `CreateChangeSet`/`ExecuteChangeSet` pair a reviewing
client uses (`core/router/tests/all/apigatewayv2_cfn_cors_removal_and_api_replacement.rs`). Cause 1's
own legs stay pinned where they were: the metered route's `429` ahead of the integration, per
`RouteKey`, the twin route on the stage's `DefaultRouteSettings` shedding nothing, the caller that
waits for each answer never shed, and `DeleteRouteSettings` returning the route to those defaults.

Both checks still end as `Check timed out after 60.0s` with no status and no body, byte for byte as
they did before this change and as the two prior filings on these same replay keys recorded
(`20261125T223834Z-…`, `20261127T075056Z-…`). Nothing in this tree answers these requests with
anything but the contracts above, so a later reader should treat the two checks as ungraded rather
than as passing.
