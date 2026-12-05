Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: apigateway__lambda__logs.apigw-lambda-authorizer-deny-blocks-backend-invocation
Issue-Key: apigateway__lambda__logs.apigw-lambda-authorizer-deny-blocks-backend-invocation|_stays_absent#22|Timeout|time.sleep(interval_s)
Issue-Commit: 39cf385a3a2849c0b9590f5790a219e2203d1564

# apigateway__lambda__logs: a deployed REST stage fronted by a TOKEN Lambda authorizer never settles — the deny/allow request pair is cut at the 60 s harness ceiling, so the authorizer-blocks-the-backend behavior reaches no verdict

> _Note: this issue was identified against the code base at commit `39cf385a3a2849c0b9590f5790a219e2203d1564`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
TestInvokeMethod

## Description
Cause 1 of 1: the data-plane request pair that exercises a REST API TOKEN authorizer never completes against the emulator — the check is terminated at the harness's 60 s ceiling with no HTTP response and no error code, so neither the Deny path nor the Allow path produces an observable.

  AWS:      Recorded behavior only — this is an apigateway data-plane behavior the Smithy model does not describe as a response shape. On real AWS, a REST method configured with `authorizationType=CUSTOM` and a TOKEN Lambda authorizer that returns a policy with `Effect: Deny` for `execute-api:Invoke` on the request's `methodArn` makes the deployed stage answer HTTP 403 with body `{"Message":"User is not authorized to access this resource with an explicit deny"}` and the backend integration is NOT invoked (no handler log line reaches the backend function's CloudWatch log group). The same method with the allowing token answers HTTP 200 with the backend's body and the backend's marker line does appear in its log stream. Both legs answer within seconds.
  Emulator: neither leg answers. The check is killed by the harness with `Error: Check timed out after 60.0s` — no status code, no error code, no message, and no backend log evidence either way. The authorizer-deny request and the authorizer-allow request both hang rather than being answered or refused.
  Why:      A client that protects a REST stage with a Lambda authorizer gets no response at all: a Deny is indistinguishable from an Allow, from a 5xx, and from a hang. The security-relevant guarantee the authorizer exists for — an explicit Deny answers 403 and the backend is never invoked — cannot be relied on, and a client with any request timeout simply fails.
  Fix:      The apigateway data-plane front door that serves a deployed stage and its CUSTOM/TOKEN authorizer step: the stage request must reach a terminal response (403 with the explicit-deny message on Deny, 200 with the integration response on Allow) instead of hanging, and the backend integration must only be invoked on Allow. Related OPEN issues for other service headings describe the same hang-to-the-60-s-cap shape on apigateway data-plane paths and do NOT carry this check's replay key: 20261103T031416Z-apigateway-lambda-http-proxy-integrations-pointed-at-a.md and 20261023T170254Z-apigateway-cognito-idp-lambda-five-causes-cognito-authorizer.md.
  Traces:   apigateway__lambda__logs.apigw-lambda-authorizer-deny-blocks-backend-invocation.

## Evidence
Expected: with the TOKEN authorizer returning `Effect: Deny` for `execute-api:Invoke` on `event["methodArn"]`, the deployed stage answers HTTP 403 and the backend function logs no `BACKEND-INVOKED <marker>` line; with the allowing token (`authorizationToken == "allow-me"`) the stage answers HTTP 200 with the backend's JSON body and the `BACKEND-INVOKED <marker>` line appears in the backend's log stream. (`<marker>` is a per-run generated name — the fixed part is the `BACKEND-INVOKED ` prefix and the 403 explicit-deny message.)

Actual:
  Error: Check timed out after 60.0s
No HTTP status, no error code, no message and no log evidence were produced for either leg — the stage request does not terminate. Verdict recorded by the suite as [mismatch] for apigateway__lambda__logs.apigw-lambda-authorizer-deny-blocks-backend-invocation.

## Steps to Reproduce
1. CreateFunction for the TOKEN authorizer (returns Allow only when `authorizationToken == "allow-me"`, otherwise Deny on `event["methodArn"]`) and for the backend (prints `BACKEND-INVOKED <marker>` and returns a 200 proxy response); wait for both State=Active.
2. CreateRestApi, create the resource/method with `authorizationType=CUSTOM` and a TOKEN authorizer pointed at the authorizer function, wire the backend as an AWS_PROXY integration, AddPermission so apigateway may invoke both, and CreateDeployment to a stage.
3. Call the deployed stage URL with a denying `Authorization` token, then with `allow-me`.
4. Observe that neither request returns; the check is cut at the 60 s harness ceiling with no response.
5. Replay apigateway__lambda__logs.apigw-lambda-authorizer-deny-blocks-backend-invocation.
