Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudfront__lambda.deep-cloudfront-2-cf-edge-enforce-allowed-methods-post-rejected cloudfront__lambda.origin-access-control-signs-lambda-url-origin-and-direct-call-denied
Issue-Key: cloudfront__lambda.deep-cloudfront-2-cf-edge-enforce-allowed-methods-post-rejected|run#57|PublishedUrlRejected|_url, _route = ctx.endpoint_route(direct_url)
Issue-Key: cloudfront__lambda.origin-access-control-signs-lambda-url-origin-and-direct-call-denied|run#42|PublishedUrlRejected|_url, _route = ctx.endpoint_route(function_url)
Issue-Commit: 75352e5462a16772fa27393aeae25805d243c560

# cloudfront__lambda: the published Lambda function URL names a <id>.lambda-url.<region>.localhost host the emulator does not serve, so no function-URL origin can ever be reached

> _Note: this issue was identified against the code base at commit `75352e5462a16772fa27393aeae25805d243c560`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateFunctionUrlConfig

## Description
Cause 1 of 1: the FunctionUrl the emulator publishes for a Lambda function URL announces an authority that is not one of the emulator's own hosts, so every client — the check itself and CloudFront when the URL is used as an origin domain — has no reachable address for the function.

AWS: CreateFunctionUrlConfig / GetFunctionUrlConfig return FunctionUrl, documented in the Smithy model (service com.amazonaws.lambda#AWSGirApiService, CreateFunctionUrlConfigResponse$FunctionUrl) as "The HTTP URL endpoint for your function." On AWS that endpoint is an address that actually answers the function's invocations: the URL returned is the URL the caller then requests, and the same host is what a CloudFront distribution uses as its origin DomainName for a function-URL origin. The requirement is only that the published endpoint be the address the service is reached on, with the function-URL path and query appended unchanged; the concrete host, port and function-url id are per-environment values and are not part of the contract.

Emulator: the emulator publishes FunctionUrl as https://<32-hex-id>.lambda-url.us-west-2.localhost:<port>/ — an AWS-shaped vanity host under .localhost that the emulator does not listen on. Replaying either check, the harness rejects the announced endpoint before any request is made: 'simparity.published.PublishedUrlRejected: endpoint_url was given https://2772d698816e45eeb38084f12220da73.lambda-url.us-west-2.localhost:35945/?nonce=... (published by the emulator or built by the check): its host is not one of the emulator's own hosts; a customer of the emulator needs http(s)://127.0.0.1:<port>/<resource path>, or http(s)://<own host>:<port>/<path> on a per-resource listener'. The second check fails identically with https://19b745603f9347a0b86c0f8c2e7184d2.lambda-url.us-west-2.localhost:37897/ . The port in the announced URL is not even the port the emulator serves on (the harness names a different loopback port), so the announcement is self-inconsistent as well as unresolvable.

Why: a client that does what AWS's contract says — take FunctionUrl and request it, or hand it to CloudFront as an origin DomainName — cannot reach the function at all. Name resolution of <id>.lambda-url.<region>.localhost yields nothing the emulator answers, so the whole function-URL data plane is unreachable: neither the edge-enforced allowed-methods refusal (POST rejected at the distribution, GET served from the function-URL origin) nor the OAC-signed function-URL origin / direct-call-denied differential can be observed, and no amount of correct CloudFront behavior can compensate because the origin address itself is fictional.

Fix: the Lambda function-URL handlers' published-endpoint construction — the FunctionUrl value built by CreateFunctionUrlConfig and echoed by GetFunctionUrlConfig (and the same value where CloudFront resolves a function-URL origin DomainName) must be built from the emulator's own serving authority (or a per-resource listener the emulator actually binds), not from a synthesized <id>.lambda-url.<region>.localhost name.

Related but not covering this: open issue 20261025T220525Z-cloudfront-lambda-the-oac-signed-lambda-function-url.md describes the OAC-signed function-URL origin path never completing, and 20261201T231516Z-lambda-2-causes-a-two-violation-validationexception-lists.md covers a missing member on a published FunctionUrl; neither carries these checks' replay keys and neither states the unreachable-host root cause above.

Traces: the two failing checks below, both aborted at the published-endpoint gate with PublishedUrlRejected on the lambda-url.<region>.localhost host.

## Evidence
Expected (AWS): CreateFunctionUrlConfig/GetFunctionUrlConfig return a FunctionUrl whose authority is an address that serves the function's invocations — on this emulator, its own serving authority (e.g. http(s)://127.0.0.1:<served port>/<path>) or a per-resource listener it binds; path and query are appended unchanged.

Actual (emulator):
  check deep-cloudfront-2-cf-edge-enforce-allowed-methods-post-rejected ->
    simparity.published.PublishedUrlRejected: endpoint_url was given https://2772d698816e45eeb38084f12220da73.lambda-url.us-west-2.localhost:35945/?nonce=p1796491733631152166 (published by the emulator or built by the check): its host is not one of the emulator's own hosts; a customer of the emulator needs http(s)://127.0.0.1:32801/<resource path>, or http(s)://<own host>:<port>/<path> on a per-resource listener
  check origin-access-control-signs-lambda-url-origin-and-direct-call-denied ->
    simparity.published.PublishedUrlRejected: endpoint_url was given https://19b745603f9347a0b86c0f8c2e7184d2.lambda-url.us-west-2.localhost:37897/ (published by the emulator or built by the check): its host is not one of the emulator's own hosts; a customer of the emulator needs http(s)://127.0.0.1:38573/<resource path>, or http(s)://<own host>:<port>/<path> on a per-resource listener

The hex function-url ids, the ports and the nonce are per-run values; the defect is the shape of the announced authority (<id>.lambda-url.<region>.localhost) and the fact that it is neither resolvable nor the port the emulator serves.

## Resolution

FIXED. `state::function_url::announced_function_url` composes the published value on an address
this emulator is REACHED at — the `host:port` of the listener opened for that one URL, else the
emulator's own endpoint the create reached, else the port the process is served on — with the
url id behind the reserved data-plane marker the plane claims it at
(`state::function_url::local_endpoint_url`): `https://<host:port>/_aws/lambda-url/<url-id>/`. No
synthesized `<id>.lambda-url.<region>.<zone>` name is announced any more: the core admits as its
own only the interface it bound (`vendor/server/src/listener_guard.rs:164`, the `Host` allowlist
of `vendor/server/src/listeners.rs:114`), and nothing on the machine resolves such a name, so it
was an endpoint no client could reach. `published_function_url` resolves an announced AUTHORITY
only where that authority identifies the URL by itself
(`state::function_url::identifying_announced_authority`), so announcing on the shared endpoint
claims no other traffic arriving at the front door.

Both replay keys report `fixed`. The rule is pinned by
`tests/all/function_url_published_address_leads_back.rs`,
`tests/all/function_url_announced_endpoint.rs`, `tests/all/function_url_announced_host_identity.rs`
and `tests/all/function_url_config.rs`, and — over a real socket, dialling the published address
on the port it names — by
`services/service-com-amazonaws-lambda-awsgirapiservice/tests/all/function_url_published_endpoint_is_dialable.rs`,
beside a unit test over the announced-address composition and its round trip back to the url id.

## Steps to Reproduce
1. Create an execution role and a Lambda function (python handler returning a 200 with a marker body).
2. Call CreateFunctionUrlConfig on the function (AuthType NONE for the allowed-methods check, AWS_IAM for the OAC check) and read FunctionUrl from the response (GetFunctionUrlConfig returns the same value).
3. Request that URL directly, or create a CloudFront distribution whose origin DomainName is that URL's host and request the distribution's edge domain.
4. Observe the announced authority is <32-hex-id>.lambda-url.<region>.localhost:<port> — a host the emulator does not listen on, and a port different from the one it serves — so the request has no reachable target and the harness refuses the published endpoint (PublishedUrlRejected) before any invocation happens.
