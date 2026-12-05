Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudwatch__lambda.metrics-lambda-function-url-invoke-meters-the-same-as-the-invoke-api
Issue-Key: cloudwatch__lambda.metrics-lambda-function-url-invoke-meters-the-same-as-the-invoke-api|_create_url#5|AssertionError|assert not (p := ctx.published_url_mismatch(cfg["FunctionUrl"])), p
Issue-Commit: 39cf385a3a2849c0b9590f5790a219e2203d1564

# cloudwatch__lambda: the function-URL address CreateFunctionUrlConfig publishes is not served, so the Invocations/Duration metering of a function-URL invoke can never be compared with the Invoke API's

> _Note: this issue was identified against the code base at commit `39cf385a3a2849c0b9590f5790a219e2203d1564`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateFunctionUrlConfig

## Description
Cause 1 of 1: the Lambda function URL the emulator publishes names a host/port the emulator does not serve, so the function-URL leg of the metering comparison never happens and no CloudWatch metric can be observed for it.

  AWS:      CreateFunctionUrlConfig (Smithy: POST /2021-10-31/functions/{FunctionName}/url, HTTP 201) returns a required `FunctionUrl` (@length min 40 max 100). An HTTP request to that address invokes the function, and AWS meters that invocation in AWS/Lambda exactly as an Invoke API call does: the same Invocations (Sum) / Duration / Errors datapoints under the same FunctionName dimension, so GetMetricData over both paths must agree. The model constrains only the string's length, not its DNS shape; for the host form this is recorded behavior only — the requirement is that the published address is the one the request arrives on.
  Emulator: CreateFunctionUrlConfig answers 201 with `FunctionUrl` = `https://<32-hex-url-id>.lambda-url.<region>.localhost:<port>/`, an authority the emulator does not listen on (and whose port differs from the emulator's own), so the check is refused at the published address before it can drive any traffic through the URL: `AssertionError: the emulator published https://b24930e50dad478e9071b171b5900212.lambda-url.us-west-2.localhost:39419/: its host is not one of the emulator's own hosts; a customer of the emulator needs http(s)://127.0.0.1:37019/<resource path>, or http(s)://<own host>:<port>/<path> on a per-resource listener`. The fixed text is that diagnosis; the url id and the two ports are per-run values.
  Why:      A client that meters a function-URL-driven workload gets no invocation at all through the published address, so Invocations/Duration for the URL path are absent and cannot be reconciled with the same function's Invoke API metrics. The metering question is not answered wrongly, it is unanswerable.
  Fix:      The lambda service's function-URL address publication (the `FunctionUrl` serializer shared by CreateFunctionUrlConfig/GetFunctionUrlConfig) plus the front door that must serve it, and then the metric emission on that front door so a URL invoke publishes the same AWS/Lambda datapoints as Invoke. Sibling OPEN issues for the same cause under other service headings — 20261205T171952Z-apigateway-lambda-the-functionurl-published-by-createfunctionurlconfig-names.md, 20261205T173226Z-cloudfront-lambda-the-published-lambda-function-url-names.md, 20261205T180910Z-iam-lambda-logs-sts-the-functionurl-published-by.md — do not carry this check's replay key.
  Traces:   cloudwatch__lambda.metrics-lambda-function-url-invoke-meters-the-same-as-the-invoke-api.

## Evidence
Expected: the published `FunctionUrl` is served, an HTTP GET/POST to it invokes the function, and GetMetricData shows the same AWS/Lambda Invocations/Duration datapoints for the URL path as for an equivalent Invoke API call.

Actual:
  AssertionError: the emulator published https://b24930e50dad478e9071b171b5900212.lambda-url.us-west-2.localhost:39419/: its host is not one of the emulator's own hosts; a customer of the emulator needs http(s)://127.0.0.1:37019/<resource path>, or http(s)://<own host>:<port>/<path> on a per-resource listener
(raised from the harness's published-URL guard; the check aborts in `run` before any URL request is sent, so zero metric datapoints exist for the URL leg).

The 32-hex url id, the published port 39419 and the emulator's own port 37019 are this run's values; the requirement is that the published authority is served.

## Steps to Reproduce
1. CreateFunction (python zip handler) and wait for State=Active.
2. CreateFunctionUrlConfig(FunctionName=<fn>, AuthType="NONE") and AddPermission for lambda:InvokeFunctionUrl.
3. Read `FunctionUrl` from the 201 response: its authority is `<url-id>.lambda-url.<region>.localhost:<port>`, which the emulator does not serve.
4. Attempt an HTTP request to that URL to produce a metered invocation — it never reaches the emulator, so no AWS/Lambda Invocations datapoint is produced for the URL path and GetMetricData cannot be compared with the Invoke API path.
5. Replay cloudwatch__lambda.metrics-lambda-function-url-invoke-meters-the-same-as-the-invoke-api.
