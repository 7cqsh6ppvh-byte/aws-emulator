Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: apigateway__lambda__logs.apigw-lambda-authorizer-deny-blocks-backend-invocation
Issue-Key: apigateway__lambda__logs.apigw-lambda-authorizer-deny-blocks-backend-invocation|_stays_absent#22|Timeout|time.sleep(interval_s)
Issue-Commit: 1e02b32a3b82104f31a203094409263b128a8e87

# apigateway__lambda__logs: the TOKEN-authorizer Deny scenario still reaches no verdict — the deployed stage never produces the 403 refusal nor the "backend was not invoked" evidence inside the check budget

> _Note: this issue was identified against the code base at commit `1e02b32a3b82104f31a203094409263b128a8e87`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
Invoke (execute-api data plane, CUSTOM/TOKEN Lambda authorizer Deny)

## Description
Cause 1 of 1: the scenario that proves a Lambda TOKEN authorizer's explicit Deny stops the request before the backend integration runs reaches no verdict against this emulator. Failing check: apigateway__lambda__logs.apigw-lambda-authorizer-deny-blocks-backend-invocation.

NOTE: the open issue 20261107T191316Z-apigateway-lambda-logs-the-lambda-authorizer-deny-check.md describes the same scenario, but the replay suite did not report this failure as owned by it (its recorded replay key does not bind this run's failure), so it is filed here rather than silently dropped. A fixer closing one should re-replay the check id below for both.

AWS: a REST method created with PutMethod(authorizationType="CUSTOM", authorizerId=<TOKEN authorizer>) and an AWS_PROXY integration behaves as follows on the deployed stage. The authorizer Lambda is invoked with the identitySource header value as authorizationToken; when it returns a policyDocument whose statement for execute-api:Invoke on the request's methodArn has Effect "Deny", API Gateway refuses the request at the stage with HTTP 403, response header `x-amzn-errortype: AccessDeniedException`, and a JSON body whose Message is AWS's fixed explicit-deny text ("User is not authorized to access this resource with an explicit deny") — the check only requires the body to contain "not authorized" case-insensitively. The integration is NOT dispatched, so the backend function's own log group `/aws/lambda/<backend-function-name>` receives no invocation record for that request; the variable part is the function name, the fixed part is the `/aws/lambda/` prefix. With accessLogSettings set on the stage, API Gateway writes one access-log record per request into the configured destination log group rendered in the configured format: `$context.status` is the string "403", `$context.path` is the stage-qualified request path ("/<stageName>/<resourcePath>", i.e. the stage name and resource path from the request, not the bare resource path), and `$context.requestId` resolves to a non-empty per-request id. The control leg — the same route, same authorizer, a token the authorizer Allows — answers 200 with the backend's body and the backend's log group then does receive its invocation line.

Emulator: the check produces no response evidence at all. The replay report records only `Error: Check timed out after 60.0s`, so no leg of the workflow returned: neither the denied request's status/body, nor the access-log record, nor the control leg's 200. No status code, error code or log content was observable.

Why: a client cannot verify the single security property a custom authorizer exists for — that an explicit Deny stops the request before the integration runs. Against this emulator an authorizer-protected route gives the caller no answer at all, which is worse than a wrong answer: a request that hangs is indistinguishable from one that was allowed, so an over-permissive authorizer path cannot be detected, and the access-log record that would attribute the 403 to the request is never written.

Fix: the execute-api data-plane request path for a CUSTOM-authorized method must reach a terminal decision — invoke the authorizer, evaluate the returned policyDocument against the request's methodArn, and on Deny return 403 AccessDeniedException with AWS's explicit-deny message without dispatching the integration — and the stage's access-log delivery plus the backend function's CloudWatch Logs delivery must settle so both the written 403 record and the backend group's emptiness are readable.

Traces: apigateway__lambda__logs.apigw-lambda-authorizer-deny-blocks-backend-invocation.

## Evidence
Expected (AWS): the denied request answers HTTP 403 with `x-amzn-errortype: AccessDeniedException` and a body containing AWS's explicit-deny message; the backend function's `/aws/lambda/<backend-name>` log group records nothing for it over the whole absence window; the stage's access-log group gains one record parsing as the configured JSON with status "403", path "/<stage>/<resource>" and a non-empty requestId; the allowing-token control answers 200 carrying the backend's marker and the backend's log line then appears.
Actual (emulator): `Error: Check timed out after 60.0s`. No HTTP status, no error code, no access-log record and no backend log evidence were produced — the workflow reached none of its assertions.

## Resolution

Cause 1 of 1 — FIXED, and fixed before this report was worked, which the report's own drift note
anticipates. A deployed method whose `authorizationType` is `CUSTOM` is decided by the policy the
Lambda function of its `Authorizer` returned for the value the request carried at the authorizer's
`identitySource`, evaluated against the ARN of the method addressed, BEFORE the integration is
dispatched: `403` with `x-amzn-ErrorType: AccessDeniedException` and API Gateway's explicit-deny
sentence for a matched `Deny`, `403` with IAM's no-matching-allow sentence for a policy that admits
the method nowhere, `401` `{"message":"Unauthorized"}` for a request carrying nothing at the
identity source, and the integration's own `200` for an allowing token — with the backing function
never run for any refused request. The gate is `src/service/invoke.rs`
(`authorization_refusal` -> `custom_authorizer::{obtained,decided}` -> `lambda_proxy`), and the
stage's record of each answer is written by `src/service/invoke/stage_logs.rs::delivered`: one
access-log record per answered request into the group its `accessLogSettings` name, rendered by the
configured format, carrying `$context.status`, the stage-qualified `$context.path` and the
`$context.requestId` the answer reported.

The report's own expected body is the one place it disagrees with the recordings: it quotes the
sentence without a closing clause, while the checks that assert that body verbatim expect `... with
an explicit deny in an identity-based policy`. The recording is followed over the report's
narrative.

Added for this report, because the level the report is really about is what a WATCHING client reads
— it does not look once, it looks again while requests keep arriving:
`tests/all/stage_authorizer_absence_holds_under_repetition.rs`. Ten requests in one sequence span
the decision classes before and after the backing function has ever run, and both log groups are
read TWICE after every one of them: the destination holds exactly one record per answered request,
the function's group exactly one run per admitted request, and a second look reads exactly what the
first read — so evidence that grows while nothing but a read happens, and an absence that only holds
until a later request leaks a run, both fail here. The whole scenario (two Python functions created
and `Active`, ten served invokes, two Lambda runs, every log delivery and twenty-two reads) takes
about 3 s.

What still fails on replay is the check's own wall clock: `Error: Check timed out after 60.0s`,
whose recorded failure site is the fixed-window absence watch (`_stays_absent`, at
`time.sleep(interval_s)`) — a span the check sleeps out whatever the emulator answers. The sibling
check `apigateway__cognito-idp__lambda.apigw-cognito-authorizer-missing-token-not-delivered` is
killed in the same helper although nothing of this emulator runs before its absence window at all
(its refusals invoke no function), so the window and the harness cap, not this emulator's work,
are what the budget is spent on.

## Steps to Reproduce
1. Create two Lambda functions: a TOKEN authorizer returning Allow for the token "allow-me" and Deny otherwise (Resource = event["methodArn"]), and a backend that prints an invocation marker and returns 200.
2. CreateRestApi; CreateResource(pathPart="secure"); CreateAuthorizer(type="TOKEN", identitySource="method.request.header.Authorization", authorizerResultTtlInSeconds=0, authorizerUri -> the authorizer function); PutMethod(httpMethod="GET", authorizationType="CUSTOM", authorizerId=<id>); PutIntegration(type="AWS_PROXY", integrationHttpMethod="POST", uri -> the backend function); AddPermission on both functions for apigateway.amazonaws.com.
3. Set the account-level cloudwatchRoleArn, then CreateDeployment/UpdateStage with accessLogSettings pointing at a log group, format = {"requestId":"$context.requestId","status":"$context.status","path":"$context.path"}.
4. GET the stage invoke URL /secure with header Authorization: deny-me.
5. Observe: the request never reaches a 200/401/403 verdict; the check runs out its budget, so the 403, the access-log record and the backend group's emptiness are all unobservable.
