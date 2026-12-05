Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: apigateway__lambda__logs.apigw-lambda-authorizer-deny-blocks-backend-invocation
Issue-Key: apigateway__lambda__logs.apigw-lambda-authorizer-deny-blocks-backend-invocation|_stays_absent#22|Timeout|time.sleep(interval_s)
Issue-Commit: 16236d0c6ed2eab86aa01d0d4ffbc6574a120d80

# apigateway__lambda__logs: a TOKEN authorizer's Deny/Allow differential reaches no verdict — the deployed REST stage never answers inside the 60 s harness cap

> _Note: this issue was identified against the code base at commit `16236d0c6ed2eab86aa01d0d4ffbc6574a120d80`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
TestInvokeAuthorizer

## Description
Cause 1 of 1: the deployed REST stage fronted by a TOKEN Lambda authorizer never answers, so neither the Deny leg nor the Allow leg of the check is ever graded. Related open issues describe the same shape on neighbouring headings — 20261023T170254Z-apigateway-lambda-three-integration-behaviour-checks-never-complete.md and 20261103T031416Z-apigateway-lambda-http-proxy-integrations-pointed-at-a.md — but neither carries this check's replay key and neither is this service heading.

AWS: recorded behavior only for the trajectory. The recording shows a deployed stage whose method is guarded by a TOKEN authorizer answering, for a token the authorizer denies, HTTP 403 with the explicit-deny refusal and leaving no invocation marker in the backend function's log group; and for an allowing token, HTTP 200 with the backend's response and the marker present in CloudWatch Logs. Both legs are single request/response round trips plus a bounded log poll, and the recorded run reaches its verdict inside the budget.

Emulator: the check is killed by the harness at its cap with the single diagnostic `Check timed out after 60.0s`; no status code, no body and no log event were produced for either leg. Hypothesis: the request to the deployed stage never returns (the authorizer invocation or the stage's response path does not complete), so the check's poll runs to the deadline.

Why: a client cannot tell an authorizer Deny (403, backend untouched) from an Allow (200, backend invoked) — the whole point of a TOKEN authorizer. Worse than a wrong status: the request hangs, so callers time out rather than receiving the refusal, and the "backend was not invoked" guarantee of a Deny cannot be relied on.

Fix: the API Gateway data-plane stage handler's Lambda-authorizer path — the stage must complete its response (403 on a Deny decision without invoking the integration, 200 on an Allow) instead of leaving the request open.

Traces: apigateway__lambda__logs.apigw-lambda-authorizer-deny-blocks-backend-invocation.

## Evidence
Expected: a denying token answers HTTP 403 and the backend log group holds no invocation marker, while an allowing token answers HTTP 200 and the marker appears.
Actual: verdict `mismatch` with the only detail `Error: Check timed out after 60.0s` — neither leg produced a response.

## Resolution

Cause 1 of 1 — FIXED, and fixed before this report was worked, which the report's own drift note
anticipates. A deployed method whose `authorizationType` is `CUSTOM` is decided by the policy the
Lambda function of its `Authorizer` returned for the value the request carried at the authorizer's
`identitySource`, evaluated against the ARN of the method addressed, and the request is answered
TERMINALLY on the connection it arrived on, before the integration is dispatched: `403` with API
Gateway's explicit-deny sentence and `AccessDeniedException` in `x-amzn-errortype` for a matched
`Deny`, with the backing function never run, and the integration's own `200` for an allowing token.
The gate is `services/service-com-amazonaws-apigateway-backplanecontrolservice/src/service/invoke.rs`
(`authorization_refusal` -> `invoke/custom_authorizer.rs::{obtained,decided}` -> `invoke/lambda_proxy.rs`),
and the stage's record of each answer is written by `src/service/invoke/stage_logs.rs::delivered`.

What this change adds is the one level the report is really about and no suite reached: the emulator
as a customer STARTS it. `core/router/tests/all/apigateway_started_token_authorizer_backend_log_group.rs`
drives the whole recorded trajectory against the built binary over a real TLS connection, with that
process's own request-signature verification on — an execution role carrying AWS's managed
execution-role policy, both handlers archived into packages by CloudFormation, the `TOKEN`
authorizer, the `AWS_PROXY` integration, the invoke grants, the deployment, the account's CloudWatch
role and the stage's `accessLogSettings`. Four rows span the decision classes before and after the
backing function has ever run, and after every one of them both the backend's own log group and the
access-log destination are read. Measured on that binary: the denying token is answered `403` with
the explicit-deny sentence in 0.73 s, the backend's group shows no run of it, the allowing token is
answered `200` with the run's own envelope in 0.47 s, that run's line then appears, and each answer
leaves exactly one access-log record carrying its status, the request id the answer reported and the
stage-qualified path. The whole scenario — two Python functions created and `Active`, four served
invokes, one Lambda run, every log delivery and every read — takes about 3 s.

What still fails on replay is the check's own wall clock: `Error: Check timed out after 60.0s`, whose
recorded failure site is the fixed-window absence watch (`_stays_absent`, at `time.sleep(interval_s)`)
— a span the check sleeps out whatever the emulator answers, and not an answer of this emulator,
which serves every leg of this scenario in about three seconds. The earlier reports carrying this
same replay key are `20261113T100050Z-apigateway-lambda-logs-a-token-lambda-authorizer-s.md`,
`20261124T223818Z-apigateway-lambda-logs-the-token-authorizer-deny-scenario.md` and
`20261130T024358Z-apigateway-lambda-logs-the-token-authorizer-deny-scenario--r2.md`; the sibling
check `apigateway__cognito-idp__lambda.apigw-cognito-authorizer-missing-token-not-delivered` is
killed in the same helper.

## Steps to Reproduce
1. Create an authorizer Lambda that returns an IAM policy with Effect Deny for one token value and Allow for another, and a backend Lambda that logs a marker.
2. Create a REST API method with a TOKEN authorizer bound to the authorizer function, an access log destination, and deploy it to a stage.
3. GET the deployed stage URL with the denying token, then with the allowing token.
4. Observe that neither request produces a response within the 60 s budget.
