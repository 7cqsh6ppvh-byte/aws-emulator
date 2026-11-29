Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: apigatewayv2__iam__lambda__logs__sts.disable-execute-api-endpoint-manual-stage-and-websocket-twin
Issue-Key: apigatewayv2__iam__lambda__logs__sts.disable-execute-api-endpoint-manual-stage-and-websocket-twin|_attempt_handshake#31|Timeout|return status, body
Issue-Commit: 5017cea16dca06bfe28405f03dafcc775cc5d1cc

# apigatewayv2: UpdateApi(DisableExecuteApiEndpoint=true) reaches no verdict on a manually-deployed HTTP stage or its WebSocket twin — the scenario never settles inside the check window

> _Note: this issue was identified against the code base at commit `5017cea16dca06bfe28405f03dafcc775cc5d1cc`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
UpdateApi

## Description
Cause 1 of 1: the deploy-gated DisableExecuteApiEndpoint contract is unobservable — after UpdateApi sets the flag, the emulator never reaches the post-disable state the scenario is defined by, and the check is killed at its 60 s cap without grading.

AWS: Smithy (apigatewayv2) UpdateApi takes `DisableExecuteApiEndpoint` (boolean) and GetApi echoes it on the Api shape. Once true, the API's default execute-api endpoint stops serving: for an HTTP API every stage refuses — the AutoDeploy `$default` stage and a manually-deployed stage still pinned to the deployment it had before the disable and never redeployed since both answer HTTP 404 with body {"message": "Not Found"}; the fixed text is `Not Found` under the member name `message`, with nothing interpolated. A WebSocket API behaves differently by design: its own never-redeployed stage keeps completing the signed handshake with 101 until that stage is itself redeployed, and only after a new deployment is pointed at the stage does the handshake refuse with 403 Forbidden carrying `connectionId`, `message` and `requestId` members. Reference: AWS's http-api-disable-default-endpoint and websocket-api-disable-default-endpoint guides.

Emulator: the check reaches no verdict at all. Replay detail is `Error: Check timed out after 60.0s` — the scenario is cut off, so the emulator never produced the post-disable answers the contract consists of. Hypothesis: the gate the check polls after UpdateApi (either the two HTTP stages settling on 404, or the WebSocket stage's handshake) never arrives, so every poll burns the window; the replay gives no further diagnosis than the timeout.

Why: DisableExecuteApiEndpoint is how a client takes the default endpoint out of service once a custom domain is live. A client cannot tell whether the default endpoint is still reachable, cannot distinguish the HTTP (immediate, deploy-independent) from the WebSocket (deploy-gated) semantics, and gets no refusal at all where AWS gives a 404 or a 403 — so a supposedly-private API stays open.

Fix: the apigatewayv2 execute-api front door, specifically the component that consults the API's DisableExecuteApiEndpoint flag when resolving a request against a stage (and the WebSocket handshake path's stage-deployment snapshot), plus whatever makes that state settle so the flag is observable on the wire.

Traces: the failing check below. Open issues 20261125T111135Z-apigatewayv2-iam-lambda-logs-sts-disableexecuteapiendpoint-reaches-no.md, 20261110T153046Z-apigatewayv2-iam-lambda-logs-sts-updateapi-disableexecuteapiendpoint-true.md and 20261127T075056Z-apigatewayv2-3-execute-api-data-plane-causes-still.md describe the same surface, but the replay report does not mark this check as owned by any of them, so it is filed and they are named here for cross-reference.

## Evidence
Expected (AWS): after `UpdateApi(ApiId=<http>, DisableExecuteApiEndpoint=True)` and `UpdateApi(ApiId=<ws>, DisableExecuteApiEndpoint=True)`, GetApi reports True for both; a signed GET on both HTTP stages' invoke URLs answers 404 with body {"message": "Not Found"}; repeated signed WebSocket handshakes against the never-redeployed stage keep answering 101; after CreateDeployment + UpdateStage on the WebSocket stage the handshake answers 403 Forbidden with connectionId/message/requestId.

Actual (emulator): no verdict is produced. Replay detail: `Error: Check timed out after 60.0s`. No post-disable status, error code or body was ever observed, so the 404 / 101 / 403 contract above is unverifiable against this emulator.

## Steps to Reproduce
1. CreateFunction (python3.13) returning a fixed marker; grant apigateway invoke on arn:aws:execute-api:<region>:<account>:<apiId>/*/*.
2. CreateApi ProtocolType=HTTP; CreateIntegration AWS_PROXY onto the function (PayloadFormatVersion 2.0); CreateRoute `GET /hit` with AuthorizationType=AWS_IAM; CreateStage `$default` with AutoDeploy=True; CreateDeployment, wait DEPLOYED, then CreateStage `manual` pinned to that DeploymentId.
3. CreateApi ProtocolType=WEBSOCKET with RouteSelectionExpression $request.body.action; CreateIntegration AWS_PROXY; CreateRoute `$connect` AuthorizationType=AWS_IAM; CreateDeployment, wait DEPLOYED, CreateStage `live` pinned to it.
4. Positive control: signed GET /hit on both HTTP stages answers 200 with the marker; a signed WebSocket handshake on `live` answers 101.
5. UpdateApi(DisableExecuteApiEndpoint=True) on both APIs; GetApi reports True for both.
6. Poll both HTTP invoke URLs for 404 {"message":"Not Found"}; repeat the WebSocket handshake over a sustained window expecting 101 each time; then CreateDeployment + UpdateStage on the WebSocket stage and poll the handshake for 403.
Observed: the run never gets past step 6 — the check is killed at 60 s with no graded answer.
