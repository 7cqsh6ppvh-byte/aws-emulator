Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: polly.stream-closed-event-counts-the-characters-of-every-text-event
Issue-Shape-Id: com.amazonaws.polly#Parrot_v1
Issue-Key: polly.stream-closed-event-counts-the-characters-of-every-text-event|_stream#8|AwsCrtError|url.hostname, port, tls_connection_options=tls).result(30)
Issue-Commit: c03305746ae637ea1cf6fcc99b79c32bd9e5d08d

# Polly StartSpeechSynthesisStream cannot be opened by an HTTP/2 client: TLS/ALPN negotiation fails, so the StreamClosedEvent character accounting of a multi-TextEvent stream is unreachable

> _Note: this issue was identified against the code base at commit `c03305746ae637ea1cf6fcc99b79c32bd9e5d08d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StartSpeechSynthesisStream

## Description
1 cause.

Related open issue: 20261127T095437Z-polly-startspeechsynthesisstream-is-unreachable-the-tls-listener-fails.md describes the same transport symptom, but its Issue-Trace-Ids/Issue-Key set covers only polly.stream-idle-input-ends-with-an-inbound-event-timeout-error, polly.stream-malformed-ssml-text-event-rejected, polly.stream-synthesis-delivers-audio-events-in-the-requested-format and polly.stream-text-event-after-close-stream-event-rejected. It does NOT carry the replay key of the check filed here, so that check would be closed unrun; this issue binds it.

Cause 1 of 1: an HTTP/2 client that requires ALPN protocol "h2" cannot complete a TLS handshake with the emulator's data-plane listener, so POST /v1/synthesisStream is never reached and the stream's closing character accounting is never produced.
AWS: Smithy (services/service-com-amazonaws-polly-parrot-v1/smithy-model/com-amazonaws-polly-parrot-v1.json) binds StartSpeechSynthesisStream to POST /v1/synthesisStream with success code 200; input carries Engine/OutputFormat/VoiceId as required x-amzn-* headers plus the streaming ActionStream payload, output is the streaming union StartSpeechSynthesisStreamEventStream {AudioEvent, StreamClosedEvent, ValidationException, ServiceQuotaExceededException, ServiceFailureException, ThrottlingException}; StreamClosedEvent.RequestCharacters (integer, default 0) is documented as "The total number of characters synthesized during the streaming session". A bidirectional event stream is only transportable over HTTP/2, so AWS's TLS endpoint negotiates ALPN "h2" and then carries the SigV4 chain-signed inbound TextEvent/CloseStreamEvent frames and the outbound AudioEvent/StreamClosedEvent frames on that one stream, answering 200 with content-type application/vnd.amazon.eventstream. Recorded behavior for this check: three inbound TextEvents (two plain text, one SSML) followed by CloseStreamEvent yield AudioEvent frames and then exactly one StreamClosedEvent last, whose :content-type is application/json and whose body is {"RequestCharacters": N} where N is the sum of the FULL length of every plain-text TextEvent (joining whitespace included, unlike unary SynthesizeSpeech which bills the stripped text) plus the characters SynthesizeSpeech bills for the SSML event. No HTTP status or error code is part of this divergence: the connection never reaches HTTP.
Emulator: the handshake fails before any request bytes are sent. Replay raises awscrt.exceptions.AwsCrtError: AWS_IO_TLS_ERROR_NEGOTIATION_FAILURE: TLS (SSL) negotiation failed from crt_http.Http2ClientConnection.new(url.hostname, port, tls_connection_options=tls).result(30), where the TLS options set the server name to the endpoint host, trust the run's own CA file, and set the ALPN list to exactly ["h2"]. The check's earlier unary assertions passed (DescribeVoices lists generative en-US voice Ruth, and SynthesizeSpeech returned RequestCharacters equal to the stripped plain-text lengths), so only the HTTP/2 transport is at fault. Attribution: in the same run 59 polly checks plus the cloudformation checks reach the SAME endpoint over HTTPS through botocore with the SAME trust material and succeed, and awscrt itself imports and runs in the runner process — the only thing these stream checks do differently is insist on ALPN "h2". Hypothesis: the TLS listener advertises no ALPN protocol, or only http/1.1, so a client whose ALPN list is exactly ["h2"] gets a negotiation failure.
Why: a client gets a transport-level TLS failure instead of a stream, so none of the operation's modelled output is observable: no AudioEvent, no StreamClosedEvent, and in particular no RequestCharacters accounting. Billing/metering code that reads RequestCharacters off the closing event, and any client that distinguishes stream billing (full text, whitespace included) from unary SynthesizeSpeech billing (stripped text), cannot run at all against the emulator.
Fix: the emulator's TLS/HTTP-2 transport for the data-plane listener (not this operation's handler, which exists at services/service-com-amazonaws-polly-parrot-v1/src/ops/start_speech_synthesis_stream.rs): the listener must offer ALPN "h2" while keeping http/1.1 for SDK clients, and then serve the event-stream request/response over that connection. Once the handshake lands, the StreamClosedEvent emitted by that handler must carry RequestCharacters computed as the summed full length of each plain-text TextEvent plus the billed characters of each SSML TextEvent, and must be the last and only StreamClosedEvent of the stream, with :content-type application/json.
Traces: polly.stream-closed-event-counts-the-characters-of-every-text-event.

## Evidence
Behavioral suite replay against this checkout: 60/68 passed (88.2%), bootstrap_signal=false (the emulator is serving: 59/66 polly checks pass).

Failing check:
  [error] polly.stream-closed-event-counts-the-characters-of-every-text-event

Error tail as replayed:
  File "_base.py", line 401, in __get_result
    raise self._exception
  awscrt.exceptions.AwsCrtError: AWS_IO_TLS_ERROR_NEGOTIATION_FAILURE: TLS (SSL) negotiation failed

The failing call, from the check's _stream() helper:
  options = crt_io.TlsContextOptions()
  if isinstance(ctx.http_verify, str):
      options.override_default_trust_store_from_path(ca_filepath=ctx.http_verify)
  tls = crt_io.ClientTlsContext(options).new_connection_options()
  tls.set_server_name(url.hostname)
  tls.set_alpn_list(["h2"])
  conn = crt_http.Http2ClientConnection.new(url.hostname, port, tls_connection_options=tls).result(30)

Expected (recording): the connection is established; POST /v1/synthesisStream with headers host, content-type: application/vnd.amazon.eventstream, x-amz-content-sha256: STREAMING-AWS4-HMAC-SHA256-EVENTS and the x-amzn-Engine/x-amzn-VoiceId/x-amzn-OutputFormat parameters, SigV4 on the request plus a chained chunk signature per frame, returns HTTP 200 with content-type application/vnd.amazon.eventstream; the decoded frames are AudioEvent... then exactly one StreamClosedEvent last, whose :content-type is application/json and whose payload is {"RequestCharacters": <full length of every plain-text TextEvent summed, whitespace included, plus the characters SynthesizeSpeech bills for the SSML TextEvent>}.
Actual: no HTTP exchange at all — status is None, zero events decoded, the TLS handshake fails first.

In-check control that passed before the failure: DescribeVoices(Engine=generative, LanguageCode=en-US) lists Ruth, and SynthesizeSpeech(TextType=text) returned RequestCharacters equal to the stripped lengths of the two plain pieces — so the divergence is isolated to the HTTP/2 stream transport, and the character-accounting assertions of the stream remain unverified.

Run-level control: 59 polly checks and the cloudformation checks reach the same endpoint over HTTPS via botocore with the same ctx.http_verify CA material and pass (HTTP/1.1); awscrt is importable and usable in the runner process. This isolates the failure to ALPN "h2" negotiation on the emulator's listener rather than the client's TLS stack.

Model facts used: smithy_query(query="operation", operation="StartSpeechSynthesisStream") and smithy_query(query="shape", shape="StartSpeechSynthesisStreamEventStream,StreamClosedEvent,AudioEvent") on services/service-com-amazonaws-polly-parrot-v1/smithy-model/com-amazonaws-polly-parrot-v1.json.

## Steps to Reproduce
1. Boot the emulator from this checkout; note its HTTPS data-plane endpoint and the CA file the run trusts.
2. From Python with awscrt installed, build a TLS context whose trust store is that CA file, set the server name to the endpoint host, set the ALPN list to exactly ["h2"], and call awscrt.http.Http2ClientConnection.new(host, port, tls_connection_options=tls).result(30).
3. Observe AwsCrtError AWS_IO_TLS_ERROR_NEGOTIATION_FAILURE instead of an established connection. For contrast, a botocore client against the same endpoint with the same CA file succeeds over HTTP/1.1, isolating the failure to ALPN "h2".
4. Once the connection opens, POST /v1/synthesisStream with Engine=generative, VoiceId=Ruth, OutputFormat=pcm in x-amzn-* headers, SigV4 on the request plus a chained chunk signature per event-stream frame, and write three TextEvents — two plain-text pieces and one SSML piece — then a CloseStreamEvent, then the empty end frame.
5. Confirm HTTP 200 with content-type application/vnd.amazon.eventstream, AudioEvent frames followed by exactly one StreamClosedEvent last with :content-type application/json, and a payload of {"RequestCharacters": N} where N equals the summed FULL length of the two plain-text events (joining whitespace included) plus the RequestCharacters SynthesizeSpeech bills for the same SSML text.
6. Re-replay polly.stream-closed-event-counts-the-characters-of-every-text-event.
