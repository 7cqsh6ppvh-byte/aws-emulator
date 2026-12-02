Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: apigatewayv2.deep-apigatewayv2-2-enforce-disable-execute-api-endpoint-404-and-restore apigatewayv2.deep-apigatewayv2-3-stagesem-manual-stage-serves-deployment-snapshot
Issue-Shape-Id: com.amazonaws.apigatewayv2#ApiGatewayV2
Issue-Key: apigatewayv2.deep-apigatewayv2-2-enforce-disable-execute-api-endpoint-404-and-restore|_wait_status#24|Timeout|time.sleep(interval_s)
Issue-Key: apigatewayv2.deep-apigatewayv2-3-stagesem-manual-stage-serves-deployment-snapshot|_http#45|Timeout|with urllib.request.urlopen(req, timeout=timeout_s) as resp:
Issue-Commit: 8c7126de35c6057a8c566d650641745576d9f67b

# apigatewayv2: 2 net-new causes — the DisableExecuteApiEndpoint 404/restore cycle and the non-autoDeploy stage's deployment snapshot each reach no verdict (both scenarios spin to the 60 s cap)

> _Note: this issue was identified against the code base at commit `8c7126de35c6057a8c566d650641745576d9f67b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
UpdateApi

## Description
Two independent execute-api data-plane contracts of an HTTP API are unobservable on this emulator: each scenario is cut off at the harness's 60 s cap without ever producing the answers the contract consists of. Both are filed as one issue because both belong to the apigatewayv2 execute-api front door, but they are DISTINCT root causes and must both be closed.

Cause 1 of 2: UpdateApi(DisableExecuteApiEndpoint) is not enforced-then-restored on the default execute-api endpoint, and the scenario never settles.
AWS: Smithy (apigatewayv2) UpdateApi accepts `DisableExecuteApiEndpoint` (__boolean, jsonName `disableExecuteApiEndpoint`, PATCH /v2/apis/{ApiId}) and both UpdateApi and GetApi echo it on the Api shape. Once the flag is true, the API's own `https://<api-id>.execute-api.<region>.amazonaws.com` endpoint stops serving: every request to any stage of THAT api is refused by the gateway with HTTP 404 and body {"message": "Not Found"} — fixed text `Not Found` under the member name `message`, nothing interpolated — and the request is never delivered to the integration, so the backend sees no invocation at all. The refusal is scoped to the one API: a twin API with the flag unset, fronting the same Lambda, keeps answering 200 in the same instant. Setting the flag back to false restores the same URL to 200 with the integration's response, and that request IS delivered. Reference: AWS's http-api-disable-default-endpoint guide.
Emulator: no verdict is reached. Replay detail is the bare `Error: Check timed out after 60.0s`, so the emulator never produced the post-disable 404, the twin's concurrent 200, or the post-restore 200; none of the three can be checked against it. Hypothesis: the front door never converges on the disabled state after UpdateApi (the status the check polls for never arrives, or arrives and un-arrives), so every poll burns the window; the replay gives no diagnosis beyond the timeout.
Why: DisableExecuteApiEndpoint is how a client takes the default endpoint out of service once a custom domain fronts the API. A client cannot tell whether the default endpoint is still reachable, gets no 404 refusal where AWS gives one, and cannot verify that a refused request was not delivered to the backend — so an API the client believes is private stays open, and a re-enable cannot be confirmed either.
Traces: apigatewayv2.deep-apigatewayv2-2-enforce-disable-execute-api-endpoint-404-and-restore.

Cause 2 of 2: a stage without AutoDeploy does not hold its deployment snapshot — the manual-stage-vs-autoDeploy snapshot scenario reaches no verdict.
AWS: Smithy (apigatewayv2) CreateStage takes `AutoDeploy` (__boolean) and `DeploymentId` (Id), and GetStage echoes both; CreateDeployment (POST /v2/apis/{ApiId}/deployments) takes an optional `StageName` and returns a new `DeploymentId` with `DeploymentStatus`/`AutoDeployed`. A stage created with an explicit DeploymentId and no AutoDeploy serves the snapshot of that deployment: after UpdateIntegration changes the IntegrationUri to a different backend, the AutoDeploy `$default` twin mints a NEW DeploymentId and converges on the new backend, while the pinned stage keeps serving the OLD backend's response and its DeploymentId does not move. Only an explicit CreateDeployment(ApiId, StageName=<pinned stage>) advances the pinned stage: it returns a DeploymentId different from the first, the stage's DeploymentId becomes that new id, and only then does the pinned URL serve the new backend. Reference: AWS's http-api-stages guide.
Emulator: no verdict is reached. Replay detail is the bare `Error: Check timed out after 60.0s` — so neither the autoDeploy twin's convergence on the new backend, nor the pinned stage's hold on the old one, nor the DeploymentId movement after the explicit deployment was ever observed. Hypothesis: the autoDeploy `$default` stage never republishes after UpdateIntegration (the check waits up to 180 s for the twin to serve the new backend before it can compare anything), so the whole scenario stalls before its first comparison.
Why: a client pins a stage to a deployment precisely so that control-plane edits do not reach production until it deploys them. If the snapshot is not held, an UpdateIntegration leaks straight into a pinned stage and a staged rollout silently has no staging; if the autoDeploy twin never republishes, an AutoDeploy stage silently serves a stale configuration forever.
Traces: apigatewayv2.deep-apigatewayv2-3-stagesem-manual-stage-serves-deployment-snapshot.

Fix: for cause 1, the apigatewayv2 execute-api front door's request-resolution component — the step that consults the resolved API's DisableExecuteApiEndpoint flag before route selection and integration dispatch, and returns the gateway's 404 {"message":"Not Found"} envelope without invoking the integration — plus whatever makes that state observable on the wire rather than leaving the poll unresolved. For cause 2, the stage/deployment state and the front door's stage resolution: the deployment snapshot a non-AutoDeploy stage is bound to must be the configuration served for that stage, AutoDeploy stages must mint a new deployment on a control-plane change to the api's routes/integrations, and CreateDeployment(StageName=...) must rebind the named stage to the new deployment id.

Cross-reference: open issues 20261129T213240Z-apigatewayv2-iam-lambda-logs-sts-apigatewayv2-updateapi-disableexecuteapiendpoint-true-reaches-no-verdict-on.md, 20261110T153046Z-apigatewayv2-iam-lambda-logs-sts-updateapi-disableexecuteapiendpoint-true.md and 20261112T190000Z-apigatewayv2-the-disableexecuteapiendpoint-check-still-hangs-on-the-front-door-upgrade.md describe the same surface as cause 1, and 20261101T041930Z-apigatewayv2-3-net-new-root-causes-the-http.md names the non-autoDeploy stage deployment snapshot of cause 2; the replay report does not mark either of these checks as owned by any of them, so they are filed here and those issues are named for cross-reference only.

## Evidence
Cause 1 — apigatewayv2.deep-apigatewayv2-2-enforce-disable-execute-api-endpoint-404-and-restore
Expected (AWS): after UpdateApi(ApiId=<target>, DisableExecuteApiEndpoint=True), GetApi reports the flag True on the target ONLY and False on the twin; every GET on the target's `$default` invoke URL answers 404 with body exactly {"message": "Not Found"}, carries none of the backend's response, and the backend logs no invocation for those requests; in the same instant every GET on the twin's invoke URL answers 200 with the backend's marker and IS logged; after UpdateApi(..., DisableExecuteApiEndpoint=False), GetApi reports False and the same target URL answers 200 with the backend's marker again and that request IS logged.
Actual (emulator): no verdict produced. Replay detail: `Error: Check timed out after 60.0s`. No post-disable status, no refusal body, no post-restore status was ever observed.

Cause 2 — apigatewayv2.deep-apigatewayv2-3-stagesem-manual-stage-serves-deployment-snapshot
Expected (AWS): with `$default` (AutoDeploy=True) and `pinned` (DeploymentId=<first deployment>, AutoDeploy unset) both serving backend A, UpdateIntegration(IntegrationUri=<backend B>) makes `$default` serve backend B and its GetStage DeploymentId change to a new id, while `pinned` continues to answer 200 with backend A's body on every sample and its GetStage DeploymentId stays <first deployment>; CreateDeployment(ApiId, StageName="pinned") returns a DeploymentId different from the first, after which `pinned` serves backend B and GetStage reports the new DeploymentId.
Actual (emulator): no verdict produced. Replay detail: `Error: Check timed out after 60.0s`. Neither the twin's convergence on backend B, nor the pinned stage's hold on backend A, nor any DeploymentId transition was observed.

## Steps to Reproduce
Cause 1 (deep-apigatewayv2-2-enforce-disable-execute-api-endpoint-404-and-restore):
1. CreateFunction (python3.12) returning 200 text/plain with a fixed marker from its MARKER env var and printing an `x-sim2real-nonce` request header it echoes into its log.
2. Twice (roles "target" and "twin"): CreateApi ProtocolType=HTTP; CreateIntegration AWS_PROXY onto that function (IntegrationMethod=POST, PayloadFormatVersion=2.0); CreateRoute `GET /hit` onto the integration; CreateStage `$default` with AutoDeploy=True; lambda AddPermission for apigateway.amazonaws.com on arn:aws:execute-api:<region>:<account>:<apiId>/*/*.
3. Positive control: GET <stage url>/hit on both APIs answers 200 with the marker.
4. UpdateApi(ApiId=<target>, DisableExecuteApiEndpoint=True); GetApi must report True for the target and False for the twin.
5. Poll the target's invoke URL until it answers 404 continuously; then, three times, GET the target with a unique nonce header (expect 404 and body {"message":"Not Found"}, no marker) and GET the twin with a unique nonce header (expect 200 + marker).
6. In the backend log group /aws/lambda/<fn>, every twin nonce must appear and no target nonce ever may.
7. UpdateApi(ApiId=<target>, DisableExecuteApiEndpoint=False); GetApi reports False; poll the target URL back to 200 and confirm one more GET returns the marker and is logged.
Observed: the run never completes — killed at the 60 s cap with no graded answer.

Cause 2 (deep-apigatewayv2-3-stagesem-manual-stage-serves-deployment-snapshot):
1. CreateFunction twice (python3.12), each returning 200 text/plain with its own marker (A and B); grant apigateway invoke on arn:aws:execute-api:<region>:<account>:<apiId>/*/* for both.
2. CreateApi ProtocolType=HTTP; CreateIntegration AWS_PROXY onto function A (PayloadFormatVersion=2.0); CreateRoute `GET /snap`.
3. CreateStage `$default` with AutoDeploy=True; CreateDeployment(ApiId) -> first DeploymentId; CreateStage `pinned` with DeploymentId=<first>.
4. Confirm both stages serve 200 + marker A stably; GetStage `pinned` reports AutoDeploy not true and DeploymentId=<first>.
5. UpdateIntegration(ApiId, IntegrationId, IntegrationUri=<function B arn>).
6. Poll `$default`/snap until it serves marker B; GetStage `$default` DeploymentId must have changed. Interleave and then hold GETs on `pinned`/snap: every sample must still be 200 + marker A, and GetStage `pinned` DeploymentId must still be <first>.
7. CreateDeployment(ApiId, StageName="pinned") -> a new DeploymentId; `pinned`/snap must then serve marker B and GetStage `pinned` must report the new DeploymentId.
Observed: the run never completes — killed at the 60 s cap with no graded answer.
