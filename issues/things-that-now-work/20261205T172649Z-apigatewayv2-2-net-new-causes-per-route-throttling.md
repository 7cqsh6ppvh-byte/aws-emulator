Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: apigatewayv2.route-throttling-returns-429-while-twin-route-serves apigatewayv2.deploy-apigatewayv2-1-http-api-cors-removed-in-place-then-api-replaced
Issue-Shape-Id: com.amazonaws.apigatewayv2#ApiGatewayV2
Issue-Key: apigatewayv2.route-throttling-returns-429-while-twin-route-serves|_poll_until#17|Timeout|time.sleep(interval_s)
Issue-Key: apigatewayv2.deploy-apigatewayv2-1-http-api-cors-removed-in-place-then-api-replaced|_poll_http#65|Timeout|time.sleep(interval_s)
Issue-Commit: 2eb22fda5181e6b1658ee47e85e0994a547f3ac4

# apigatewayv2: 2 net-new causes — per-route throttling never sheds a burst with 429, and the CFN CORS-removal / Api-replacement scenario never settles (both exhaust the 60 s budget)

> _Note: this issue was identified against the code base at commit `2eb22fda5181e6b1658ee47e85e0994a547f3ac4`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateStage

## Description
Two net-new root causes in the apigatewayv2 HTTP API data plane / CloudFormation-deployed data plane. Both surviving failures of this sweep are listed under '### apigatewayv2' and neither is marked ALREADY FILED or OWNED. 2 causes, numbered below; each carries its own failing check id.

Cause 1 of 2: a per-route throttle on an HTTP API stage never sheds part of a burst with 429, so the per-route throttling contract reaches no verdict.
AWS: CreateStage/UpdateStage accept RouteSettings as a map keyed by route key (Smithy: apigatewayv2 shape RouteSettings — members ThrottlingRateLimit (__double, jsonName throttlingRateLimit) and ThrottlingBurstLimit (__integer, jsonName throttlingBurstLimit); DefaultRouteSettings holds the stage-wide values). GetStage echoes the override against the exact route key it was stored under. On the wire the execute-api front door meters requests per MATCHED ROUTE against those values and sheds the excess BEFORE the integration runs, answering HTTP 429 whose body is the gateway's fixed 'Too Many Requests' envelope (fixed text only; the throttled response never carries the integration's body). A twin route of the same stage, same integration, governed only by a generous DefaultRouteSettings, sheds nothing in the same instant, and DeleteRouteSettings stops the shedding on the limited route. Reference: https://docs.aws.amazon.com/apigateway/latest/developerguide/http-api-throttling.html
Emulator: the check reaches no verdict — 'Check timed out after 60.0s'. Its path is: CreateApi(HTTP) + CreateIntegration(AWS_PROXY, payload 2.0) + two routes 'GET /limited'/'GET /twin' + CreateStage($default, AutoDeploy, DefaultRouteSettings rate 500/burst 200, RouteSettings {'GET /limited': rate 1.0, burst 1}); then it polls the published invoke URL until BOTH routes answer 200 with the backend marker, then fires a 24-request interleaved burst and requires >= 1 429 on the limited route, 0 on the twin, a 'too many requests' body on every 429, and no backend marker in a 429 body. The only emulator-observable fact the replay reports is that this sequence never converges inside the budget (the check's own poll budgets are 150 s/120 s, far longer than the 60 s harness cap, so it was still looping when it was cut). Hypothesis: either the AutoDeployed $default route never serves 200 on the published invoke address, or it serves every request of the burst and the route-level throttle is never applied, so no 429 is ever produced.
Why: a client that relies on per-route throttling to protect a backend gets no protection and no 429 at all — every request of a burst reaches the integration — and cannot distinguish a configured throttle from an unconfigured one, since the only evidence AWS gives is the shed 429 on the wire.
Fix: the apigatewayv2 execute-api front door's per-route request metering — the route-settings lookup for the matched route key, the shed that returns 429 with the gateway envelope before the integration is invoked, and the stage state that holds RouteSettings/DefaultRouteSettings and is cleared by DeleteRouteSettings — plus whatever in the invoke path prevents a freshly AutoDeployed $default route from answering 200 on the address GetApi/CreateApi publishes. Open issue 20261027T053233Z-apigatewayv2-an-http-api-aws-proxy-route-still.md (AWS_PROXY route answers 500) is similar but does not carry this check or the throttling contract.
Traces: apigatewayv2.route-throttling-returns-429-while-twin-route-serves

Cause 2 of 2: a CloudFormation-deployed HTTP API whose CorsConfiguration is removed in place and whose Api resource is then replaced reaches no verdict — neither the in-place update nor the replacement contract is observable.
AWS: a stack declaring AWS::ApiGatewayV2::{Api (ProtocolType HTTP, CorsConfiguration), Integration (AWS_PROXY, PayloadFormatVersion 2.0), Route (GET /a), Stage ($default, AutoDeploy)} plus the Lambda and its permission reaches CREATE_COMPLETE; GetApi then returns ProtocolType 'HTTP', the stack's Description, and the CorsConfiguration (Smithy: shape Cors — AllowOrigins/AllowMethods/AllowHeaders (CorsHeaderList/CorsMethodList/CorsOriginList) and MaxAge, range -1..86400), and the $default stage serves GET /a as 200 with the function's body while an OPTIONS preflight carrying Origin + Access-Control-Request-Method returns the Access-Control-Allow-* headers. A stack update that only drops CorsConfiguration updates the Api IN PLACE — same physical ApiId — and preflight stops being answered; repointing the Route's ApiId at a new Api resource REPLACES the Api, so a new ApiId is minted, the old id answers 404 NotFoundException on GetApi and its endpoint 404s.
Emulator: the check reaches no verdict — 'Check timed out after 60.0s'. It polls DescribeStacks until the status stops ending in _IN_PROGRESS (interval 5 s, own budget 600 s) and then polls the published invoke URL until it answers 200 with the function's marker; it was still inside that loop when the 60 s harness cap cut it. Hypothesis: either the stack never leaves an _IN_PROGRESS state for these AWS::ApiGatewayV2::* resource types, or the AutoDeploy $default stage the stack creates never serves GET /a, so none of the CORS/in-place/replacement assertions is ever reached.
Why: an infrastructure client cannot confirm that CORS was configured or removed, nor that an Api was updated in place rather than replaced — the most expensive drift in this module, because a replaced Api mints a new ApiId and a new hostname. Nothing in the CFN-deployed HTTP API lifecycle can be verified end to end.
Fix: the CloudFormation resource handlers for AWS::ApiGatewayV2::{Api,Integration,Route,Stage} (reaching a terminal stack state and propagating Cors/Description changes as in-place updates vs replacement) and the execute-api data plane that must serve a CFN-created AutoDeploy $default stage, including CORS preflight handling in the front door. Open issues 20261028T235427Z-apigatewayv2-cloudformation-the-cfn-deployed-http-api-with.md and 20261027T053233Z-apigatewayv2-9-net-new-root-causes-api-mapping.md describe neighbouring CFN/data-plane gaps but neither carries this check.
Traces: apigatewayv2.deploy-apigatewayv2-1-http-api-cors-removed-in-place-then-api-replaced

## Evidence
Behavioral suite: 365/403 passed; 31 mismatched, 7 errored. 36 of the 38 failures are marked OWNED/ALREADY FILED and were skipped; the 2 below are net-new and both appear under the '### apigatewayv2' heading.

Cause 1 — [mismatch] apigatewayv2.route-throttling-returns-429-while-twin-route-serves
  Expected (AWS): after CreateStage($default, AutoDeploy=true, DefaultRouteSettings={ThrottlingRateLimit:500.0, ThrottlingBurstLimit:200}, RouteSettings={'GET /limited': {ThrottlingRateLimit:1.0, ThrottlingBurstLimit:1}}), GetStage reports RouteSettings for 'GET /limited' ONLY; both routes serve 200 with the backend body; a 24-request interleaved burst yields >= 1 HTTP 429 on GET /limited, every 429 body carrying the gateway's 'Too Many Requests' envelope and NOT the backend marker, 0 429s on GET /twin; after DeleteRouteSettings the same burst sheds nothing.
  Actual (emulator): 'Error: Check timed out after 60.0s' — no 429 and no completed burst within the budget; the check was still in its pre-burst poll ('both routes serving the backend on every request of a slow run', own budget 150 s) or in the burst itself when cut.

Cause 2 — [mismatch] apigatewayv2.deploy-apigatewayv2-1-http-api-cors-removed-in-place-then-api-replaced
  Expected (AWS): stack create (Phase=cors) → CREATE_COMPLETE; GetApi.ProtocolType == 'HTTP', Description == the create-phase value, CorsConfiguration.AllowOrigins == [the stack's AllowedOrigin], AllowMethods == ['GET']; GET /a on the AutoDeploy $default stage → 200 with the function's JSON body (routeKey 'GET /a'); OPTIONS preflight with Origin + Access-Control-Request-Method → Access-Control-Allow-* headers. Update to Phase=nocors → UPDATE_COMPLETE, SAME ApiId, no CorsConfiguration, preflight off. Update to Phase=replaced → the Api is replaced: new ApiId, old ApiId NotFound, its endpoint 404s.
  Actual (emulator): 'Error: Check timed out after 60.0s' — the scenario never leaves its first wait (DescribeStacks terminal-state poll at 5 s intervals, then the invoke-URL 200 poll), so none of the above was ever asserted.

## Steps to Reproduce
Cause 1 (route throttling):
1. CreateApi(Name=<unique>, ProtocolType='HTTP'); CreateIntegration(ApiId, IntegrationType='AWS_PROXY', IntegrationUri=<lambda arn>, IntegrationMethod='POST', PayloadFormatVersion='2.0').
2. CreateRoute for 'GET /limited' and 'GET /twin', both Target='integrations/<integrationId>'.
3. CreateStage(ApiId, StageName='$default', AutoDeploy=true, DefaultRouteSettings={ThrottlingRateLimit:500.0, ThrottlingBurstLimit:200}, RouteSettings={'GET /limited':{ThrottlingRateLimit:1.0, ThrottlingBurstLimit:1}}); add the apigateway invoke permission on the function.
4. GET the published invoke URL for /limited and /twin until each answers 200 with the function's body.
5. Fire 24 requests at /limited and /twin strictly alternating. Expect >= 1 HTTP 429 on /limited (body = the gateway 'Too Many Requests' envelope, never the backend body), 0 on /twin, and the non-throttled /limited requests still 200.
6. DeleteRouteSettings(ApiId, StageName='$default', RouteKey='GET /limited'); repeat the burst and expect zero 429s.
Observed: step 4/5 never converges; the check is cut at the 60 s harness cap with no 429 ever served.

Cause 2 (CFN CORS removal then Api replacement):
1. CreateStack with the template declaring AWS::IAM::Role, AWS::Lambda::Function (inline python3.12 echo), AWS::Lambda::Permission, AWS::ApiGatewayV2::Api (ProtocolType HTTP, CorsConfiguration with AllowOrigins=[<origin>], AllowMethods=[GET], AllowHeaders=[content-type], MaxAge=300), ::Integration (AWS_PROXY, payload 2.0), ::Route 'GET /a', ::Stage '$default' AutoDeploy=true; Parameters Phase=cors; Capabilities=CAPABILITY_NAMED_IAM.
2. Poll DescribeStacks until a terminal status; expect CREATE_COMPLETE, then GetApi(ApiId) and assert ProtocolType/Description/CorsConfiguration.
3. GET <ApiEndpoint>/a until 200 with the function's body; send the OPTIONS preflight and assert the Access-Control-Allow-* headers.
4. UpdateStack with Phase=nocors; expect UPDATE_COMPLETE, the same ApiId, no CorsConfiguration, and no preflight headers.
5. UpdateStack with Phase=replaced; expect the Api to be replaced (new ApiId, old one NotFound / its endpoint 404).
Observed: the run never gets past step 2/3 and is cut at the 60 s harness cap.
