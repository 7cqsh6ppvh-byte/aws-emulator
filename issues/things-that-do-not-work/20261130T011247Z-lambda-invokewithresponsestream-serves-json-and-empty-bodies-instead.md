Issue-Source: trace-sweep-divergence
Issue-Trace: invoke-stream-invocation-type-enum-is-case-sensitive
Issue-Step: task#4
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: invoke-stream-invocation-type-enum-is-case-sensitive invoke-stream-tenant-id-length-bounds-on-isolated-function
Issue-Shape-Id: com.amazonaws.lambda#AWSGirApiService
Issue-Key: lambda|InvokeWithResponseStream|2xx->4xx|$.__wire_eventstream__
Issue-Key: lambda|InvokeWithResponseStream|2xx->4xx|$headers.content-type
Issue-Key: lambda|InvokeWithResponseStream|2xx->4xx|$headers.x-amz-executed-version
Issue-Key: lambda|InvokeWithResponseStream|2xx->4xx|status
Issue-Key: lambda|InvokeWithResponseStream|2xx->2xx|$
Issue-Key: lambda|InvokeWithResponseStream|2xx->2xx|$headers.content-type
Issue-Key: lambda|InvokeWithResponseStream|2xx->2xx|status
Issue-Key: lambda|InvokeWithResponseStream|4xx->4xx|$.Type
Issue-Commit: d01638e93c68be10dc3ec1f04b29d7dbf3b6a10b

# lambda InvokeWithResponseStream serves JSON and empty bodies instead of an event stream (3 causes)

> _Note: this issue was identified against the code base at commit `d01638e93c68be10dc3ec1f04b29d7dbf3b6a10b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
InvokeWithResponseStream

## Description
Three clusters show InvokeWithResponseStream failing to produce an event-stream response at all for invocations AWS streams, and one shaping its error body differently from the rest of the Lambda surface. These are distinct from the separately-filed open issues 20261128T120000Z-lambda-invokewithresponsestream-answers-its-whole-event-stream-at-once.md and 20261128T180000Z-lambda-response-streaming-is-buffered-to-completion-and-re-framed.md, which are about WHEN the frames of an event stream are emitted; here no event stream is produced at all -- the response is a JSON error or an empty 204 -- so neither of those covers these clusters.

Cause 1 of 3: a valid streaming invocation is refused 400 instead of streaming.
AWS: 200 with Content-Type 'application/vnd.amazon.eventstream', the x-amz-executed-version header set to the resolved version ('$LATEST' for an unqualified call), and a frame sequence of PayloadChunk events followed by an InvokeComplete event.
Emulator: 400 with Content-Type 'application/json', no x-amz-executed-version header and no event stream at all.
Why: a client using the response-streaming API against a valid function and a legal invocationType cannot invoke it; the entire streaming path is unavailable for this case.
Fix: the InvokeWithResponseStream handler's invocation-type handling and its event-stream response path -- the accepted invocation must be executed and framed, with the executed-version header set.
Traces: invoke-stream-invocation-type-enum-is-case-sensitive#task#4.

Cause 2 of 3: a streaming invocation answers 204 with an empty body instead of a 200 event stream.
AWS: 200 with Content-Type 'application/vnd.amazon.eventstream' and the PayloadChunk -> InvokeComplete frame sequence.
Emulator: 204 with an entirely empty body and no Content-Type at all.
Why: a client waiting on the event stream receives nothing to deserialize and no indication the invocation produced a payload -- a silent empty success instead of the function's streamed output.
Fix: as cause 1 -- the InvokeWithResponseStream response path must emit the eventstream content type and frames rather than a no-content status.
Traces: invoke-stream-invocation-type-enum-is-case-sensitive#task#6.

Cause 3 of 3: the InvokeWithResponseStream error body carries a $.Type member AWS does not send for this refusal.
AWS: the recorded 400 for this case carries no $.Type member (recorded behavior only -- other Lambda refusals do carry "Type": "User", but this one does not).
Emulator: adds "Type": "User" to the body.
Why: a client that deserializes the refusal into a strict error shape, or that treats the presence of Type as a signal about the error's classification, sees a member AWS did not send on this path.
Fix: the InvokeWithResponseStream error serializer -- emit the member set AWS emits for this refusal rather than the generic Lambda error envelope.
Traces: invoke-stream-tenant-id-length-bounds-on-isolated-function#task#7.

## Evidence
Cause 1 (invoke-stream-invocation-type-enum-is-case-sensitive#task#4, InvokeWithResponseStream): status expected 200, got 400; $.__wire_eventstream__ missing (expected [{'type': 'PayloadChunk', 'keys': ['got_2_fields']}, {'type': 'InvokeComplete', 'keys': []}], got None); $headers.content-type expected 'application/vnd.amazon.eventstream', got 'application/json'; $headers.x-amz-executed-version missing (expected '$LATEST').

Cause 2 (#task#6, InvokeWithResponseStream): status expected 200, got 204; $ empty_body (expected {'__wire_eventstream__': [{'type': 'PayloadChunk', ...}, {'type': 'InvokeComplete', 'keys': []}]}, got {}); $headers.content-type missing (expected 'application/vnd.amazon.eventstream').

Cause 3 (invoke-stream-tenant-id-length-bounds-on-isolated-function#task#7, InvokeWithResponseStream): status 400==400; $.Type type_mismatch (expected None, got 'User').

## Steps to Reproduce
1. git_clone, then replay_wire_corpus.
2. Causes 1-2: replay fixture invoke-stream-invocation-type-enum-is-case-sensitive. Step task#4 issues a valid InvokeWithResponseStream and gets 400 application/json instead of 200 application/vnd.amazon.eventstream with PayloadChunk + InvokeComplete frames; step task#6 issues another and gets an empty 204 with no Content-Type.
3. Cause 3: replay fixture invoke-stream-tenant-id-length-bounds-on-isolated-function, step task#7 -- InvokeWithResponseStream refused with 400; inspect the body for the extra "Type": "User" member.
