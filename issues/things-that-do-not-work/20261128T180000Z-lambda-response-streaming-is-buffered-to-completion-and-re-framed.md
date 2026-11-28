Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: lambda.stream-response-chunks-map-onto-handler-writes lambda.stream-provisioned-streaming-function-streams-from-prewarmed-environment lambda.function-url-response-stream-mode-chunks-over-https lambda.stream-url-http-response-stream-metadata-sets-status-headers-and-cookies
Issue-Shape-Id: com.amazonaws.lambda#AWSGirApiService
Issue-Key: lambda.stream-response-chunks-map-onto-handler-writes|run#18|AssertionError|assert spread >= HANDLER_SLEEP_S / 2.0, (
Issue-Key: lambda.stream-provisioned-streaming-function-streams-from-prewarmed-environment|run#22|AssertionError|assert warm["spread"] >= HANDLER_SLEEP_S / 2.0, (
Issue-Key: lambda.function-url-response-stream-mode-chunks-over-https|_signed_get_lines#14|Timeout|with urllib.request.urlopen(req, timeout=timeout_s) as resp:
Issue-Commit: 76f746b5965121353b22ae227b995a601e952faf

# lambda: a response-streaming invocation is buffered to completion and then re-framed

> _Filed out of `20261107T135301Z-lambda-9-net-new-root-causes-in-durable.md` (cause 5 of 9),
> whose other causes are resolved. The keys above are that bundle's; everything else in it
> either passes now or is filed separately._

## Operation
InvokeWithResponseStream

## Description
AWS: `InvokeWithResponseStream` and a `RESPONSE_STREAM` function URL deliver each handler write
as it happens — "your function streams payload results as they become available"
(`InvokeMode`) — so frame arrival times track the handler's own writes, and the HTTP answer of
a streaming URL cannot declare a `Content-Length` because its length is not known when the
first byte goes out.

Emulator: every frame arrives at once. 'the first and last frame arrived 0.000s apart, but the
handler sleeps 2.7s between its first and last write — the response was buffered to completion
and then re-framed. Arrivals: [0.0, 0.0, 0.0, 0.0]'; the same for a pre-warmed provisioned
environment (2.1 s); and a `RESPONSE_STREAM` function URL answers `Content-Length: 32`.

Why: a client that consumes a stream incrementally — progress, time to first byte, long-running
output — sees none of that behaviour and cannot tell a streamed answer from a buffered one.

Where it is: the run completes BEFORE a byte of the answer can be written.
`crate::state::run_invocation` is awaited to completion and only then are its chunks read
(`services/service-com-amazonaws-lambda-awsgirapiservice/src/service/function_url.rs`, the
`run_invocation(..).await` in `serve`), and the published function-URL address answers a fully
buffered body (`answer(..) -> http::Response<Full<Bytes>>` in
`src/state/function_url_endpoint.rs`, fed by `callback.http_connector().call(..).await`), whose
exact size hint is what makes hyper declare the length. Delivering each write as it happens
needs the run to be driven on a task of its own with its chunks handed over through a channel,
and a response body fed from that channel through the plane, the in-process transport and the
listener.

Fix: the streaming response path in the invoke runtime and the function-URL data plane — the
chunks have to reach the client while the handler is still running, and the streaming answer
must be framed without a `Content-Length`.

## Evidence
'the first and last frame arrived 0.000s apart, but the handler sleeps 2.7s between its first
and last write … Arrivals: [0.0, 0.0, 0.0, 0.0]'; 'the provisioned invocation's first and last
frame arrived 0.000s apart, but the handler sleeps 2.1s across its writes'; 'a RESPONSE_STREAM
URL cannot know the body length up front, yet it answered with Content-Length: 32'; and
`{'content-type': 'text/plain', …, 'content-length': '25', …}` where the streamed answer must
carry none.

## Steps to Reproduce
1. Create a function whose handler writes several chunks with a sleep between them and
   `InvokeWithResponseStream` it; the frames all arrive together.
2. `CreateFunctionUrlConfig(InvokeMode='RESPONSE_STREAM')` on the same function and GET the
   URL; the answer carries a `Content-Length`.
