Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: apigateway__lambda.apigw-lambda-response-streaming-delivers-payload-past-the-10mb-rest-api-limit apigateway__lambda.apigw-lambda-response-streaming-malformed-output-rejected-with-502 apigateway__lambda.apigw-lambda-response-streaming-proxy-integration-delivers-metadata-and-body apigateway__lambda.dotnet-rest-api-proxy-request-fields-and-response-shaping apigateway__lambda.go-handler-apigw-proxy-request-fields-and-response-shape-round-trip apigateway__lambda.java-apigw-proxy-request-fields-and-response-shaping-round-trip apigateway__lambda.ruby-apigw-rest-proxy-request-fields-and-response-shaping
Issue-Key: apigateway__lambda.apigw-lambda-response-streaming-delivers-payload-past-the-10mb-rest-api-limit|_poll_http#16|TimeoutError|raise TimeoutError(f"{url} never answered: the run budget ended first; not graded")
Issue-Key: apigateway__lambda.apigw-lambda-response-streaming-malformed-output-rejected-with-502|_poll_http#20|TimeoutError|raise TimeoutError(f"{url}: the run budget ended first; not graded")
Issue-Key: apigateway__lambda.apigw-lambda-response-streaming-proxy-integration-delivers-metadata-and-body|_poll_http#15|TimeoutError|raise TimeoutError(f"{url}: the run budget ended first; not graded")
Issue-Key: apigateway__lambda.dotnet-rest-api-proxy-request-fields-and-response-shaping|_poll#13|TimeoutError|raise TimeoutError(f"{what}: the run budget ended first; not graded")
Issue-Key: apigateway__lambda.go-handler-apigw-proxy-request-fields-and-response-shape-round-trip|_poll_http#15|TimeoutError|raise TimeoutError(f"{what}: the run budget ended first; not graded")
Issue-Key: apigateway__lambda.java-apigw-proxy-request-fields-and-response-shaping-round-trip|_poll_until#20|TimeoutError|raise TimeoutError(f"{description}: the run budget ended first; not graded")
Issue-Key: apigateway__lambda.ruby-apigw-rest-proxy-request-fields-and-response-shaping|_poll#16|TimeoutError|raise TimeoutError(f"{what}: the run budget ended first; not graded")
Issue-Commit: 4af6fe348796155ab3d15351b3986489ccde628e

# apigateway__lambda: 2 net-new causes — a deployed REST stage's AWS_PROXY integration never answers, for response-streaming functions and for .NET/Go/Java/Ruby handlers (7 checks hang to the budget)

> _Note: this issue was identified against the code base at commit `4af6fe348796155ab3d15351b3986489ccde628e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
Invoke

## Description
This issue carries 2 distinct root causes in the apigateway__lambda deployed-stage (execute-api) request path. A fixer must close BOTH before submitting; each cause lists its own failing check ids.

Cause 1 of 2: a deployed REST API stage whose method has an AWS_PROXY (Lambda proxy) integration to a function configured for response streaming never answers — the request is accepted and no HTTP response is ever produced, so the check is killed when the run budget ends.
AWS: recorded behavior only (execute-api is a data plane with no Smithy-modelled operation; the apigateway Smithy model covers only the control plane — PutIntegration/CreateDeployment etc.). Real AWS answers every request to a deployed stage promptly: for a well-formed proxy response it returns the handler's statusCode, its headers and its body (the recordings poll for HTTP 200 and the streamed body, including a body larger than the buffered REST-API response quota); for a Lambda proxy integration whose output is not a well-formed proxy response it returns HTTP 502 with the body {"message": "Internal server error"} (fixed text; no variable part) and an x-amzn-ErrorType of InternalServerErrorException. In every case a status arrives.
Emulator: no response at all. The three recordings fail in the harness' poll helper with TimeoutError '<execute-api url>: the run budget ended first; not graded' (e.g. 'https://127.0.0.1:44017/_aws/execute-api/<api-id>/test/big never answered', 'https://127.0.0.1:42669/_aws/execute-api/<api-id>/test/ok', 'https://127.0.0.1:35835/_aws/execute-api/<api-id>/test/stream'). Host, port, api id and stage path are per-run values and are not part of the requirement; the requirement is that SOME status is returned. The emulator returned none, so neither the 200-with-body case nor the 502 'Internal server error' case is reachable.
Why: a client gets an indefinite hang instead of a status. SDKs and HTTP clients block to their own socket timeout, retry/backoff is never exercised, and a caller cannot distinguish 'the integration streamed a large body' from 'the integration returned malformed output (502)' from 'the emulator crashed'. Anything that fronts a streaming Lambda through a REST API is untestable.
Fix: the execute-api front door for REST stages and its AWS_PROXY integration invoker — specifically the streaming-invoke path (the integration must invoke the function and then always terminate the HTTP exchange, mapping a well-formed proxy response to its status/headers/body and a malformed one to 502 {"message": "Internal server error"}).
Traces: apigateway__lambda.apigw-lambda-response-streaming-delivers-payload-past-the-10mb-rest-api-limit, apigateway__lambda.apigw-lambda-response-streaming-malformed-output-rejected-with-502, apigateway__lambda.apigw-lambda-response-streaming-proxy-integration-delivers-metadata-and-body.

Cause 2 of 2: the same deployed-stage AWS_PROXY path never answers when the integration target is a function on a non-Python managed runtime (.NET, Go on provided.al2023, Java, Ruby) — the stage never starts answering 200, so the request-field echo and response-shaping behaviour is never observed.
AWS: recorded behavior only. On real AWS the proxy integration hands the handler the proxy event (path, raw query string, lowercased headers, isBase64Encoded for binary content types) and returns to the caller exactly the statusCode, headers and body the handler shaped, identically for every supported runtime identifier; the deployed stage begins answering 200 as soon as the deployment exists.
Emulator: no response at all, for all four runtimes. The recordings fail with TimeoutError 'GET /probe answers through the AWS_PROXY integration: the run budget ended first; not graded', 'REST API GET /items/42: ...', 'GET https://127.0.0.1:42573/_aws/execute-api/<api-id>/live/echo?x=hello123: ...' and 'the deployed stage starts answering 200: ...'. The literal urls, api ids, ports and marker query values are per-run and are not the requirement.
Why: every cross-language proxy-integration contract (request field fidelity, binary/base64 handling, response shaping) is unverifiable, and a client written against AWS hangs rather than receiving a status.
Fix: the deployed-stage AWS_PROXY integration invoker plus the runtime families it must be able to invoke — the integration must complete the invoke for .NET/Go/Java/Ruby targets and serialize the handler's proxy response back to the caller, and it must answer with a status even when the target invoke fails.
Traces: apigateway__lambda.dotnet-rest-api-proxy-request-fields-and-response-shaping, apigateway__lambda.go-handler-apigw-proxy-request-fields-and-response-shape-round-trip, apigateway__lambda.java-apigw-proxy-request-fields-and-response-shaping-round-trip, apigateway__lambda.ruby-apigw-rest-proxy-request-fields-and-response-shaping.

Related open issues that do NOT carry these replay keys and therefore do not cover these 7 checks: 20261023T170254Z-apigateway-lambda-three-integration-behaviour-checks-never-complete.md, 20261023T210711Z-apigateway-lambda-four-integration-authorizer-behaviour-checks-hang.md, 20261103T031416Z-apigateway-lambda-http-proxy-integrations-pointed-at-a.md and 20261127T214652Z-apigateway-lambda-10-net-new-causes-aws-iam.md (deployed-stage/proxy-event causes), and 20261113T060617Z-lambda-invoke-refuses-every-managed-runtime-family-other-than.md (the managed-runtime invoke family relevant to Cause 2).

## Evidence
Cause 1 (3 checks, verdict [error]):
Expected: the deployed stage answers; HTTP 200 with the handler's headers and the streamed body (including a body past the buffered REST-API response quota), and HTTP 502 with body {"message": "Internal server error"} when the streaming handler's output is not a well-formed proxy response.
Actual: no status at all. 'TimeoutError: https://127.0.0.1:44017/_aws/execute-api/<api>/test/big never answered: the run budget ended first; not graded' (report line 9053); 'TimeoutError: https://127.0.0.1:42669/_aws/execute-api/<api>/test/ok: the run budget ended first; not graded' (line 9340); 'TimeoutError: https://127.0.0.1:35835/_aws/execute-api/<api>/test/stream: the run budget ended first; not graded' (line 9643).

Cause 2 (4 checks, verdict [error]):
Expected: the deployed stage answers HTTP 200 and the proxy response (status, headers, body, isBase64Encoded handling) the .NET/Go/Java/Ruby handler produced.
Actual: no status at all. 'TimeoutError: GET /probe answers through the AWS_PROXY integration: the run budget ended first; not graded' (line 10716); 'TimeoutError: REST API GET /items/42: the run budget ended first; not graded' (line 11013); 'TimeoutError: GET https://127.0.0.1:42573/_aws/execute-api/<api>/live/echo?x=hello123: the run budget ended first; not graded' (line 12180); 'TimeoutError: the deployed stage starts answering 200: the run budget ended first; not graded' (line 12921).

In all 7 the emulator accepted the create/deploy control-plane calls (they are not the failing step) and then produced no HTTP response on the execute-api path. Hosts, ports, api ids, stage names and marker values differ per run and are not requirements.

## Steps to Reproduce
1. Create a REST API, add a method with an AWS_PROXY (Lambda proxy) integration, grant lambda:InvokeFunction to apigateway, and create a deployment/stage.
2. Cause 1: point the integration at a function whose handler streams its response (response-streaming invoke mode). GET the deployed stage path — expect HTTP 200 with the handler's headers and full body; then make the handler emit output that is not a well-formed proxy response and GET again — expect HTTP 502 with body {"message": "Internal server error"}.
3. Cause 2: point the integration at a function on dotnet, provided.al2023 (Go), java and ruby runtimes in turn and GET the deployed stage path — expect HTTP 200 and the proxy response the handler shaped (status, headers, body, base64 handling).
4. Observe that in every case the request never returns any status before the run budget ends.
5. Re-replay exactly the 7 check ids listed in trace_ids to confirm a fix.

## Resolution

Cause 1 of 2 — FIXED, and the three response-streaming checks now replay green.

The stage DID answer every one of these requests; what it answered was the API's
`API_CONFIGURATION_ERROR` gateway response (`500`), and the harness' poll helper treats any
status but the expected one as "not answered yet", which is what consumed the run budget. The
reason behind that refusal was that the integration's `uri` named Lambda's RESPONSE-STREAMING
invocation resource —
`arn:aws:apigateway:{region}:lambda:path/2021-11-15/functions/{function-arn}/response-streaming-invocations`
— and the data plane read only the buffered one (`…/invocations`), so it resolved no function to
invoke. Lambda publishes the function-invoking action at BOTH resources over the same
`FunctionName` (`Invoke` at `POST /2015-03-31/functions/{FunctionName}/invocations`,
`InvokeWithResponseStream` at
`POST /2021-11-15/functions/{FunctionName}/response-streaming-invocations`), so a `uri` naming
either of them names the function the method invokes. `invoked_function_path` in
`services/service-com-amazonaws-apigateway-backplanecontrolservice/src/service/invoke/lambda_proxy.rs`
now accepts either resource, for every integration that reads that path form (`AWS_PROXY`, the
non-proxy `AWS` type and an authorizer's `authorizerUri` alike). The relay that turns a streamed
answer into the method response was already in place, so with the function resolved the recorded
`200` with the announcement's headers and body, the 11 MiB body past the REST payload quota and
the `502` `{"message": "Internal server error"}` for an announcement that describes no response
all follow.

Cause 2 of 2 (.NET, Go, Java and Ruby behind `AWS_PROXY`) — NOT fixed, and still a PLATFORM
BLOCKER, for the reason the earlier filing of these same four traces recorded. Each needs the
emulator to RUN a handler of a managed runtime it embeds no engine for: `engine_for` in
`services/service-com-amazonaws-lambda-awsgirapiservice/src/state/execution.rs` resolves an
engine for the `python…` and `nodejs…` runtime families and for no other, so such an invocation
is `Unrunnable::NoEngine`, Lambda answers the modelled `InvalidRuntimeException`, and the stage
answers its own `500` with no function answer to pass through. Serving them means hosting a .NET
CLR, a JVM, a compiled-Go image and a Ruby interpreter inside this process; this platform
provides no containers and no external processes to host one, and no maintained in-process Rust
crate runs any of the four. That capability is a core Lambda one, tracked by
`issues/things-that-do-not-work/20261113T060617Z-lambda-invoke-refuses-every-managed-runtime-family-other-than.md`,
which owns the `lambda|Invoke|InvalidRuntimeException` key; the four traces
(`dotnet-rest-api-proxy-request-fields-and-response-shaping`,
`go-handler-apigw-proxy-request-fields-and-response-shape-round-trip`,
`java-apigw-proxy-request-fields-and-response-shaping-round-trip`,
`ruby-apigw-rest-proxy-request-fields-and-response-shaping`) stay failing until it is served.
