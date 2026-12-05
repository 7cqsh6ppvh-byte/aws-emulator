Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: bedrock-runtime.bidirectional-stream-first-event-not-session-start-rejected bedrock-runtime.bidirectional-stream-input-gap-past-55-seconds-ends-with-validation-exception bedrock-runtime.bidirectional-stream-model-without-bidirectional-support-rejected bedrock-runtime.bidirectional-stream-prompt-start-before-session-start-rejected bedrock-runtime.bidirectional-stream-text-input-before-its-content-start-rejected bedrock-runtime.bidirectional-stream-text-input-for-an-unopened-content-rejected-in-stream bedrock-runtime.bidirectional-stream-text-turn-delivers-chunk-events bedrock-runtime.bidirectional-stream-unserved-model-rejected-before-stream-opens
Issue-Shape-Id: com.amazonaws.bedrockruntime#AmazonBedrockFrontendService
Issue-Key: bedrock-runtime.bidirectional-stream-first-event-not-session-start-rejected|run#9|AssertionError|assert meta["error"] is None, f"the out-of-order stream did not end cleanly: {meta!r}"
Issue-Key: bedrock-runtime.bidirectional-stream-input-gap-past-55-seconds-ends-with-validation-exception|open#5|AwsCrtError|).result(20)
Issue-Key: bedrock-runtime.bidirectional-stream-model-without-bidirectional-support-rejected|run#9|AssertionError|assert meta["error"] is None, f"the refused stream did not end cleanly: {meta!r}"
Issue-Key: bedrock-runtime.bidirectional-stream-prompt-start-before-session-start-rejected|__init__#4|AwsCrtError|).result(30)
Issue-Key: bedrock-runtime.bidirectional-stream-text-input-before-its-content-start-rejected|__init__#4|AwsCrtError|).result(30)
Issue-Key: bedrock-runtime.bidirectional-stream-text-input-for-an-unopened-content-rejected-in-stream|run#3|AssertionError|assert unary == (400, "ValidationException",
Issue-Key: bedrock-runtime.bidirectional-stream-text-turn-delivers-chunk-events|__init__#2|AwsCrtError|).result(30)
Issue-Key: bedrock-runtime.bidirectional-stream-unserved-model-rejected-before-stream-opens|_open_session#1|AwsCrtError|).result(_WAIT_S)
Issue-Commit: 61d970a3dc8fb96dc127442933c4e7c2aea127e0

# bedrock-runtime InvokeModelWithBidirectionalStream is unreachable and its model-support refusal is reworded: 2 net-new causes

> _Note: this issue was identified against the code base at commit `61d970a3dc8fb96dc127442933c4e7c2aea127e0`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
InvokeModelWithBidirectionalStream

## Description
Two net-new root causes, both in the bedrock-runtime data plane. Neither is marked ALREADY FILED nor OWNED by an open issue in this replay.

Cause 1 of 2: the emulator's announced bedrock-runtime HTTPS endpoint never negotiates `h2` in ALPN, so InvokeModelWithBidirectionalStream — an operation that exists only as an HTTP/2 duplex event stream — cannot be opened by any client, and none of its in-stream behaviour can be exercised. Failing checks: bedrock-runtime.bidirectional-stream-first-event-not-session-start-rejected, bedrock-runtime.bidirectional-stream-input-gap-past-55-seconds-ends-with-validation-exception, bedrock-runtime.bidirectional-stream-model-without-bidirectional-support-rejected, bedrock-runtime.bidirectional-stream-prompt-start-before-session-start-rejected, bedrock-runtime.bidirectional-stream-text-input-before-its-content-start-rejected, bedrock-runtime.bidirectional-stream-text-turn-delivers-chunk-events, bedrock-runtime.bidirectional-stream-unserved-model-rejected-before-stream-opens.

AWS: Smithy (com.amazonaws.bedrockruntime#AmazonBedrockFrontendService) models InvokeModelWithBidirectionalStream as `POST /model/{modelId}/invoke-with-bidirectional-stream` with input member `body` targeting InvokeModelWithBidirectionalStreamInput (@required, @httpPayload, @streaming) AND output member `body` targeting InvokeModelWithBidirectionalStreamOutput (@required, @httpPayload, @streaming) — a bidirectional `application/vnd.amazon.eventstream` exchange on a single request, which requires HTTP/2; its modeled client errors include ValidationException (httpError 400) and ModelStreamErrorException (424). The transport is wire identity rather than a modeled trait, so the rest is recorded behavior only: the real bedrock-runtime endpoint advertises `h2` in the TLS ALPN extension, the SigV4-signed (chained per-event signature) request is answered `:status 200`, and both the generated turn and every refusal arrive as event-stream frames on that open 200 stream — a refusal as a frame with `:message-type: exception`, `:exception-type: validationException` and a JSON body `{"message": <text>}`, after which no further frames follow and the service closes its half of the stream. The refusal texts the recordings assert are AWS's fixed sentences, with only the named entities taken from the request: `The first event must be a SessionStart event.` for a stream whose first event is not sessionStart; `Timed out waiting for audio bytes or interactive content. Please ensure gaps between audio bytes and interactive content are less than <limit> seconds.` for an idle input gap (fixed text as quoted, `<limit>` the service's idle limit); and `Error(s):\nError 1 : No open content found for content name: <contentName>` for text sent into a content block that was never opened, where `<contentName>` is the contentName from the request event — these two carry AWS's `RequestId=<session id> : ` prefix, whose session id is a per-run value and not part of the requirement.

Emulator: the TLS handshake to the endpoint the emulator itself announces for bedrock-runtime is aborted during ALPN, so no HTTP/2 session is ever established and `:status` is never observed. With node:http2 (which offers only `h2`) the server sends a fatal alert: `stream: The pending stream has been canceled (caused by: ...:error:0A000460:SSL routines:ssl3_read_bytes:tlsv1 alert no application protocol:ssl/record/rec_layer_s3.c:918:SSL alert number 120)` — alert 120, no_application_protocol — leaving meta `{'status': None, 'headers': {}, ...}`. With the awscrt HTTP/2 client the same endpoint yields `awscrt.exceptions.AwsCrtError: AWS_IO_TLS_ERROR_NEGOTIATION_FAILURE: TLS (SSL) negotiation failed`. Zero response bytes arrive, so not one of the seven scenarios (session ordering, prompt ordering, content ordering, idle timeout, unserved-model pre-stream refusal, non-bidirectional-model refusal, text-turn chunk/usage events) can be graded. The host:port in those messages is a per-run value and is not part of the requirement; it is the origin the emulator announced, so the refusal is the emulator's and not the runner's network. HTTP/1.1 calls to that same endpoint (Converse/InvokeModel through the SDK) succeed in the very same checks.

Why: a client relying on AWS's behaviour cannot use the speech-to-speech / duplex data plane at all, and the failure arrives as a TLS handshake error — which SDKs classify as a retryable connectivity fault — rather than as an unimplemented feature or a modeled 400. Clients retry forever instead of surfacing a permanent error, and no in-stream validation contract (event ordering, idle limits, usage accounting) can be developed against the emulator.

Fix: the HTTPS front door's TLS configuration for the bedrock-runtime listener (advertise `h2` alongside `http/1.1` in the ALPN list and serve HTTP/2), plus the InvokeModelWithBidirectionalStream handler and its event-stream serializer so the duplex exchange can be framed. Open issue 20261118T165638Z-bedrock-runtime-the-https-front-door-refuses-h2.md reports the same ALPN gap but carries only the two ConverseStream checks as replay keys; closing it would leave all seven bidirectional-stream checks unrun, and the bidirectional handler itself is additional work beyond ALPN.

Cause 2 of 2: a unary InvokeModel naming a model that is served only on the bidirectional stream is refused with Converse's wording instead of InvokeModel's. Failing check: bedrock-runtime.bidirectional-stream-text-input-for-an-unopened-content-rejected-in-stream.

AWS: Smithy models InvokeModel as `POST /model/{modelId}/invoke` with ValidationException among its errors (httpError 400). Recorded behavior: InvokeModel with modelId of a speech-to-speech bidirectional-only model is refused HTTP 400, error code `ValidationException`, message `The provided model ID is not supported. Try again with valid model ID.` — the whole sentence is fixed text, there are no variable parts. That wording is distinct from the Converse-family refusal for the same model, which is `This action doesn't support the model that you provided. Try again with a supported text or chat model.` (asserted and PASSING against this emulator inside bedrock-runtime.bidirectional-stream-first-event-not-session-start-rejected), so the two operations word the refusal differently.

Emulator: InvokeModel answers 400 / `ValidationException` / `This action doesn't support the model that you provided. Try again with a supported text or chat model.` — i.e. the Converse message is reused for InvokeModel. Status and code are right; only the message text diverges.

Why: clients and tests that branch on the refusal text (or surface it to users) cannot distinguish "this model id is not supported by InvokeModel" from the Converse-specific "not a text or chat model" guidance, and message assertions written against AWS fail against the emulator.

Fix: the InvokeModel handler's model-support validation / its ValidationException message table in the bedrock-runtime service — give InvokeModel its own refusal sentence rather than sharing Converse's.

Traces: the seven bidirectional-stream checks listed in Cause 1 (each failing at the transport, with status None and no frames) and bedrock-runtime.bidirectional-stream-text-input-for-an-unopened-content-rejected-in-stream for Cause 2 (which fails at its unary assertion, check line 248, before reaching the stream; once Cause 2 is fixed it will additionally need Cause 1).

## Evidence
From the replayed behavioral suite (simparity-behavioral-aws-v1): 118/183 passed overall; bedrock-runtime 62/113 (55%), 51 failed, of which only the eight checks below are marked neither ALREADY FILED nor OWNED by an open issue.

Cause 1 — ALPN/h2 never negotiated on the emulator's announced bedrock-runtime endpoint:

[mismatch] bedrock-runtime.bidirectional-stream-first-event-not-session-start-rejected
  File "check_...first_event_not_session_start_rejected.py", line 138, in run
    assert meta["error"] is None, f"the out-of-order stream did not end cleanly: {meta!r}"
  AssertionError: {'status': None, 'headers': {}, 'error': 'stream: The pending stream has been canceled (caused by: ...:error:0A000460:SSL routines:ssl3_read_bytes:tlsv1 alert no application protocol:ssl/record/rec_layer_s3.c:918:SSL alert number 120)'}

[mismatch] bedrock-runtime.bidirectional-stream-model-without-bidirectional-support-rejected
  File "check_...model_without_bidirectional_support_rejected.py", line 115, in run
    assert meta["error"] is None, f"the refused stream did not end cleanly: {meta!r}"
  AssertionError: {'status': None, 'headers': {}, 'error': 'stream: The pending stream has been canceled (caused by: ...tlsv1 alert no application protocol...SSL alert number 120)'}

[error] bedrock-runtime.bidirectional-stream-input-gap-past-55-seconds-ends-with-validation-exception
[error] bedrock-runtime.bidirectional-stream-prompt-start-before-session-start-rejected
[error] bedrock-runtime.bidirectional-stream-text-input-before-its-content-start-rejected
[error] bedrock-runtime.bidirectional-stream-text-turn-delivers-chunk-events
[error] bedrock-runtime.bidirectional-stream-unserved-model-rejected-before-stream-opens
  all five: awscrt.exceptions.AwsCrtError: AWS_IO_TLS_ERROR_NEGOTIATION_FAILURE: TLS (SSL) negotiation failed

Observed (all seven): the server aborts the TLS handshake at ALPN (node:http2 receives fatal alert 120 no_application_protocol; awscrt reports negotiation failure). No HTTP/2 session, no `:status`, zero response bytes, so no event-stream frame is ever graded. The endpoint used is the one the emulator announces (ctx.service_url / client endpoint_url), and HTTP/1.1 SDK calls to it in the same checks succeed. `require_tools("node")` passed, so this is not a missing-runner-tool skip.

Expected (all seven): ALPN selects `h2`; `POST /model/{modelId}/invoke-with-bidirectional-stream` with chained SigV4 event signatures is answered `:status 200` with `content-type: application/vnd.amazon.eventstream`; a well-ordered session (sessionStart, promptStart, contentStart, textInput/audioInput, contentEnd, promptEnd, sessionEnd) yields chunk `event` frames including usageEvent frames whose promptName is the request's promptName and whose totalTokens are non-decreasing; a malformed session instead yields exactly one frame with `:message-type: exception`, `:exception-type: validationException` and body {"message": <AWS's fixed sentence>} and no frames after it — `The first event must be a SessionStart event.`; `Timed out waiting for audio bytes or interactive content. Please ensure gaps between audio bytes and interactive content are less than <limit> seconds.`; `Error(s):\nError 1 : No open content found for content name: <contentName from the request>`.

Cause 2 — InvokeModel refusal wording for a bidirectional-only model:

[mismatch] bedrock-runtime.bidirectional-stream-text-input-for-an-unopened-content-rejected-in-stream
  File "check_...text_input_for_an_unopened_content_rejected_in_stream.py", line 248, in run
    assert unary == (400, "ValidationException",
                     "The provided model ID is not supported. Try again with valid model ID.")
  AssertionError: InvokeModel on the bidirectional-only model answered (400, 'ValidationException', "This action doesn't support the model that you provided. Try again with a supported text or chat model.")

Observed: 400 / ValidationException / "This action doesn't support the model that you provided. Try again with a supported text or chat model." (the Converse wording).
Expected: 400 / ValidationException / "The provided model ID is not supported. Try again with valid model ID." — entire sentence is fixed text.
Corroboration that the two operations differ: in bedrock-runtime.bidirectional-stream-first-event-not-session-start-rejected the emulator's Converse refusal for the same model already matched AWS's Converse sentence, and that assertion passed.

## Steps to Reproduce
1. Point an HTTP/2-only client at the endpoint the emulator announces for bedrock-runtime, e.g. `node -e 'require("node:http2").connect(ORIGIN)'`, or an awscrt HTTP/2 client stream. Expect ALPN to select `h2`; observe instead the server's fatal no_application_protocol alert (SSL alert number 120) / AWS_IO_TLS_ERROR_NEGOTIATION_FAILURE and no session.
2. With h2 available, open `POST /model/amazon.nova-2-sonic-v1%3A0/invoke-with-bidirectional-stream` with `content-type: application/vnd.amazon.eventstream`, `x-amz-content-sha256: STREAMING-AWS4-HMAC-SHA256-EVENTS`, SigV4 on the opening request and a chained AWS4-HMAC-SHA256-PAYLOAD signature per event frame. Send a well-ordered session (sessionStart, promptStart, contentStart TEXT, textInput, contentEnd, contentStart AUDIO, audioInput, contentEnd, promptEnd, sessionEnd). Expect `:status 200` and chunk `event` frames including usageEvent frames naming the request's promptName.
3. Repeat with a stream whose FIRST event is promptStart. Expect `:status 200` followed by exactly one frame with `:message-type: exception`, `:exception-type: validationException`, body {"message": "The first event must be a SessionStart event."}, and nothing after it.
4. Repeat with a textInput naming a contentName for which no contentStart was sent. Expect the same 200-plus-validationException shape with message `RequestId=<session id> : Error(s):\nError 1 : No open content found for content name: <that contentName>`.
5. Open a session and then stop sending audio for longer than the service's idle limit. Expect the validationException frame with message `Timed out waiting for audio bytes or interactive content. Please ensure gaps between audio bytes and interactive content are less than <limit> seconds.` and no events after it.
6. Call unary `InvokeModel` with modelId `amazon.nova-2-sonic-v1:0`, contentType/accept `application/json` and body `{"messages":[{"role":"user","content":[{"text":"Hello."}]}]}`. Expect HTTP 400, code ValidationException, message `The provided model ID is not supported. Try again with valid model ID.`; observe the Converse sentence `This action doesn't support the model that you provided. Try again with a supported text or chat model.` instead.
7. Re-replay the eight checks listed in trace_ids to confirm.
