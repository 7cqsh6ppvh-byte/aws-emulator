Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: apigateway__dynamodb__iam__lambda.e2e-debug-api-gateway-iam-authorization-lifecycle
Issue-Key: apigateway__dynamodb__iam__lambda.e2e-debug-api-gateway-iam-authorization-lifecycle|_reap_log_group#9|Timeout|return
Issue-Commit: 16236d0c6ed2eab86aa01d0d4ffbc6574a120d80

# apigateway__dynamodb__iam__lambda: the IAM-authorization debugging lifecycle still reaches no verdict — the check is cut off at the 60 s harness cap

> _Note: this issue was identified against the code base at commit `16236d0c6ed2eab86aa01d0d4ffbc6574a120d80`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
TestInvokeMethod

## Description
Cause 1 of 1: the AWS_IAM REST-method debugging lifecycle never settles, so none of its deploy/setup/solve/cleanup/destroy phases reaches an observable outcome inside a client-sized budget. The resolved issue 20261128T150607Z-apigateway-dynamodb-iam-lambda-the-iam-authorization-debugging.md claimed this same check; its fix did not restore the check, which still produces no verdict.

AWS: recorded behavior only for the end-to-end trajectory — no single modeled operation states it. The recording completes the whole lifecycle well inside the budget: a REST method whose AuthorizationType is AWS_IAM, deployed to a stage, answers a correctly SigV4-signed GET with the integration's 200 response and answers an unsigned or wrongly-signed request with the IAM refusal, while TestInvokeMethod returns its response envelope (status, body, log) for the same method. Each step is a single request/response, so the recorded run reaches its verdict in seconds.

Emulator: the check is killed by the harness at its cap with the single diagnostic `Check timed out after 60.0s` and no response recorded for any phase — the emulator never produced the state the check polls for. Hypothesis: one of the REST-stage invoke or TestInvokeMethod calls never answers (the same shape as the resolved issue above), so the check's poll runs to the deadline instead of ever being graded.

Why: a client debugging IAM authorization on a REST API gets no answer at all — neither the 200 for a signed request nor the refusal for an unsigned one nor a TestInvokeMethod envelope — so the entire AWS_IAM authorization surface of API Gateway is unverifiable and anything built on it hangs rather than failing fast.

Fix: the API Gateway data-plane stage handler and TestInvokeMethod handler for AWS_IAM-authorized methods — whichever of them does not answer must complete its response rather than leaving the caller waiting.

Traces: apigateway__dynamodb__iam__lambda.e2e-debug-api-gateway-iam-authorization-lifecycle.

## Evidence
Expected: every phase of the lifecycle completes and the check grades the signed-GET 200, the unsigned refusal and the TestInvokeMethod envelope (the recording does so inside the budget).
Actual: verdict `mismatch` with the only detail `Error: Check timed out after 60.0s` — no HTTP status, error code or body was ever returned for the graded steps.

## Steps to Reproduce
1. Create a REST API with a method whose AuthorizationType is AWS_IAM and an integration backed by Lambda/DynamoDB, and deploy it to a stage.
2. Issue a SigV4-signed GET to the deployed stage URL for that method.
3. Call TestInvokeMethod for the same resource/method.
4. Observe that the run never completes: no response is produced for the graded calls within the 60 s budget.
