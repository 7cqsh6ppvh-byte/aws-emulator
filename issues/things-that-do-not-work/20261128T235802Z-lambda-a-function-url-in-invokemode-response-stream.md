Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: lambda.function-url-response-stream-mode-chunks-over-https
Issue-Shape-Id: com.amazonaws.lambda#AWSGirApiService
Issue-Key: lambda.function-url-response-stream-mode-chunks-over-https|run#20|AssertionError|assert streamed["ttfb_s"] < _HANDLER_RUNTIME_S, (
Issue-Commit: 2dcf0c744e4b8ef434d64fc8d1d5fa47d35f0bc2

# lambda: a function URL in InvokeMode=RESPONSE_STREAM withholds every byte until the handler returns, so no chunk reaches the client while the handler runs

> _Note: this issue was identified against the code base at commit `2dcf0c744e4b8ef434d64fc8d1d5fa47d35f0bc2`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateFunctionUrlConfig

## Description
Cause 1 of 1: the function-URL data plane buffers a RESPONSE_STREAM response instead of forwarding each write as it happens.
AWS: a function URL whose InvokeMode is RESPONSE_STREAM streams the handler's response. A handler wrapped in awslambda.streamifyResponse that calls responseStream.write() four times with a 700 ms sleep between writes has its first bytes delivered to the client as soon as that first write happens — time-to-first-byte is far below the handler's own 2.1 s of work — and the inter-chunk gaps are observable at the client. The response is announced with Transfer-Encoding: chunked and no Content-Length. Switching the same URL to BUFFERED withholds every byte until the handler finishes and announces a Content-Length. Smithy (com-amazonaws-lambda-awsgirapiservice): CreateFunctionUrlConfig/UpdateFunctionUrlConfig InvokeMode enum values BUFFERED and RESPONSE_STREAM; the wire timing of the streamed body is recorded behavior only.
Emulator: the framing is right but the timing is not — the URL answers 200, reassembles to the handler's four chunks in order, sends no Content-Length and does use Transfer-Encoding: chunked, yet the first chunk arrives only after 2.119 s, i.e. at or after the handler's 2.1 s of accumulated sleeping. Every write is held until the handler returns and then flushed at once, so RESPONSE_STREAM is indistinguishable from BUFFERED on the wire except for the headers.
Why: streaming exists so a client can start consuming (and so a long-running handler can beat an idle timeout) before the handler finishes. A client that progressively parses the body, renders tokens as they arrive, or measures time-to-first-byte sees none of that here: it gets the whole body at the end, and a regression that silently disables streaming in a real deployment cannot be caught locally. The BUFFERED-vs-RESPONSE_STREAM differential the same check asserts afterwards is also unobservable.
Fix: the function-URL request path for an InvokeMode=RESPONSE_STREAM target — forward each chunk the handler writes to the HTTP response as it is produced (flush per write) rather than collecting the handler's output and emitting it once the invocation completes.
Related: open issues 20261128T120000Z-lambda-invokewithresponsestream-answers-its-whole-event-stream-at-once.md and 20261118T120000Z-lambda-cross-region-store-isolation-response-streaming-extensions-and-the-exec-wrapper.md describe the same whole-at-once behaviour on the InvokeWithResponseStream API surface; neither carries this check's replay key, and this one is the function-URL HTTPS front door, so it is filed here.
Traces: lambda.function-url-response-stream-mode-chunks-over-https

## Evidence
Setup: nodejs22.x function whose handler is awslambda.streamifyResponse writing 'chunk-0'..'chunk-3' with a 700 ms sleep between writes (2.1 s of handler work); CreateFunctionUrlConfig(AuthType='AWS_IAM', InvokeMode='RESPONSE_STREAM'); AddPermission for lambda:InvokeFunctionUrl; a warm SigV4-signed GET.
Passing assertions: status 200, body reassembles to ['chunk-0','chunk-1','chunk-2','chunk-3'], no Content-Length, Transfer-Encoding: chunked.
Failing assertion: AssertionError: the first chunk must arrive BEFORE the handler finishes its 2.1s of work; it took 2.119s, so the response was buffered. (The 2.119 s is this run's measurement; the requirement is time-to-first-byte strictly below the handler's own runtime, with an observable inter-chunk gap of at least half the handler's 700 ms sleep.)

## Steps to Reproduce
1. Create a nodejs22.x function whose handler is awslambda.streamifyResponse and writes four chunks with a 700 ms sleep between them, then ends the stream.
2. CreateFunctionUrlConfig(FunctionName=<fn>, AuthType='AWS_IAM', InvokeMode='RESPONSE_STREAM') and AddPermission(Action='lambda:InvokeFunctionUrl', Principal=<account>, FunctionUrlAuthType='AWS_IAM').
3. Send a SigV4-signed GET to the function URL and record the arrival time of the first body byte relative to the request.
4. Observe the first byte arriving only after the handler's full 2.1 s, with no gap between chunk arrivals, although the response is framed chunked with no Content-Length.
