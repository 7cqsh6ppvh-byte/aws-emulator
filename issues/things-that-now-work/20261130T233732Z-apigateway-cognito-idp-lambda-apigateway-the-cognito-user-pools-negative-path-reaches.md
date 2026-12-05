Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: apigateway__cognito-idp__lambda.apigw-cognito-authorizer-missing-token-not-delivered
Issue-Key: apigateway__cognito-idp__lambda.apigw-cognito-authorizer-missing-token-not-delivered|_stays_absent#20|Timeout|time.sleep(interval_s)
Issue-Commit: ca772afb080ac27f1b8b3a7ba5d0c12e8609ad31

# apigateway: the COGNITO_USER_POOLS negative path reaches no verdict — the deployed method never answers the unauthenticated GET within the check's budget (times out at 60s)

> _Note: this issue was identified against the code base at commit `ca772afb080ac27f1b8b3a7ba5d0c12e8609ad31`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateAuthorizer

## Description
Cause 1 of 1: a deployed REST method whose authorizationType is COGNITO_USER_POOLS never settles the unauthenticated request, so the authorizer's refusal path cannot be observed at all.

AWS: Smithy (apigateway) models `AuthorizerType` with value COGNITO_USER_POOLS ("for using an Amazon Cognito user pool") and `GatewayResponseType` with UNAUTHORIZED, the response type API Gateway uses for an authorizer refusal. On a deployed stage, a GET to a method with authorizationType=COGNITO_USER_POOLS and an authorizerId naming a COGNITO_USER_POOLS authorizer behaves as follows, and each leg answers promptly: (a) no Authorization header at all -> HTTP 401 with the UNAUTHORIZED gateway response envelope, fixed body text {"message":"Unauthorized"}, and the integration is NOT invoked; (b) an Authorization header carrying a string that is not a verifiable token for the configured pool -> the same HTTP 401 {"message":"Unauthorized"}, integration NOT invoked; (c) the identical request carrying a real IdToken minted by that pool -> HTTP 200 with the integration's own body. The only variable parts of the message are none: "Unauthorized" is fixed text for this error class; the status 401 and the envelope are requirements.

Emulator: the check never reaches any of those three verdicts. It errors with "Error: Check timed out after 60.0s" — the whole budget is consumed before an assertion is evaluated, so the emulator produced neither the 401 refusal, nor a 200, nor a 403, within the window the check polls (it polls the deployed invoke URL accepting any of 200/401/403 before asserting 401). Nothing is asserted about the body, so no comparison of the "Unauthorized" envelope was even reached. Hypothesis (neither the model nor the recording states which leg hung): the deployed stage answers the Cognito-authorized method with a status outside {200,401,403} indefinitely, or the preceding Cognito leg (admin_create_user / admin_set_user_password / admin-initiated auth for the pool user, polled for up to 60s) never yields tokens, so the request leg is never reached.

Why: this is the refusal path of a private API. A client relying on AWS's behavior gets no answer at all from a Cognito-protected method, and the one guarantee the check exists to prove — that an unauthenticated or bogus-token request is refused 401 and never reaches the backend — is unverifiable. In this shape an emulator that silently admitted the request would be indistinguishable from one that hung, which is exactly the exposure of a private API this check guards against.

Fix: the API Gateway REST request path for a method whose authorizationType is COGNITO_USER_POOLS — the authorizer evaluation on the deployed stage and the UNAUTHORIZED gateway response it must emit — together with whatever upstream leg prevents the request from settling (the Cognito user-pool admin auth the check depends on to mint the control IdToken). The method must answer each of the three legs above without polling to exhaustion.

Traces (examples of the one defect): apigateway__cognito-idp__lambda.apigw-cognito-authorizer-missing-token-not-delivered. The open issue 20261025T014422Z-apigateway-cognito-idp-lambda-the-defineauthchallenge-trigger-chain.md and 20261023T114649Z-cognito-idp-cognito-user-pool-lambda-triggers-are-not-invoked.md own other checks in this service but neither carries this check's replay key, and neither is about the COGNITO_USER_POOLS authorizer's refusal path on a deployed REST method.

## Evidence
Check apigateway__cognito-idp__lambda.apigw-cognito-authorizer-missing-token-not-delivered [mismatch]:
  Error: Check timed out after 60.0s

Expected (AWS), per the check's own assertions, none of which was reached:
  - GET <stage>/secure with no Authorization header -> 401, body containing API Gateway's "Unauthorized" envelope, and no BACKEND-INVOKED line in /aws/lambda/<fn>.
  - GET with Authorization: "Bearer not-a-real-jwt.at.all" -> 401, integration not invoked.
  - GET with Authorization: <pool IdToken> -> 200 whose JSON body carries the backend marker, and a BACKEND-INVOKED log line.
Actual (emulator): no verdict at all — the check exhausts its 60s budget while polling the deployed invoke URL for any of 200/401/403, so no status, error code or message was produced to compare.

## Resolution

Cause 1 of 1 — FIXED, and fixed before this report was worked, which the report's own drift note
anticipates. A deployed method whose `authorizationType` is `COGNITO_USER_POOLS` is decided at the
edge, before its integration, from the api's own deployed records and the key sets the user pools
the authorizer's `providerARNs` name publish: a value at `Authorizer$identitySource` that is not a
token one of those pools signed authorized nobody, so the request is answered `401`
`{"message":"Unauthorized"}` through the `UNAUTHORIZED` gateway response with
`UnauthorizedException` in `x-amzn-errortype` and the method's `AWS_PROXY` function is never run; a
token such a pool minted reaches the integration and the client is served the envelope that run
returned. The decision lives in
`services/service-com-amazonaws-apigateway-backplanecontrolservice/src/service/invoke.rs`
(`authorization_refusal` -> `invoke/cognito_user_pools.rs::evaluate` -> `cognito_refusal`), its
wire form in `invoke/gateway_refusal.rs`, and `src/service.rs` claims every addressing of a
deployed stage. The earlier reports carrying this same replay key are
`20261105T223150Z-apigateway-cognito-idp-lambda-a-deployed-rest-api.md`,
`20261119T065828Z-apigateway-cognito-idp-lambda-a-request-with-no.md` and
`20261127T012208Z-apigateway-cognito-idp-lambda-apigateway-a-get-on-a-cognito-user-pools.md`.

Added for this report, because it is the one level of the rule nothing had pinned — the refusal is
owed by records this emulator already holds, so it must be reached WITHOUT the method's integration
target being consulted at all, and it must stop being owed the moment the pool behind it is gone:
`core/router/tests/all/apigateway_cognito_gate_decides_without_its_backend.rs`. One authorizer over
one pool fronts two gated methods that differ only in the state of the `AWS_PROXY` target their uri
names — a function that exists, reports `Active` and has granted API Gateway its invoke, and a name
no function in the account was ever created under. Seven rows span what is presented at the identity
source (nothing, the header carrying nothing, a value that is no token behind the bearer scheme, the
pool's own identity token) against both of those targets, each asserted on its FIRST answer with no
retry of the request, and an eighth leg presents that same identity token once the pool has been
deleted. The backend's own log group is read after every row: it does not exist while nothing has
run, holds exactly one run — the admitted leg's — afterwards, reads the same on a second look, and
is unchanged by the refusal that follows the pool's deletion, while the never-created target's group
never exists at all. The whole scenario (role, archived function, pool, app client, user, admin
sign-in, api, authorizer, two methods, deployment, eight served invokes, one Lambda run and nine log
reads) takes about 2.6 s.

What still fails on replay is the check's own wall clock: `Error: Check timed out after 60.0s`,
whose recorded failure site is the check's fixed-window absence watch (`_stays_absent`, at
`time.sleep(interval_s)`) — the watch was reading and sleeping normally, not waiting on an answer
this emulator owed it, and the span it sleeps out is spent whatever the emulator serves.

## Steps to Reproduce
1. cognito-idp: create a user pool and an app client, admin_create_user a user, admin_set_user_password(Permanent=True), then admin-initiate auth to obtain an IdToken for that user.
2. apigateway CreateRestApi, then CreateAuthorizer(restApiId=<id>, name=<name>, type="COGNITO_USER_POOLS", providerARNs=[<user pool ARN>]).
3. CreateResource /secure; PutMethod(httpMethod="GET", authorizationType="COGNITO_USER_POOLS", authorizerId=<authorizer id>); PutIntegration onto an AWS_PROXY Lambda backend that logs "BACKEND-INVOKED <marker>"; CreateDeployment to stage "test".
4. GET the stage invoke URL for /secure with no Authorization header. Expected: 401 with the "Unauthorized" envelope and no backend invocation. Observed: the request never settles into 200/401/403 and the check is killed at its 60s budget.
5. Repeat with Authorization: "Bearer not-a-real-jwt.at.all" (expect 401), then with the real IdToken (expect 200 carrying the backend marker and a BACKEND-INVOKED log line).
