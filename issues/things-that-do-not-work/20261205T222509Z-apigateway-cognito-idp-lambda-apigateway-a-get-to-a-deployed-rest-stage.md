Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: apigateway__cognito-idp__lambda.apigw-cognito-authorizer-missing-token-not-delivered
Issue-Key: apigateway__cognito-idp__lambda.apigw-cognito-authorizer-missing-token-not-delivered|_stays_absent#20|Timeout|time.sleep(interval_s)
Issue-Commit: 7052d971f68abe032849bddc6369803ddbb91475

# apigateway: a GET to a deployed REST stage whose method is authorized by a COGNITO_USER_POOLS authorizer never answers — no 401 and no response at all, the check is killed at the 60 s budget

> _Note: this issue was identified against the code base at commit `7052d971f68abe032849bddc6369803ddbb91475`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
execute-api:Invoke

## Description
One root cause, grounded in 1 failing check.

Cause 1 of 1: data-plane traffic driven at a deployed REST stage whose method carries authorizationType=COGNITO_USER_POOLS never completes, so the authorizer's deny contract produces no observable result.

AWS: recorded behavior only for the data plane — a request to a deployed stage is not a modeled SDK operation. The control-plane configuration under test IS modeled (apigateway CreateAuthorizer with type=COGNITO_USER_POOLS and providerARNs, PutMethod with authorizationType=COGNITO_USER_POOLS, PutIntegration type=AWS_PROXY, CreateDeployment). Real API Gateway answers such a request promptly: with no Authorization header at all, and with an Authorization header carrying a string that is not a verifiable pool token, it answers HTTP 401 with the body `{"message":"Unauthorized"}` and the error-type header `x-amzn-ErrorType: UnauthorizedException`, and it does NOT invoke the AWS_PROXY integration; a real IdToken from the configured pool yields the integration's HTTP 200. The message is fixed text (`Unauthorized`) with no variable parts.

Emulator: no HTTP response is produced for the request at all. The check polls the stage URL for any of 200/401/403 and is terminated by the harness — `Error: Check timed out after 60.0s` — so neither a status code, nor an error code, nor a body is ever served.

Why: a client calling its own deployed, Cognito-protected API blocks until its own socket/SDK timeout instead of getting a prompt 401, which is indistinguishable from a network fault; and because nothing answers, the whole authorizer contract — reject unauthenticated and unverifiable tokens without running the backend, admit a real pool IdToken — is unverifiable, so an over-permissive authorizer would go unnoticed.

Fix: the execute-api data-plane request path for deployed REST stages and the COGNITO_USER_POOLS authorizer evaluation it runs before the integration must terminate and respond (401 `{"message":"Unauthorized"}` for a missing or unverifiable token, without invoking the integration). Related open issue 20261023T170254Z-apigateway-cognito-idp-lambda-five-causes-cognito-authorizer.md describes the same hang family and names this check in its trace list, but it does not carry this check's current replay key (its Issue-Key pins `_poll_http#15`), so this failure is not covered by it; 20261023T125454Z-apigateway-traffic-driven-at-a-deployed-rest-api-and.md covers other hanging deployed-stage traffic.

Traces: apigateway__cognito-idp__lambda.apigw-cognito-authorizer-missing-token-not-delivered.

## Evidence
Failing check apigateway__cognito-idp__lambda.apigw-cognito-authorizer-missing-token-not-delivered [mismatch]:

Error: Check timed out after 60.0s

Expected (first assertion the check makes after setup): the unauthenticated `GET <stage-url>/secure` answers HTTP 401 with a body containing API Gateway's `Unauthorized` envelope, and the backend is never invoked (no `BACKEND-INVOKED <marker>` line in the function's log group).
Actual: the request never resolves — the check's poll for a status in (200, 401, 403) never sees one and the harness kills the check at its 60 s budget. No status, no error code and no body were served, so the emulator accepted the request and never answered it.

(The 60.0 s figure is the harness's remaining budget and the stage host/port and marker are per-run values; the requirement is that the request is answered at all, with 401 and the `Unauthorized` envelope.)

## Steps to Reproduce
1. Create a Cognito user pool with a user.
2. Create a REST API; CreateAuthorizer(type=COGNITO_USER_POOLS, providerARNs=[pool arn], identitySource=method.request.header.Authorization); CreateResource pathPart=secure; PutMethod(GET, authorizationType=COGNITO_USER_POOLS, authorizerId=<id>); PutIntegration(type=AWS_PROXY) at a Lambda function; AddPermission for apigateway; CreateDeployment to stage `test`.
3. GET https://<invoke-url>/test/secure with no Authorization header.
4. Expect HTTP 401 with body `{"message":"Unauthorized"}` within seconds and no invocation of the function.
5. Observe no response at all; the request never resolves and the check is killed at the 60 s budget.
