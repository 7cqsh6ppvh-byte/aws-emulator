Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: lambda.deep-lambda-runtime-truth-oversize-request-rejected-before-handler-oversize-response-after
Issue-Shape-Id: com.amazonaws.lambda#AWSGirApiService
Issue-Key: lambda.deep-lambda-runtime-truth-oversize-request-rejected-before-handler-oversize-response-after|run#18|AssertionError|assert message == expected, (
Issue-Commit: e854819b6d61ecfd629981ebacc420a88c022af7

# lambda Invoke: the oversize-request 413 now always carries the invocation-type payload sentence, so the request-size ceiling refusal no longer uses AWS's per-operation sentence

> _Note: this issue was identified against the code base at commit `e854819b6d61ecfd629981ebacc420a88c022af7`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
Invoke

## Description
REOPENS 20261114T003845Z-lambda-6-net-new-causes-alias-weight-and.md: its fix left the call refused.

That resolved issue's oversize-Invoke cause, and the open issue 20261204T011732Z-lambda-invoke-the-oversize-payload-413-is-served.md that re-opened it in the opposite direction, have between them swung the Invoke 413 message from one global template to the other global template. The seven checks named in 20261204T011732Z now pass; the one check that records the OTHER recorded sentence now fails. This is not a new defect, it is that same cause still unresolved: the message is selected globally for the whole oversize-Invoke path instead of per refusal path. 20261204T011732Z does NOT cover this check — it carries none of this check's replay key, and its own "Cross-check before submitting" section names this very check as one that must keep passing, so closing that issue without this one leaves the flip in place.

One cause. Cause 1 of 1: the 413 refused for an Invoke request that exceeds the operation's request-size ceiling is served with the invocation-type payload-cap sentence instead of AWS's per-operation request-size sentence.

AWS:      Smithy (com.amazonaws.lambda#AWSGirApiService): Invoke is POST /2015-03-31/functions/{FunctionName}/invocations, InvocationType bound to header X-Amz-Invocation-Type, Payload the @httpPayload blob. Invoke models TWO distinct 413 client errors — RequestTooLargeException ("The request payload exceeded the Invoke request body JSON input quota", httpError 413, members {Type, message}) and SerializedRequestEntityTooLargeException ("The request payload exceeded the maximum allowed size for serialized request entities", httpError 413). The wire error code on this path is RequestEntityTooLargeException. The message TEXT is recorded behavior only, and the recordings show TWO different sentences on the same code, one per refusal path:
  (a) the per-operation request-size ceiling: fixed text "Request must be smaller than " + " bytes for the " + " operation"; variable slots are the ceiling in bytes and the operation name (here 6291456 and InvokeFunction — both service-side constants for this path, neither taken from the request).
  (b) the invocation type's payload cap: fixed text " byte payload is too large for the " + " invocation type (limit " + " bytes)"; variable slots are the request's own payload length, the request's InvocationType, and that type's cap.
This check records sentence (a) for a RequestResponse Invoke whose body overshoots the ceiling by a margin (this replay: a 6357067-byte body, ~64 KiB over the 6291456 ceiling, InvocationType left at its default). The checks in 20261204T011732Z record sentence (b) for a body a single byte over the cap. The byte counts here fill the templates; they are not themselves the requirement.
Emulator: status 413 and error code RequestEntityTooLargeException are both correct, but the message is sentence (b) in every case: for the 6357067-byte RequestResponse request it answers '6357067 byte payload is too large for the RequestResponse invocation type (limit 6291456 bytes)' where AWS answers 'Request must be smaller than 6291456 bytes for the InvokeFunction operation'. Before the previous fix it was sentence (a) in every case. One template has simply replaced the other; neither state serves both.
Why:      A client cannot tell which ceiling refused it. Sentence (a) says the request as a whole is past the operation's request-size ceiling (the remedy is to move the payload to S3 or split the request); sentence (b) says this invocation type's payload cap was hit (the remedy may be to switch invocation type). Serving (b) for an (a) refusal tells the caller to change invocation type when no invocation type would have been accepted. Any consumer that surfaces or matches AWS's refusal text, and any SDK integration test pinned to it, does not match.
Fix:      The Invoke handler's payload/request-size checks and their 413 message construction in the lambda service. The message must be keyed to WHICH check refused — the per-operation request-size ceiling path emits sentence (a) from the ceiling and the operation name; the invocation-type payload-cap path emits sentence (b) from the request's payload length, its InvocationType and that type's cap — rather than one sentence being chosen for the whole path. Hypothesis (neither the model nor a recording states it): the two sentences correspond to the two modeled 413 errors above (SerializedRequestEntityTooLargeException vs RequestTooLargeException), so the discriminator is which ceiling the request tripped, not how far over it was.
Traces:   lambda.deep-lambda-runtime-truth-oversize-request-rejected-before-handler-oversize-response-after. Re-replay it together with the seven ids in 20261204T011732Z: a correct fix makes all eight pass at once, and any fix that makes only one set pass has merely swung the global choice again.

## Evidence
Failing check: [mismatch] lambda.deep-lambda-runtime-truth-oversize-request-rejected-before-handler-oversize-response-after

Replay output:
  AssertionError: a 6357067-byte synchronous request: expected message 'Request must be smaller than 6291456 bytes for the InvokeFunction operation', got '6357067 byte payload is too large for the RequestResponse invocation type (limit 6291456 bytes)'

Status and error code agree (HTTP 413, RequestEntityTooLargeException); only the message diverges.

Expected message, fixed text vs slots: "Request must be smaller than <ceiling> bytes for the <operation> operation" — fixed text is "Request must be smaller than ", " bytes for the " and " operation"; <ceiling> is the service-side request-size ceiling for this path and <operation> is the operation name. In this replay those slots are 6291456 and InvokeFunction; neither is taken from the request.

Actual message, fixed text vs slots: "<size> byte payload is too large for the <InvocationType> invocation type (limit <limit> bytes)" — in this replay <size>=6357067 (the request's own body length), <InvocationType>=RequestResponse, <limit>=6291456. This is the sentence AWS uses for the invocation-type payload cap, not for the per-operation request-size ceiling.

The request that produced it: a RequestResponse (default) Invoke whose JSON body was built as the 6291456-byte ceiling plus 64 KiB of padding, i.e. 6357067 bytes — a margin over the ceiling rather than a single byte over it.

The companion open issue 20261204T011732Z-lambda-invoke-the-oversize-payload-413-is-served.md records the opposite seven failures (payloads one byte over the cap, expecting the invocation-type sentence, getting the per-operation sentence). Those seven now pass. Exactly one of the two recorded sentences is served at a time.

## Steps to Reproduce
1. Create any Lambda function that returns immediately (python3.12, trivial handler).
2. Invoke it with the default InvocationType (RequestResponse) and a body comfortably over the 6291456-byte request-size ceiling — e.g. a JSON document padded to 6291456 + 65536 bytes.
3. Read the 413 response body's message. The emulator answers '6357067 byte payload is too large for the RequestResponse invocation type (limit 6291456 bytes)'; AWS answers 'Request must be smaller than 6291456 bytes for the InvokeFunction operation'. The status (413) and error code (RequestEntityTooLargeException) already match.
4. Invoke it again with a RequestResponse body exactly one byte over the cap (6291457 bytes). AWS answers the invocation-type sentence here. Both step 3 and step 4 must get their own sentence from the same build.
5. Re-replay lambda.deep-lambda-runtime-truth-oversize-request-rejected-before-handler-oversize-response-after together with the seven check ids listed in 20261204T011732Z-lambda-invoke-the-oversize-payload-413-is-served.md and confirm all eight pass.
