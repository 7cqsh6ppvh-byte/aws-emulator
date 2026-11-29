Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: apigatewayv2__cloudformation.deploy-apigatewayv2-cfn-websocket-route-selection-expression-dispatches-by-action
Issue-Key: apigatewayv2__cloudformation.deploy-apigatewayv2-cfn-websocket-route-selection-expression-dispatches-by-action|_poll_until#9|Timeout|time.sleep(interval_s)
Issue-Commit: 893a8a5627535389ac79132de3a6b68d44d71d20

# apigatewayv2__cloudformation: a CFN-deployed WEBSOCKET API still never completes the RFC 6455 upgrade, so RouteSelectionExpression dispatch reaches no verdict (1 cause)

> _Note: this issue was identified against the code base at commit `893a8a5627535389ac79132de3a6b68d44d71d20`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ApiGatewayV2 WebSocket data plane (RouteSelectionExpression dispatch)

## Description
One net-new root cause (Cause 1 of 1), grounded in the one failing behavioral check the replay report marks neither ALREADY FILED nor OWNED.

Cause 1 of 1: a WEBSOCKET API that a CloudFormation stack deploys to CREATE_COMPLETE answers no WebSocket handshake on the address the client dials, so no frame is ever dispatched to the route its RouteSelectionExpression selects and the check makes no observable progress until the harness budget expires.

AWS: recorded behavior only for the data plane; the Smithy model (apigatewayv2) covers only the control plane this check builds — CreateApi.ProtocolType (enum ProtocolType, required) and CreateApi.RouteSelectionExpression (SelectionExpression), CreateRoute.RouteKey (SelectionKey, required) and CreateRoute.RouteResponseSelectionExpression, plus CreateRouteResponse and CreateStage; CreateApi publishes the api's address in its output member ApiEndpoint. The recording completes the whole exchange well inside the harness's 60 s budget: the deployed stage's WebSocket endpoint answers a correct RFC 6455 handshake with 101 Switching Protocols, and each text frame is delivered to the route whose RouteKey equals the value the api's RouteSelectionExpression ($request.body.action) selects out of the frame body — 'ping' to the ping route, 'sendMessage' to the sendMessage route, an action matching neither to $default — with that route's integration reply rendered back on the same connection as a text frame, and a client CLOSE frame answered with a CLOSE frame.

Emulator: nothing after the deploy returns. The only recorded detail is 'Error: Check timed out after 60.0s'. The check polls the stage's WebSocket address every 3 s for a 101 and never gets one, so it is killed at the harness cap with no upgrade, no dispatched frame and no reply observed. The 60 s figure is the harness's budget, not a requirement — the requirement is that the announced endpoint answers the handshake at all, and then dispatches by route key.

Why: a client of a WebSocket API gets no answer rather than a wrong one. It cannot connect, cannot send, and has nothing to fail against except its own deadline, while the CloudFormation control plane reports CREATE_COMPLETE and publishes an endpoint that is dead. Every WebSocket contract behind the upgrade (two-way routes, RouteResponse selection, $default fallthrough, close handling, @connections push) is unobservable for as long as this holds.

Fix: the apigatewayv2 WebSocket data-plane front door and its route-selection dispatch — the component that terminates the WebSocket handshake for a deployed stage at the address the api publishes, hands the upgraded connection to the service, and maps a frame onto a Route by RouteSelectionExpression/RouteKey before rendering the selected route response. Not the CloudFormation resource handlers: the stack itself deploys and reports CREATE_COMPLETE.

Traces: apigatewayv2__cloudformation.deploy-apigatewayv2-cfn-websocket-route-selection-expression-dispatches-by-action.

Related but NOT covering this check, per the replay report, which marks it neither ALREADY FILED nor OWNED: the resolved issue 20261111T003921Z-apigatewayv2-cloudformation-a-cfn-deployed-websocket-api-with.md was filed for exactly this check id and closed for the endpoint the stack PUBLISHES, explicitly leaving the front-door upgrade open and stating it had moved this check's replay key to 20261104T160000Z-apigatewayv2-websocket-execute-api-upgrade-remains-unservable.md; this replay does not report the check as owned by that issue, so the recorded unit is not re-replayed by it and is filed here. The open issues 20261127T161917Z-apigatewayv2-reopens-a-websocket-upgrade-to-a-deployed-stage.md (upgrade refused 403 Forbidden) and 20261107T184737Z-apigatewayv2-cloudformation-a-cloudformation-deployed-websocket-api-stage-is-unroutable.md (upgrade answered 404 UnknownService) describe neighbouring symptoms of the same surface but do not carry this check id.

## Evidence
Replay output (behavioral suite, section ### apigatewayv2__cloudformation):
  [mismatch] apigatewayv2__cloudformation.deploy-apigatewayv2-cfn-websocket-route-selection-expression-dispatches-by-action
  Error: Check timed out after 60.0s

Expected (AWS): the CFN stack publishes a WEBSOCKET api whose RouteSelectionExpression is $request.body.action with routes $connect, ping, sendMessage and $default (the two-way routes carrying RouteResponseSelectionExpression $default and a RouteResponse keyed $default) plus a Deployment and Stage; the client's handshake to the stage's WebSocket address is answered 101 Switching Protocols; a text frame {"action":"ping"} is answered with the text frame 'pong'; {"action":"sendMessage","data":"test-data"} with 'received: test-data'; {"action":"unknownAction"} falls through to $default and is answered 'default-route'; a client CLOSE frame is answered with a CLOSE frame. All of this completes inside the harness budget.

Actual (emulator): the stack deploys, but no step after it returns. The poll for a 101 upgrade at the stage address never succeeds and the check is terminated at the harness's 60 s cap — no upgrade, no dispatched frame, no route reply and no close frame are observed. No status code, error code or error message is recorded for the upgrade attempt, so the diverging values here are the absence of the 101 and of every subsequent frame, not a wrong body.

## Steps to Reproduce
1. Build and boot the emulator from this checkout (apigatewayv2 and cloudformation both answer).
2. CreateStack with a template declaring: an AWS::IAM::Role and an AWS::Lambda::Function (python3.12, inline ZipFile) that returns 'pong' for routeKey 'ping', 'received: <body.data>' for 'sendMessage' and 'default-route' otherwise; an AWS::ApiGatewayV2::Api with ProtocolType: WEBSOCKET and RouteSelectionExpression: $request.body.action; an AWS::ApiGatewayV2::Integration of type AWS_PROXY onto that function; AWS::ApiGatewayV2::Route resources for $connect, ping, sendMessage and $default (the last three with RouteResponseSelectionExpression: $default) with matching AWS::ApiGatewayV2::RouteResponse resources keyed $default; an AWS::ApiGatewayV2::Deployment that DependsOn every route and route response; and an AWS::ApiGatewayV2::Stage. Pass Capabilities CAPABILITY_IAM, CAPABILITY_NAMED_IAM. Wait for CREATE_COMPLETE.
3. Open a WebSocket connection to the deployed stage's address and send a masked text frame with body {"action": "ping"}.
4. Expect HTTP 101 Switching Protocols on the handshake and the text frame 'pong' on the same connection; then {"action":"sendMessage","data":"test-data"} -> 'received: test-data', {"action":"unknownAction"} -> 'default-route', and a client CLOSE frame answered with a CLOSE frame. Observe that the handshake never yields 101, so the client blocks until its own deadline.
5. Equivalently: re-replay apigatewayv2__cloudformation.deploy-apigatewayv2-cfn-websocket-route-selection-expression-dispatches-by-action.
