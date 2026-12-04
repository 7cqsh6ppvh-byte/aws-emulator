Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: lambda.async-invoke-payload-past-one-mb-rejected lambda.async-payload-limit lambda.deep-lambda-runtime-truth-async-payload-band-delivered-intact-over-1mb-rejected lambda.invoke-payload-too-large lambda.sync-invoke-payload-past-six-mb-rejected lambda.sync-invoke-request-at-six-mib-delivered-one-byte-over-rejected lambda.sync-request-at-the-6mb-limit-reaches-the-handler-intact-one-byte-over-rejected
Issue-Shape-Id: com.amazonaws.lambda#AWSGirApiService
Issue-Key: lambda.async-invoke-payload-past-one-mb-rejected|run#15|AssertionError|assert got == expected, f"a {_LIMIT + 1}-byte event was answered {got!r}, expected {expected!r}"
Issue-Key: lambda.async-payload-limit|run#11|AssertionError|assert code_msg == f"{len(big_payload)} byte payload is too large for the Event invocation type (limit 1048576 bytes)", (
Issue-Key: lambda.deep-lambda-runtime-truth-async-payload-band-delivered-intact-over-1mb-rejected|run#19|AssertionError|assert message == expected, (
Issue-Key: lambda.invoke-payload-too-large|run#11|AssertionError|assert message == expected_message, f"expected the message {expected_message!r}, got {message!r}"
Issue-Key: lambda.sync-invoke-payload-past-six-mb-rejected|run#18|AssertionError|assert got == expected, f"a {_LIMIT + 1}-byte payload was answered {got!r}, expected {expected!r}"
Issue-Key: lambda.sync-invoke-request-at-six-mib-delivered-one-byte-over-rejected|run#18|AssertionError|assert got == ("RequestEntityTooLargeException",
Issue-Key: lambda.sync-request-at-the-6mb-limit-reaches-the-handler-intact-one-byte-over-rejected|run#14|AssertionError|assert message == want, f"refusal message {message!r}, expected {want!r}"
Issue-Commit: e736a2c9b2bb0fd41fe4d92f2626f963b7a54749

# lambda Invoke: the oversize-payload 413 is served with the generic request-size sentence instead of AWS's invocation-type payload-limit message (7 checks)

> _Note: this issue was identified against the code base at commit `e736a2c9b2bb0fd41fe4d92f2626f963b7a54749`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
Invoke

## Description
REOPENS 20261114T003845Z-lambda-6-net-new-causes-alias-weight-and.md: its fix left the call refused.

That resolved issue's Cause 3 asserted the opposite direction of this same refusal (it asked for the generic sentence and called the invocation-type sentence the emulator's own wording). After its fix, seven behavioral checks of the oversize-Invoke path now diverge in the message, so the refusal is still wrong — this is not a new defect, it is that cause re-opened in the opposite direction, and it must be closed without re-breaking the one check that pinned the generic sentence (see the cross-check note below).

One cause. 1 of 1: the 413 refusal message for an Invoke whose payload exceeds the invocation type's cap is a generic per-operation request-size sentence rather than AWS's invocation-type template.

AWS:      Smithy (com.amazonaws.lambda#AWSGirApiService): Invoke POST /2015-03-31/functions/{FunctionName}/invocations, InvocationType bound to header X-Amz-Invocation-Type, Payload the @httpPayload blob; Invoke models TWO distinct 413 client errors — RequestTooLargeException ("The request payload exceeded the Invoke request body JSON input quota") and SerializedRequestEntityTooLargeException ("The request payload exceeded the maximum allowed size for serialized request entities"), both httpError 413, both with members {Type, message}. The wire error code both AWS and the emulator return on this path is RequestEntityTooLargeException. The message TEXT is recorded behavior only; the recordings show AWS naming the submitted size, the invocation type that imposed the cap, and the cap: "<payload size in bytes> byte payload is too large for the <InvocationType> invocation type (limit <limit> bytes)". Fixed text: " byte payload is too large for the ", " invocation type (limit ", " bytes)". Variable slots, filled from the request and the service's own limits: the request's actual payload size in bytes, the request's InvocationType (Event or RequestResponse), and that type's cap (1048576 for Event, 6291456 for RequestResponse). The numbers in the evidence below fill the template; they are not themselves the requirement.
Emulator: same status 413 and same error code RequestEntityTooLargeException, but the message is always "Request must be smaller than <limit> bytes for the InvokeFunction operation" — it names the operation and the cap but neither the submitted size nor the invocation type that imposed it, for both the Event cap and the RequestResponse cap.
Why:      A client cannot tell from the refusal which invocation type's cap was hit nor how far over the request was, which is the only information that says whether to switch invocation type, split the payload or move it to S3. Any consumer that surfaces or matches AWS's sentence (the usual way to distinguish a payload-quota refusal from another 413) does not match, and an SDK integration test pinned to AWS's text fails.
Fix:      The Invoke handler's payload-size check and its 413 message construction in the lambda service — the message must be built from the invocation type and the submitted size rather than from the shared per-operation request-size message. Hypothesis (neither the model nor a recording states it): the two recorded sentences belong to the two different modeled 413 errors above, so the message should be keyed to which check refused (the serialized-entity/invocation-type cap vs the request-body quota) instead of one sentence replacing the other globally — a global replacement is what flipped these seven checks.
Cross-check before submitting: the check lambda.deep-lambda-runtime-truth-oversize-request-rejected-before-handler-oversize-response-after currently PASSES with the generic sentence (it is the check 20261114T003845Z was grounded in). It must still pass after this fix, so re-replay it alongside the seven ids in trace_ids; if it then fails, the message is still being chosen globally rather than per refusal path.
Related, does not cover this: the open wire issue 20261203T223416Z-lambda-refusal-messages-diverge-from-aws-per-member.md describes the same template as its Cause 4, but only for the Event invocation type and only via the wire fixture lam-invoke-event-payload-too-large#task#7; it carries none of the behavioral check ids below and nothing for the RequestResponse cap.
Traces:   all seven check ids in trace_ids.

## Evidence
All seven checks answer HTTP 413 with error code RequestEntityTooLargeException and diverge only in the message.

Event (asynchronous) cap, 1048576 bytes:
- lambda.async-invoke-payload-past-one-mb-rejected: "a 1048577-byte event was answered ('RequestEntityTooLargeException', 'Request must be smaller than 1048576 bytes for the InvokeFunction operation'), expected ('RequestEntityTooLargeException', '1048577 byte payload is too large for the Event invocation type (limit 1048576 bytes)')".
- lambda.async-payload-limit: "expected the exact 'RequestEntityTooLargeException' message, got 'Request must be smaller than 1048576 bytes for the InvokeFunction operation'".
- lambda.deep-lambda-runtime-truth-async-payload-band-delivered-intact-over-1mb-rejected: "a 1064988-byte Event invoke: expected message '1064988 byte payload is too large for the Event invocation type (limit 1048576 bytes)', got 'Request must be smaller than 1048576 bytes for the InvokeFunction operation'".

RequestResponse (synchronous) cap, 6291456 bytes:
- lambda.invoke-payload-too-large: "expected the message '6291457 byte payload is too large for the RequestResponse invocation type (limit 6291456 bytes)', got 'Request must be smaller than 6291456 bytes for the InvokeFunction operation'".
- lambda.sync-invoke-payload-past-six-mb-rejected: "a 6291457-byte payload was answered ('RequestEntityTooLargeException', 'Request must be smaller than 6291456 bytes for the InvokeFunction operation'), expected ('RequestEntityTooLargeException', '6291457 byte payload is too large for the RequestResponse invocation type (limit 6291456 bytes)')".
- lambda.sync-invoke-request-at-six-mib-delivered-one-byte-over-rejected: "a 6291457-byte RequestResponse payload answered ('RequestEntityTooLargeException', 'Request must be smaller than 6291456 bytes for the InvokeFunction operation')".
- lambda.sync-request-at-the-6mb-limit-reaches-the-handler-intact-one-byte-over-rejected: "refusal message 'Request must be smaller than 6291456 bytes for the InvokeFunction operation', expected '6291457 byte payload is too large for the RequestResponse invocation type (limit 6291456 bytes)'".

Fixed text vs slots: "<size> byte payload is too large for the <InvocationType> invocation type (limit <limit> bytes)" — size is the request's actual payload length, InvocationType is the request's own X-Amz-Invocation-Type value, limit is that type's cap. 1048577/1064988/6291457 and the two caps are this replay's values filling the template.

## Steps to Reproduce
1. Create any function that returns immediately.
2. Invoke it with InvocationType=Event and a payload exactly one byte over 1048576. Read the 413 body's message: it is the generic "Request must be smaller than 1048576 bytes for the InvokeFunction operation" instead of "1048577 byte payload is too large for the Event invocation type (limit 1048576 bytes)".
3. Invoke it with InvocationType=RequestResponse and a payload exactly one byte over 6291456. Read the 413 body's message: the generic sentence again instead of "6291457 byte payload is too large for the RequestResponse invocation type (limit 6291456 bytes)".
4. Confirm the invocation type and the submitted size are both rendered from the request, by repeating step 3 with a payload well over the cap and checking the size in the message tracks the request.
5. Re-replay the seven check ids in trace_ids, AND re-replay lambda.deep-lambda-runtime-truth-oversize-request-rejected-before-handler-oversize-response-after to confirm it still passes.
