Issue-Severity: CRITICAL
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: apigateway__lambda.apigw-lambda-custom-integration-non-json-body-rejected apigateway__lambda.lambda-unsigned-get-to-an-iam-rest-api-is-rejected-with-missing-token
Issue-Key: apigateway__lambda.apigw-lambda-custom-integration-non-json-body-rejected|run#28|AssertionError|assert diagnostic == (
Issue-Key: apigateway__lambda.lambda-unsigned-get-to-an-iam-rest-api-is-rejected-with-missing-token|run#13|AssertionError|assert (got["status"], json.loads(got["body"])) == (
Issue-Commit: 1050cb17ad4f9cab5baedb2b1742b1bae7a74b1e

# apigateway__lambda: 2 causes — AWS_IAM is still not enforced on a deployed stage (an unsigned GET is served 200), and the custom-integration non-JSON refusal message drops AWS's backslash-escaped quoting

> _Note: this issue was identified against the code base at commit `1050cb17ad4f9cab5baedb2b1742b1bae7a74b1e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
Invoke

## Description
REOPENS 20261127T214652Z-apigateway-lambda-10-net-new-causes-aws-iam.md: its fix left the call refused. That issue's Cause 6 was resolved as "FIXED (status and class; the sentence is the backend's own)" and its Cause 7 as "NOT REPRODUCED" — this replay shows the refusal text of the first still diverging and the second still answering 200. Two causes, each grounded in a failing behavioral check.

Cause 1 of 2: the custom (non-proxy) Lambda integration's non-JSON-body refusal message is not quoted the way AWS quotes it.
  AWS: recorded behavior only for the execute-api data plane (it is not in the API Gateway Smithy model; the control-plane model types BadRequestException as @httpError 400). A plain-text body posted to a custom integration that has no requestTemplate for that content type is refused HTTP 400 with header x-amzn-ErrorType: BadRequestException and a JSON object body whose "message" is the relayed parser diagnostic. Its fixed text is `Could not parse request body into json: Could not parse payload into json: Unrecognized token \'<token>\': was expecting (JSON String, Number, Array, Object or token \'null\', \'true\' or \'false\')`, followed by the parser's `\n at [Source: ...` location suffix and the closing `"}`. Every quote in that diagnostic — around the offending token and around null/true/false — is written as BACKSLASH + apostrophe. The only variable part is <token>: the first unparseable token of the request body (the body's first word).
  Emulator: same status, same x-amzn-ErrorType, same structure and same wording, but the quotes are bare apostrophes: `Unrecognized token 'pallet': was expecting (JSON String, Number, Array, Object or token 'null', 'true' or 'false')`.
  Why: a client, SDK or gateway test that matches on the refusal message of an unparseable body sees a different string than AWS serves, so the same malformed request is diagnosed differently against the emulator.
  Fix: the Lambda invocation payload parser's diagnostic text, which the API Gateway custom-integration request path passes through unchanged (named by the prior issue's own resolution).
  Traces: apigateway__lambda.apigw-lambda-custom-integration-non-json-body-rejected; the prior resolution points at services/service-com-amazonaws-lambda-awsgirapiservice/src/state/invocation_payload.rs.

Cause 2 of 2: AWS_IAM authorization is not enforced on a deployed REST stage — an unsigned GET is served the function's reply.
  AWS: recorded behavior only. An unsigned request to a deployed stage's method whose authorizationType is AWS_IAM is refused HTTP 403 with the body {"message":"Missing Authentication Token"} (entirely fixed text, no variable part) and the integration is never invoked.
  Emulator: the unsigned GET is answered HTTP 200 with the function's own reply body ({"reply": "pong-<id>"}, the id being a per-run value) — the method's authorization is lost and the backend ran.
  Why: an authorization bypass. Every IAM-protected REST method is open to anonymous callers, so no IAM-authorization behaviour (positive or negative) can be relied on.
  Fix: the execute-api front door's authorizer gate for authorizationType AWS_IAM — refuse when no SigV4 credential is presented — including the path by which the method created with PutMethod(authorizationType=AWS_IAM) and published by CreateDeployment comes to be routed.
  Traces: apigateway__lambda.lambda-unsigned-get-to-an-iam-rest-api-is-rejected-with-missing-token.

## Evidence
Cause 1 — apigateway__lambda.apigw-lambda-custom-integration-non-json-body-rejected, check line 185: AssertionError: refusal message was '{"message": "Could not parse request body into json: Could not parse payload into json: Unrecognized token \'pallet\': was expecting (JSON String, Number, Array, Object or token \'null\', \'true\' or \'false\')\\n at [Source: REDACTED (`StreamReadFeature.INCLUDE_SOURCE'. The emulator's body carries bare apostrophes where the graded diagnostic requires backslash+apostrophe; status 400 and x-amzn-ErrorType: BadRequestException both match, as does the `\n at [Source: ` suffix.

Cause 2 — apigateway__lambda.lambda-unsigned-get-to-an-iam-rest-api-is-rejected-with-missing-token, check line 75: AssertionError: the unsigned GET answered {'status': 200, 'body': '{"reply": "pong-c7f05ee63bff"}'}, expected 403 Missing Authentication Token.

## Steps to Reproduce
1. Cause 1: create a Lambda function echoing its event; CreateRestApi with a CUSTOM (non-proxy) AWS integration to it on POST /notes, with a requestTemplate only for application/json; CreateDeployment to stage 'live'. POST '{"text": "ok"}' as application/json -> 200. POST the plain text body `pallet count is nine` as text/plain -> observe HTTP 400 / x-amzn-ErrorType BadRequestException with the message above; compare the diagnostic up to '\n at [Source: ' against AWS's, which escapes every quote as \'.
2. Cause 2: PutMethod with authorizationType=AWS_IAM on a method whose integration is that function, CreateDeployment, then issue an UNSIGNED GET to the stage URL -> expect 403 {"message":"Missing Authentication Token"} and no invocation; observe 200 with the function's reply.
