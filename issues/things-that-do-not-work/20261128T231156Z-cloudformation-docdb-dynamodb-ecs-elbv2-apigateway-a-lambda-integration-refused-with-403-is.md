Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__docdb__dynamodb__ecs__elbv2__firehose__lambda__rds.cdk-nine-stack-estate-deploys-serves-and-destroys cloudformation__docdb__dynamodb__ecs__elbv2__firehose__lambda__rds.cdk-nine-stack-estate-delivery-stream-echoes-buffering-hints
Issue-Key: cloudformation__docdb__dynamodb__ecs__elbv2__firehose__lambda__rds.cdk-nine-stack-estate-deploys-serves-and-destroys|_assert_api_refused_and_function_serves#19|AssertionError|assert "Invalid permissions on Lambda function" in refused.get("log", ""), (
Issue-Key: cloudformation__docdb__dynamodb__ecs__elbv2__firehose__lambda__rds.cdk-nine-stack-estate-delivery-stream-echoes-buffering-hints|_assert_api_refused_and_function_serves#19|AssertionError|assert "Invalid permissions on Lambda function" in refused.get("log", ""), (
Issue-Commit: 40a18db47a25beb156e41a3a88717412175f8ec1

# apigateway: a Lambda integration refused with 403 is logged as an unmatched integration response (API_CONFIGURATION_ERROR) instead of 'Execution failed due to configuration error: Invalid permissions on Lambda function'

> _Note: this issue was identified against the code base at commit `40a18db47a25beb156e41a3a88717412175f8ec1`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
TestInvokeMethod

## Description
Cause 1 of 1: when a REST API's Lambda (AWS/AWS_PROXY) integration cannot invoke its target function because the invoking identity is not allowed `lambda:InvokeFunction`, the emulator maps Lambda's 403 refusal onto its generic "no integration response matched" path and never reports the permission problem in the execution log.

Failing check ids: cloudformation__docdb__dynamodb__ecs__elbv2__firehose__lambda__rds.cdk-nine-stack-estate-deploys-serves-and-destroys, cloudformation__docdb__dynamodb__ecs__elbv2__firehose__lambda__rds.cdk-nine-stack-estate-delivery-stream-echoes-buffering-hints.

AWS: Smithy (services/service-com-amazonaws-apigateway-backplanecontrolservice) models TestInvokeMethod with output members `status: Integer`, `body: String`, `headers`, `multiValueHeaders`, `log: String`, `latency: Long` — `log` is the API Gateway execution log for the test-invoke request, so its content is part of the operation's answer and not incidental. The model says nothing more about the log's text, so for the wording this is recorded behavior only: API Gateway recognises an invoke refused for lack of permission as a *configuration* error on the integration and writes the fixed line `Execution failed due to configuration error: Invalid permissions on Lambda function: <function ARN>` into the execution log before completing the method with status 500 and body `{"message": "Internal server error"}`. In that line the fixed text is `Execution failed due to configuration error: Invalid permissions on Lambda function:` and the only variable part is the integration URI's function ARN, taken from the method's integration. The client-visible 500 / `{"message": "Internal server error"}` the emulator already produces is correct; the diagnosis in `log` is what diverges.

Emulator: `TestInvokeMethod` on the POST method whose integration role may not invoke the function answers status 500 (correct) but its `log` tail reads `... no integration response for the 403 the backend answered, so the call maps to no method response` / `Answered through this API's API_CONFIGURATION_ERROR gateway response` / `Method response body after transformations: {"message":"Internal server error"}` / `Method response headers: [Content-Type=application/json, X-Amzn-Trace-Id=..., x-amzn-ErrorType=InternalServerErrorException]` / `Method completed with status: 500`. The substring `Invalid permissions on Lambda function` never appears. The emulator treats the backend 403 as an ordinary backend status with no matching integration response, i.e. as a selection-pattern/API_CONFIGURATION_ERROR condition, rather than as the invoke-permission configuration error AWS classifies it as. (Per-run values in the quoted log — the timestamps and the trace id — are not part of the requirement.)

Related but NOT the same cause, and not covering this: open issue 20261127T155721Z-apigateway-iam-lambda-logs-apigateway-a-lambda-integration-whose-credentialsarn-role-lacks.md reports a *deployed-stage* invoke answering HTTP 200 with the raw IAM denial as the body. Here the status mapping is already right and the defect is the execution log's classification of the refusal.

Why: a client relying on AWS's behavior loses the only signal that distinguishes a missing `lambda:InvokeFunction` grant from a genuinely mis-wired method. Both AWS and the emulator answer 500 `Internal server error`, so operators and tests read `log` to tell the two apart; against the emulator a permission failure is indistinguishable from an integration-response mapping gap, and any assertion or runbook step that greps the execution log for `Invalid permissions on Lambda function` never matches.

Fix: the REST API method-execution path for Lambda integrations — the step that evaluates the backend's response and selects an integration response. An invoke refused for lack of permission (Lambda answering 403 / AccessDeniedException to the Invoke call) must be classified as an integration configuration error and emit AWS's `Execution failed due to configuration error: Invalid permissions on Lambda function: <function ARN>` line into the execution log that TestInvokeMethod returns in `log`, instead of falling through to the unmatched-integration-response / API_CONFIGURATION_ERROR branch.

Traces: both nine-stack CDK estate checks fail at `_assert_api_refused_and_function_serves`, on `assert "Invalid permissions on Lambda function" in refused.get("log", "")`, after the preceding `refused["status"] == 500` assertion passed.

## Evidence
Check: cloudformation__docdb__dynamodb__ecs__elbv2__firehose__lambda__rds.cdk-nine-stack-estate-deploys-serves-and-destroys (and ...delivery-stream-echoes-buffering-hints), helper `_assert_api_refused_and_function_serves`, line 252.

Expected (AWS): TestInvokeMethod on POST /process returns status 500 with body {"message": "Internal server error"} AND a `log` containing the fixed text `Execution failed due to configuration error: Invalid permissions on Lambda function:` followed by the integration's function ARN.

Actual (emulator): status 500 (OK), but `log` tail is:
  ' no integration response for the 403 the backend answered, so the call maps to no method response\n<ts> : Answered through this API\'s API_CONFIGURATION_ERROR gateway response\n<ts> : Method response body after transformations: {"message":"Internal server error"}\n<ts> : Method response headers: [Content-Type=application/json, X-Amzn-Trace-Id=<per-run>, x-amzn-ErrorType=InternalServerErrorException]\n<ts> : Method completed with status: 500'

AssertionError: the refused POST /process log does not name the missing Lambda permission.

## Steps to Reproduce
1. Deploy a REST API with a POST method whose Lambda integration specifies `credentials` as an IAM role that is NOT granted lambda:InvokeFunction on the target function (the nine-stack CDK estate's LambdaMisc stack wires /process this way and /served with a role that may invoke).
2. Call apigateway.test_invoke_method(restApiId=<api>, resourceId=<id of /process>, httpMethod='POST', body='{"marker":"x"}').
3. Observe status 500 (correct) but a `log` that reports 'no integration response for the 403 the backend answered' and 'API_CONFIGURATION_ERROR gateway response'; it never contains 'Invalid permissions on Lambda function'.
4. Control: the same call against /served returns status 200, so the only difference is the invoke grant.
