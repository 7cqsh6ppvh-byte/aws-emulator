Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: apigateway__lambda.xsvc-apigateway-3-http-proxy-function-url-round-trips-path-query-headers
Issue-Key: apigateway__lambda.xsvc-apigateway-3-http-proxy-function-url-round-trips-path-query-headers|run#15|AssertionError|assert seen.get("host") == fn["host"], (
Issue-Commit: 64e29f63efe77e90f5808f5ce8143be137a54544

# apigateway__lambda: an HTTP_PROXY integration still forwards the Host header without the integration URI's port, so the backend is addressed on the wrong authority

> _Note: this issue was identified against the code base at commit `64e29f63efe77e90f5808f5ce8143be137a54544`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutIntegration

## Description
Cause 1 of 1: a REST API method with an HTTP_PROXY integration now reaches its backend (the function-URL hang that open issue 20261103T031416Z-apigateway-lambda-http-proxy-integrations-pointed-at-a.md describes no longer occurs for this check — the 404/500 pass-through siblings pass), but the Host header the gateway writes on the outbound request carries only the host component of the integration `uri` and drops its port. NOTE: this exact cause was filed before and is marked FIXED as 20261122T005913Z-apigateway-lambda-apigateway-an-http-proxy-integration-rewrites-the-host.md; the call is NOT refused (the stage answers 200 and the backend echoes its request), so this is not a refusal reopen — the port-dropping Host rewrite is simply still present and must be re-fixed.

AWS: for an HTTP / HTTP_PROXY integration, API Gateway opens the connection to the integration `uri` and replaces the client's Host header with that endpoint's AUTHORITY — the host plus `:port` whenever the URI names a port other than the scheme's default. The client's own Host is not forwarded. Smithy: apigateway PutIntegration input members `type` (enum value HTTP_PROXY) and `uri`; the Host-rewrite rule itself is not modelled — recorded behavior only, and the recording shows the backend receiving the integration endpoint's full host:port. All other forwarding assertions in the same check (greedy sub-path with the stage stripped, repeated query keys, custom request headers, x-amzn-apigateway-api-id, the remapped x-amzn-Remapped-x-amzn-RequestId) are satisfied; only Host diverges.

Emulator: the backend's echoed `headers.host` is the bare host of the integration URI with no port, while the integration endpoint it was actually reached on is host:port. Verbatim from the replay: `AssertionError: backend Host was '127.0.0.1'; HTTP_PROXY must address the integration host '127.0.0.1:36731'`. In that message the FIXED requirement is "the forwarded Host equals the integration URI's authority"; `127.0.0.1` and `36731` are per-run values taken from the emulator-published function URL under test and are not part of the requirement.

Why: any backend that routes or signs on Host sees a different authority than the one it is served on — virtual-hosted backends route to the wrong vhost, a SigV4 canonical request computed over Host fails to verify, and self-referencing redirects/absolute links the backend builds from Host point at the wrong port. A client that fronts a ported HTTP endpoint with API Gateway therefore cannot be exercised at all.

Fix: the execute-api HTTP/HTTP_PROXY integration request builder — the step that derives the outbound Host header from the parsed integration `uri`. It must emit the URI's authority (host plus port when the URI carries one), not the host component alone.

Traces: apigateway__lambda.xsvc-apigateway-3-http-proxy-function-url-round-trips-path-query-headers.

## Evidence
Expected: the Host header received by the HTTP_PROXY backend equals the authority of the integration `uri` (host, plus `:port` when the URI names a non-default port).
Actual, verbatim from the replay:
  File "check_apigateway__lambda_xsvc_apigateway_3_http_proxy_function_url_round_trips_path_query_headers.py", line 53, in run
  assert seen.get("host") == fn["host"], (
  AssertionError: backend Host was '127.0.0.1'; HTTP_PROXY must address the integration host '127.0.0.1:36731'
The response status through the stage is 200 and every other forwarded element (method, greedy path /items/abc/def, query color=blue&size=9&tag=a&tag=b with the repeated key, x-probe-token, x-second-header, x-amzn-apigateway-api-id, the remapped backend request id) matches; the Host authority is the only divergence. Fixed part of the requirement: Host = the integration URI's authority. Variable parts: the host and port, taken from the integration `uri` of the request under test.

## Steps to Reproduce
1. CreateFunction (python3.x) and CreateFunctionUrlConfig with AuthType NONE; note the published FunctionUrl, whose authority carries a port in this environment.
2. CreateRestApi (REGIONAL) with a greedy `{proxy+}` resource and an ANY method whose integration is type=HTTP_PROXY, integrationHttpMethod=ANY, uri=<function URL>/{proxy}; CreateDeployment + stage.
3. GET `<stage base>/items/abc/def?color=blue&size=9&tag=a&tag=b` with extra request headers.
4. Have the backend echo the headers it received and read `host`.
5. Observed: the host component only, with the port dropped. Expected: the integration endpoint's full authority host:port.
