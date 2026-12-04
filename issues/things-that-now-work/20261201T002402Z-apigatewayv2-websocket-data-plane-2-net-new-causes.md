Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: apigatewayv2.websocket-iam-connect-signed-upgrade-is-served-as-the-role apigatewayv2.websocket-iam-connect-unsigned-upgrade-rejected apigatewayv2.websocket-request-template-past-300kb-still-evaluated
Issue-Shape-Id: com.amazonaws.apigatewayv2#ApiGatewayV2
Issue-Key: apigatewayv2.websocket-iam-connect-signed-upgrade-is-served-as-the-role|run#22|AssertionError|assert reply.get("userArn") == want, (
Issue-Key: apigatewayv2.websocket-iam-connect-unsigned-upgrade-rejected|run#20|AssertionError|assert reply.get("userArn") == session["AssumedRoleUser"]["Arn"], (
Issue-Key: apigatewayv2.websocket-request-template-past-300kb-still-evaluated|run#26|AssertionError|assert big_reply == {"route": "big", "marker": marker}, (
Issue-Commit: 78c8bc19dbd8e6ac34d5caf4f5ae5f4cbf1a5cf0

# apigatewayv2 WebSocket data plane: 2 net-new causes — $default events carry no requestContext.identity.userArn for an AWS_IAM-signed connection, and a request template past 300 KB renders "Internal server error"

> _Note: this issue was identified against the code base at commit `78c8bc19dbd8e6ac34d5caf4f5ae5f4cbf1a5cf0`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
execute-api WebSocket invoke ($connect / $default route dispatch)

## Description
Two distinct, net-new root causes in the apigatewayv2 execute-api WEBSOCKET data plane. In both cases the RFC 6455 upgrade DID complete and frames were exchanged, so these are not instances of the open upgrade-refusal issues (e.g. 20261127T161917Z-apigatewayv2-reopens-a-websocket-upgrade-to-a-deployed-stage.md, 20261104T160000Z-apigatewayv2-websocket-execute-api-upgrade-remains-unservable.md); they are divergences in what the served connection then does. Neither is covered by an existing open issue.

Cause 1 of 2: a WEBSOCKET message event carries no caller identity for a connection whose $connect route is AuthorizationType=AWS_IAM.
  AWS: recorded behavior only for the event payload (the WebSocket event envelope is not in the Smithy model; the control-plane member is CreateRoute.AuthorizationType = AWS_IAM, Smithy: apigatewayv2#AuthorizationType). AWS API Gateway authorizes the $connect handshake with SigV4 against execute-api, binds the authenticated caller to the connection, and puts that caller on every subsequent message event as requestContext.identity, whose userArn is the ARN of the identity that signed the upgrade — for an assumed role, the assumed-role session ARN returned by sts:AssumeRole as AssumedRoleUser.Arn (arn:aws:sts::<account>:assumed-role/<role-name>/<session-name>). The handshake succeeds (101) and the $default integration sees that identity. Reference: https://docs.aws.amazon.com/apigateway/latest/developerguide/apigateway-websocket-control-access-iam.html
  Emulator: the upgrade is accepted and the $default MOCK/AWS_PROXY integration is invoked, but the event's requestContext.identity is absent or empty: the handler reads identity.userArn as null. Replay reports "the message route saw userArn None, expected the assumed-role session that signed the upgrade" and "the signed connection's message did not carry the signing session". The emulator therefore never binds the SigV4 principal established at $connect to the connection, so no per-message identity is published; variable parts of the expected value (account, role name, session name) come from the request's assumed-role session, not from any one recording.
  Why: a client that authorizes per-message work from requestContext.identity (userArn / caller / accountId / sourceIp) sees an unauthenticated caller on every frame. Backends that key tenancy or authorization off the signing role either deny every message or, worse, treat it as anonymous — the AWS_IAM protection on $connect becomes unobservable to the integration.
  Fix: the WEBSOCKET $connect authorizer/front door in the apigatewayv2 execute-api data plane must record the resolved SigV4 principal on the connection, and the message-event builder for route dispatch must populate requestContext.identity (userArn, caller, accountId, sourceIp, user) from it for every frame on that connection.
  Traces: apigatewayv2.websocket-iam-connect-signed-upgrade-is-served-as-the-role, apigatewayv2.websocket-iam-connect-unsigned-upgrade-rejected.

Cause 2 of 2: a WebSocket integration request template larger than 300 KB is stored and deployed but is not evaluated at invoke time — the route answers an internal-error frame.
  AWS: recorded behavior only for the data-plane limit. Smithy: CreateIntegration.RequestTemplates targets apigatewayv2#TemplateMap whose value is StringWithLengthBetween0And32K, and the control-plane call is accepted here (GetIntegration returns the 307201-character template byte-for-byte, which the check asserts and which the emulator already satisfies). The recording shows AWS then evaluating that template to its last line on the data plane: the route answers exactly the frame its small-template twin answers — the rendered integration response, here the response template {"route": "$context.routeKey", "marker": "<marker>"} serialized with $context.routeKey substituted. The oversize template body is VTL comment lines ("## vvv…") followed by the single effective line {"statusCode": 200}, so size alone must not change the outcome.
  Emulator: the small-template twin route renders correctly, but the twin route whose $default request template is 300*1024+1 characters answers the gateway's own error frame {"connectionId": "<id>", "message": "Internal server error", "requestId": "<id>"} instead of the rendered response. Fixed text of the diverging frame: the member name/value pair "message": "Internal server error"; the connectionId and requestId values are per-run ids and are not part of the requirement. The route is identical to the working twin except for template length, so the renderer (or a size guard ahead of it) fails on the large template rather than evaluating it.
  Why: a client whose mapping template grows past 300 KB — a common outcome for generated or heavily commented VTL — gets a 1:1 working configuration on the control plane that silently fails at runtime with an opaque "Internal server error" and no refusal at create or deploy time. There is nothing to diagnose from, and the failure is invisible until traffic arrives.
  Fix: the MOCK/request-template rendering path of the apigatewayv2 WEBSOCKET integration invoke handler — remove or raise the implicit size ceiling on the stored request template and stream/evaluate the whole VTL body, so an oversize template renders like any other instead of raising and being mapped to an internal-error frame.
  Traces: apigatewayv2.websocket-request-template-past-300kb-still-evaluated.

## Evidence
Cause 1 — check apigatewayv2.websocket-iam-connect-signed-upgrade-is-served-as-the-role:
  Setup: WEBSOCKET API, RouteSelectionExpression=$request.body.action, $connect route AuthorizationType=AWS_IAM targeting an AWS_PROXY Lambda, $default route with RouteResponse $default returning requestContext.identity.userArn; caller role assumed via sts:AssumeRole; upgrade GET signed with SigV4 for execute-api using the session credentials.
  Expected: reply {"userArn": "<AssumedRoleUser.Arn of the signing session>"}.
  Actual: reply {"userArn": null} — AssertionError: "the message route saw userArn None, expected the assumed-role session that signed the upgrade; the whole reply was ['userArn']".
  Same cause in apigatewayv2.websocket-iam-connect-unsigned-upgrade-rejected: AssertionError "the signed connection's message did not carry the signing session: keys ['userArn']".

Cause 2 — check apigatewayv2.websocket-request-template-past-300kb-still-evaluated:
  Setup: two MOCK routes on one deployed WEBSOCKET stage, identical but for the $default request template: route 'small' = '{"statusCode": 200}', route 'big' = 307201 characters (VTL comment lines then the same status line); both with IntegrationResponse template '{"route": "$context.routeKey", "marker": "<marker>"}'.
  GetIntegration round-trip of the 307201-character template: PASSED (stored intact).
  Deployment: DEPLOYED.
  Route 'small' reply: {"route": "small", "marker": "<marker>"} — matches AWS.
  Route 'big' expected: {"route": "big", "marker": "<marker>"}.
  Route 'big' actual: {"connectionId": "<per-run id>", "message": "Internal server error", "requestId": "<per-run id>"} — AssertionError: "the 307201-character template's route answered … expected route 'big' and the marker, as its small-template twin did".

## Steps to Reproduce
Cause 1:
1. CreateApi(ProtocolType=WEBSOCKET, RouteSelectionExpression="$request.body.action").
2. CreateIntegration(IntegrationType=AWS_PROXY, IntegrationUri=<lambda proxy uri>) for a function that echoes requestContext.identity.userArn when requestContext.routeKey == "$default".
3. CreateRoute(RouteKey="$connect", AuthorizationType="AWS_IAM", Target=integrations/<id>); CreateRoute(RouteKey="$default", Target=integrations/<id>, RouteResponseSelectionExpression="$default") + CreateRouteResponse($default).
4. Create an IAM role allowed to execute-api:Invoke the $connect route, sts:AssumeRole it, CreateStage+CreateDeployment, then open the wss upgrade with SigV4 headers (X-Amz-Date, X-Amz-Security-Token, Authorization) signed for execute-api with the session credentials.
5. Send {"action": "whoami"} and read the reply: userArn is null; AWS returns the session's AssumedRoleUser.Arn.

Cause 2:
1. CreateApi(ProtocolType=WEBSOCKET, RouteSelectionExpression="$request.body.action") with an AWS_IAM $connect route backed by a Lambda that accepts.
2. CreateIntegration(IntegrationType=MOCK, RequestTemplates={"$default": <307201-character VTL: comment lines then '{"statusCode": 200}'>}, TemplateSelectionExpression="\\$default") + CreateIntegrationResponse(ResponseTemplates={"$default": '{"route": "$context.routeKey", "marker": "m"}'}) + CreateRoute(RouteKey="big") + CreateRouteResponse($default).
3. Repeat step 2 with RequestTemplates={"$default": '{"statusCode": 200}'} for RouteKey="small".
4. GetIntegration on the big integration — the template comes back intact.
5. CreateStage + CreateDeployment, open a SigV4-query-signed wss connection, send {"action": "small"} then {"action": "big"}: 'small' renders, 'big' answers {"message": "Internal server error", …}.
