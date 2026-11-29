Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: apigatewayv2__iam__lambda__logs__sts.disable-execute-api-endpoint-manual-stage-and-websocket-twin
Issue-Key: apigatewayv2__iam__lambda__logs__sts.disable-execute-api-endpoint-manual-stage-and-websocket-twin|_attempt_handshake#31|Timeout|return status, body
Issue-Commit: 364d717fb0950a5d6ba16d8ba80d0b55cb268a4c

# apigatewayv2__iam__lambda__logs__sts: the DisableExecuteApiEndpoint manual-stage/WebSocket-twin scenario still reaches no verdict — neither HTTP stage refuses 404 nor does the WebSocket stage answer a handshake inside the run budget (1 cause)

> _Note: this issue was identified against the code base at commit `364d717fb0950a5d6ba16d8ba80d0b55cb268a4c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
UpdateApi

## Description
Cause 1 of 1: after UpdateApi(DisableExecuteApiEndpoint=true) the execute-api data plane produces no response at all for either protocol, so the deploy-gated asymmetry between an HTTP API's stages and a WebSocket API's never-redeployed stage is unobservable.

AWS: UpdateApi accepts the boolean member DisableExecuteApiEndpoint (Smithy: UpdateApi input member DisableExecuteApiEndpoint -> __boolean, jsonName disableExecuteApiEndpoint; errors BadRequestException 400, ConflictException 409, NotFoundException 404, TooManyRequestsException 429; HTTP PATCH /v2/apis/{ApiId}, 200), and GetApi echoes it back (GetApi output member DisableExecuteApiEndpoint). The wire effect on the data plane is documented behavior, not modelled: with the default execute-api endpoint disabled, a request to an HTTP API stage on its <api-id>.execute-api.<region>.amazonaws.com URL is refused with HTTP 404 and the body {"message":"Not Found"} — for the AutoDeploy $default stage and for a manually-deployed stage that was never redeployed alike (https://docs.aws.amazon.com/apigateway/latest/developerguide/http-api-disable-default-endpoint.html). A WebSocket API's never-redeployed stage, by contrast, keeps completing the RFC 6455 handshake (101 Switching Protocols) until that stage is itself redeployed; only then is the handshake refused with HTTP 403 and a JSON body carrying exactly the members connectionId, message and requestId, with message being the fixed text "Forbidden" (https://docs.aws.amazon.com/apigateway/latest/developerguide/websocket-api-disable-default-endpoint.html). In that body the connectionId and requestId are per-request values; the 403 status, the member set and the "Forbidden" text are the requirement. For the HTTP refusal, 404 and the exact two-character-key body {"message":"Not Found"} are entirely fixed text — nothing in it comes from the request.

Emulator: the check reaches no assertion whatsoever — the replay reports only 'Error: Check timed out after 60.0s'. Neither of the two HTTP stages ever answers (so neither the pre-update 200 positive control nor the post-update 404 {"message":"Not Found"} is produced), the WebSocket stage never answers a signed handshake with 101, and the post-redeploy 403/Forbidden refusal is never produced either. The scenario is killed at the harness budget with no HTTP status, no error code and no body to compare.

Why: a client cannot tell whether disabling the default endpoint took effect. Code that hardens an API by calling UpdateApi(DisableExecuteApiEndpoint=True) and then verifies the default URL is closed hangs instead of seeing 404, and a deployment pipeline that depends on the documented 'a WebSocket stage stays open until it is redeployed' semantics gets no signal at all — it cannot distinguish 'still serving as AWS would' from 'never served'.

Fix: the apigatewayv2 execute-api front door — its per-stage, per-protocol DisableExecuteApiEndpoint enforcement and the stage-deployment snapshot that enforcement reads, plus the WEBSOCKET upgrade path the same front door must serve so the twin leg can answer at all. The refusal bodies belong in that front door's error serializer, not in the control-plane handler.

Related open issues that do NOT cover this check (the suite left it unowned, so none of them carries its current replay key): 20261110T153046Z-apigatewayv2-iam-lambda-logs-sts-updateapi-disableexecuteapiendpoint-true.md (same check, keyed on a _attempt_handshake frame timeout), 20261112T190000Z-apigatewayv2-the-disableexecuteapiendpoint-check-still-hangs-on-the-front-door-upgrade.md, 20261109T143515Z-apigatewayv2-iam-lambda-logs-sts-a-signed-websocket-handshake-to-a-manually-created.md (there the handshake answered 500), and 20261122T132825Z-apigatewayv2-an-http-api-with-disableexecuteapiendpoint-true-never.md (HTTP-only leg).

Traces: apigatewayv2__iam__lambda__logs__sts.disable-execute-api-endpoint-manual-stage-and-websocket-twin.

## Evidence
Verdict: [mismatch]. Detail, verbatim: 'Error: Check timed out after 60.0s'.

Expected (AWS): Beat 1 — signed GET /hit on both the $default and the manual HTTP stage answers 200 with the integration's body, and a signed WebSocket handshake on the manual WebSocket stage answers 101. Beat 2 — GetApi reports DisableExecuteApiEndpoint true on both APIs. Beat 3 — both HTTP stages answer 404 with the body {"message":"Not Found"} (fixed text, no request-derived parts). Beat 4 — the never-redeployed WebSocket stage still answers 101 on every read across a sustained window. Beat 5/6 — once that stage is redeployed onto a new deployment, the handshake is refused 403 with a JSON body whose members are exactly connectionId, message, requestId and whose message is "Forbidden" (connectionId and requestId are per-request values).

Actual (emulator): no response of any kind is produced on either plane within the harness budget; the check is killed at 60.0 s before reaching any of those assertions, so no status, error code or body exists to compare.

## Steps to Reproduce
1. Create a Lambda function returning 200 with a marker body.
2. apigatewayv2 CreateApi(ProtocolType=HTTP); CreateIntegration(AWS_PROXY, PayloadFormatVersion 2.0) to that function; CreateRoute('GET /hit', AuthorizationType=AWS_IAM); CreateStage('$default', AutoDeploy=True); CreateDeployment then CreateStage('manual', DeploymentId=<that deployment>).
3. Create a second API with ProtocolType=WEBSOCKET, RouteSelectionExpression='$request.body.action', an AWS_PROXY $connect route (AuthorizationType=AWS_IAM), CreateDeployment, and CreateStage('live', DeploymentId=<that deployment>).
4. Grant apigateway lambda:InvokeFunction on both execute-api ARNs.
5. Send a SigV4-signed GET /hit to each HTTP stage's invoke URL and a signed wss handshake to the WebSocket stage — expect 200/200/101.
6. UpdateApi(ApiId=<http>, DisableExecuteApiEndpoint=True) and UpdateApi(ApiId=<ws>, DisableExecuteApiEndpoint=True); GetApi on each must report the flag true.
7. Re-request both HTTP stages — expect 404 {"message":"Not Found"} on both. Re-handshake the WebSocket stage repeatedly — expect 101 each time.
8. CreateDeployment on the WebSocket API and UpdateStage('live', DeploymentId=<new>), then re-handshake — expect 403 with a body holding connectionId, message='Forbidden', requestId.
Observed: the run never produces any of these responses and is killed at the 60 s cap.

## Resolution

The report's premise — "the execute-api data plane produces no response at all for either
protocol" — is not what this checkout does, and was already not the case when this report was
filed: both planes ANSWER, promptly, on every address an api's default endpoint is reached at.
What this change fixes is the part of the rule the report states that the planes got WRONG, and
what it does not fix is one CAPABILITY of the core, which is why the check still reaches no
verdict.

Fixed — WHEN a change to `DisableExecuteApiEndpoint` reaches a stage, which is not the same
question for the two protocols:

* a WEBSOCKET api's `execute-api` endpoint is now refused by the member the SERVING STAGE'S
  DEPLOYMENT froze, not by the api's current record, so a stage keeps completing the opening
  handshake exactly as it did until a deployment released after the change is the one that stage
  serves — released by the service for an `AutoDeploy` stage, and by `CreateDeployment` /
  `UpdateStage` for a stage pinned by its caller. Before this change the handshake was refused
  the instant the member was set, which is the HTTP rule applied to the wrong protocol
  (`src/state.rs`'s `DeployedConfiguration::disable_execute_api_endpoint`,
  `src/service/data_plane.rs::serves_default_endpoint_as_deployed`, read by
  `src/service/websocket.rs` and `src/service/websocket/transport.rs`);
* an HTTP api's stages are unchanged: they follow the api's own member, with no redeployment,
  which is the asymmetry the report describes;
* every refusal of an opening handshake the GATEWAY states now names the call it refused —
  `connectionId`, `message`, `requestId` and nothing else, the same envelope this plane's frames
  already carried (`src/service/data_plane.rs::websocket_gateway_body`). Before it, the body was
  `{"message": …}` alone.

Driven in `tests/all/disabled_execute_api_endpoint_deploy_gating.rs` over the pinned and
`AutoDeploy` stage, both directions of the transition, both ways a later deployment reaches a
pinned stage, the HTTP contrast, and every gateway refusal class a handshake can earn; the
addressing table in `tests/all/disabled_execute_api_endpoint.rs` releases the deployment a
WEBSOCKET stage now needs.

Fixed alongside it, because the same handshake path answers for it: a `$connect` route whose
`AuthorizationType` is `AWS_IAM` ("for using AWS IAM permissions", `Route$AuthorizationType`)
now requires a CREDENTIAL of the client opening the connection, as the HTTP plane's `AWS_IAM`
routes already did. At the addressing that serves a handshake under a request context — this
emulator's service endpoint — a handshake carrying no credential is refused `403`
`{"message":"Forbidden"}` with nothing the route fronts reached, and one that presents a
credential is past the step, its signature verified through the same authenticator the HTTP
plane asks (`src/service/websocket.rs::connect_authorization`, reading
`src/service/invoke/sigv4_authentication.rs`). The api's own socket is handed a byte stream
rather than a request under a context, so no authenticator is reachable from it: it reads no
credential off the handshake at all — admitting on the strength of one merely being present
would check nothing — and takes the verdict such a surface owes, refusing while this emulator
verifies signatures and serving only while it verifies none. A `NONE` route stays open access,
which is what AWS serves such a handshake anonymously under. Driven at both addressings in
`tests/all/websocket_connect_iam_credential.rs`.

NOT fixed, and not fixable from `services/`: beat 1 and beat 4 of this check need `101 Switching
Protocols` at the address the check dials, which is the emulator's own SERVICE endpoint (this
check's family rewrites the announced URI onto the endpoint under test). That door serves one
BUFFERED request per call — `vendor/smithy-server-runtime/src/service.rs` has no upgrade seam and
`vendor/smithy-server-runtime/src/multi_service_router.rs` strips `connection` and `upgrade` from
every response — so the handshake is answered `501` naming the socket the api's `ApiEndpoint`
announces, and the check's helper retries a `5xx` to its 60 s cap. That capability is owned by
the still-open
`issues/things-that-do-not-work/20261111T090000Z-apigatewayv2-iam-lambda-logs-the-front-door-cannot-upgrade-the-connect-handshake.md`
and `20261112T190000Z-apigatewayv2-the-disableexecuteapiendpoint-check-still-hangs-on-the-front-door-upgrade.md`,
both of which carry this check; answering `101` without such a seam would be a fabricated
success, the client reading EOF behind the upgrade. A client that dials the announced
`ApiEndpoint` as given needs nothing: the api's own socket completes the handshake, keeps
completing it after `UpdateApi(DisableExecuteApiEndpoint=true)` until the stage is redeployed, and
refuses it `403` with the `connectionId`/`message`/`requestId` body once it is.

The replay therefore still reports `Error: Check timed out after 60.0s` — no status, no body and
no verdict — exactly as it did before this change. A later reader should treat it as UNGRADED
rather than as evidence either way; what the emulator answers for every leg it describes is
pinned by the suites named above.
