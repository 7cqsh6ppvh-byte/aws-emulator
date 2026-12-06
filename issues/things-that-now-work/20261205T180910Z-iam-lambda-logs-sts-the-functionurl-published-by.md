Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: iam__lambda__logs__sts.url-sourceip-from-tcp-connection-not-client-x-forwarded-for
Issue-Key: iam__lambda__logs__sts.url-sourceip-from-tcp-connection-not-client-x-forwarded-for|_create_url#4|AssertionError|assert not (p := ctx.published_url_mismatch(cfg["FunctionUrl"])), p
Issue-Commit: e1e23d1cb90232f137c0babf089b82e4f8c2a07a

# iam__lambda__logs__sts: the FunctionUrl published by CreateFunctionUrlConfig names a <url-id>.lambda-url.<region>.localhost host on a port the emulator does not serve, so the function-URL request-context check never reaches the function

> _Note: this issue was identified against the code base at commit `e1e23d1cb90232f137c0babf089b82e4f8c2a07a`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateFunctionUrlConfig

## Description
Cause 1 of 1: the address the emulator publishes for a Lambda function URL is not an address the emulator serves, so no caller can reach the function through its published URL. The check dies on the very first use of the URL that CreateFunctionUrlConfig just handed it, before any request leaves the client.

  AWS:      CreateFunctionUrlConfig (Smithy: POST /2021-10-31/functions/{FunctionName}/url, HTTP 201; output member FunctionUrl -> com.amazonaws.lambda#FunctionUrl, required, @length min 40 max 100; errors InvalidParameterValueException 400 / ResourceConflictException 409 / ResourceNotFoundException 404 / TooManyRequestsException 429 / ServiceException 500). That FunctionUrl is the function's live HTTPS data-plane address: an HTTPS request to it invokes the function and the function receives it as a Lambda-URL event whose requestContext.http.sourceIp is the client's real TCP peer, with x-forwarded-for / x-forwarded-proto / x-forwarded-port / x-amzn-trace-id headers alongside. Recorded behavior only for the host form itself: the model constrains only the string's length, not its DNS shape; the requirement the check depends on is that the published URL is an address the request actually arrives on.

  Emulator: CreateFunctionUrlConfig returns a URL whose authority is `<url-id>.lambda-url.<region>.localhost:<per-url-port>` — the recorded run shows `https://2550ab2fdab144429fc1ad98d06be6be.lambda-url.us-west-2.localhost:41209/` — while the emulator is reachable only on its own host and port (that run: `http(s)://127.0.0.1:41729/<resource path>`). Both the hostname and the port in the published URL are ones the emulator does not answer on, so the published address is refused before a request is sent: `AssertionError: the emulator published https://<url-id>.lambda-url.<region>.localhost:<port>/: its host is not one of the emulator's own hosts; a customer of the emulator needs http(s)://127.0.0.1:<port>/<resource path>, or http(s)://<own host>:<port>/<path> on a per-resource listener`. The fixed text of that refusal is the diagnosis — the published host is not one of the emulator's own hosts; the 32-hex url id, the `lambda-url.<region>.localhost` suffix, the published port and the emulator's own port are this run's values, not requirements. Note that the published port also differs from the port the emulator is reached on, so a caller cannot re-point either host or port.

  Why:      A client that creates a function URL and then calls it gets an unusable address: the service announces an address other than the one it is reached on, so the function is unreachable through its documented public entry point. Everything layered on the URL becomes unobservable rather than merely wrong — in this check, that requestContext.http.sourceIp is always the real TCP peer and never a client-supplied X-Forwarded-For, that an absent X-Forwarded-For is synthesized as the real sourceIp, that a supplied one is passed through verbatim, and that x-forwarded-proto=https, x-forwarded-port=443 and a documented `Root=1-<8hex>-<24hex>` x-amzn-trace-id accompany it.

  Fix:      The lambda service's function-URL address publication (the FunctionUrl serializer shared by CreateFunctionUrlConfig and GetFunctionUrlConfig) together with the front door that is supposed to serve it: the published authority must be a host:port the emulator actually listens on and routes to that function URL (the emulator's own host/port with the url id carried in a routable way, or a per-resource listener that is really bound), and the URL request path must then populate the Lambda-URL event's requestContext/headers. Related open issues cover the same publication defect for other service groupings and carry neither this check's replay key nor this grouping: `20261205T171952Z-apigateway-lambda-the-functionurl-published-by-createfunctionurlconfig-names.md`, `20261205T173226Z-cloudfront-lambda-the-published-lambda-function-url-names.md`, and cause 2 of `20261201T231516Z-lambda-2-causes-a-two-violation-validationexception-lists.md` (the url-id DNS label of the published host).

  Traces:   iam__lambda__logs__sts.url-sourceip-from-tcp-connection-not-client-x-forwarded-for.

## Evidence
Expected: the `FunctionUrl` returned by CreateFunctionUrlConfig is an address the emulator serves, so a signed HTTPS GET to it invokes the function and returns the handler's echo of the Lambda-URL event (sourceIp = the client's real TCP peer, x-forwarded-for synthesized from it when absent and passed through verbatim when supplied, x-forwarded-proto=https, x-forwarded-port=443, x-amzn-trace-id matching Root=1-<8hex>-<24hex>).

Actual (recorded run; the url id and both ports are per-run values):
  File "check_iam__lambda__logs__sts_url_sourceip_from_tcp_connection_not_client_x_forwarded_for.py", line 169, in _create_url
    assert not (p := ctx.published_url_mismatch(cfg["FunctionUrl"])), p
  AssertionError: the emulator published https://2550ab2fdab144429fc1ad98d06be6be.lambda-url.us-west-2.localhost:41209/: its host is not one of the emulator's own hosts; a customer of the emulator needs http(s)://127.0.0.1:41729/<resource path>, or http(s)://<own host>:<port>/<path> on a per-resource listener

The value comes straight from the emulator: the check reads `lam.create_function_url_config(FunctionName=<fn>, AuthType="AWS_IAM")["FunctionUrl"]` and is refused on it immediately, so no HTTP request to the function URL is ever made and none of the sourceIp / X-Forwarded-For assertions are reached.

## Steps to Reproduce
1. CreateRole with a lambda.amazonaws.com trust policy and attach AWSLambdaBasicExecutionRole.
2. CreateFunction (python3.12 zip handler that returns json.dumps(event) with statusCode 200) and wait for State=Active.
3. CreateFunctionUrlConfig(FunctionName=<fn>, AuthType="AWS_IAM").
4. Read `FunctionUrl` from the response: its authority is `<url-id>.lambda-url.<region>.localhost:<port>` — a host and port the emulator does not listen on, and a port different from the one the emulator is reached on.
5. Issue a SigV4-signed HTTPS GET to that URL (after AddPermission for lambda:InvokeFunctionUrl and lambda:InvokeFunction scoped to the caller). The address cannot be reached; the harness refuses the published URL.
6. Replay the behavioral check iam__lambda__logs__sts.url-sourceip-from-tcp-connection-not-client-x-forwarded-for.
