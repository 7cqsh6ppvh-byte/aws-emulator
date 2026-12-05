Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudwatch__lambda.metrics-lambda-oversized-payload-rejected-is-never-metered-as-an-invocation
Issue-Key: cloudwatch__lambda.metrics-lambda-oversized-payload-rejected-is-never-metered-as-an-invocation|run#11|AssertionError|assert got == expected, f"oversized invoke failed with {got!r}, expected {expected!r}"
Issue-Commit: e736a2c9b2bb0fd41fe4d92f2626f963b7a54749

# cloudwatch__lambda: the oversize-Invoke 413 message diverges, so the "oversized payload is never metered as an invocation" check never reaches the metric assertions

> _Note: this issue was identified against the code base at commit `e736a2c9b2bb0fd41fe4d92f2626f963b7a54749`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
Invoke

## Description
REOPENS 20261114T003845Z-lambda-6-net-new-causes-alias-weight-and.md: its fix left the call refused.

One cause. 1 of 1: the 413 refusal served for a synchronous Invoke whose payload exceeds the 6 MB cap carries the generic per-operation request-size sentence instead of AWS's invocation-type payload-limit message, and this check asserts that message before it goes on to read the Invocations metric.

AWS:      Smithy (com.amazonaws.lambda#AWSGirApiService): Invoke's Payload is the @httpPayload blob and InvocationType is bound to header X-Amz-Invocation-Type; the operation models RequestTooLargeException and SerializedRequestEntityTooLargeException, both httpError 413 with members {Type, message}. The wire error code on this path is RequestEntityTooLargeException. Message text is recorded behavior only: "<payload size in bytes> byte payload is too large for the <InvocationType> invocation type (limit <limit> bytes)" — fixed text " byte payload is too large for the ", " invocation type (limit ", " bytes)"; the slots are the request's actual payload size, the request's InvocationType and that type's cap (6291456 for RequestResponse, a fixed API constant rather than an account quota).
Emulator: answers 413 with the same error code but the message "Request must be smaller than 6291456 bytes for the InvokeFunction operation".
Why:      Beyond the message contract itself, the divergence masks a second requirement this check exists to prove: a request refused at the payload cap must not be metered as an AWS/Lambda Invocations datapoint. The check stops at the message assertion, so the emulator's metering of a refused oversize invoke is never graded at all — a client reading Invocations to bill or alarm cannot be told whether refused requests are being counted.
Fix:      The Invoke handler's payload-size check and its 413 message construction in the lambda service (the same message builder as the lambda-heading issue filed in this sweep for the seven lambda.* payload checks). Nothing in the cloudwatch metric path needs changing for the message; once the message is right, this check will go on to grade whether the refusal emits an Invocations datapoint.
Traces:   cloudwatch__lambda.metrics-lambda-oversized-payload-rejected-is-never-metered-as-an-invocation.

## Evidence
cloudwatch__lambda.metrics-lambda-oversized-payload-rejected-is-never-metered-as-an-invocation, at the pre-metric assertion:
  AssertionError: oversized invoke failed with ('RequestEntityTooLargeException', 'Request must be smaller than 6291456 bytes for the InvokeFunction operation'), expected ('RequestEntityTooLargeException', '6292491 byte payload is too large for the RequestResponse invocation type (limit 6291456 bytes)')

Both sides: HTTP 413, error code RequestEntityTooLargeException. Only the message differs. 6292491 is this run's submitted payload length and 6291456 the RequestResponse cap — they fill the template's slots and are not themselves the requirement. Because the run stops here, the check's later assertions (the refused request contributes no AWS/Lambda Invocations datapoint while the admitted one contributes exactly one) were never exercised.

## Steps to Reproduce
1. Create a function and invoke it once with a small payload (the admitted leg).
2. Invoke the same function with InvocationType=RequestResponse and a payload larger than 6291456 bytes.
3. Read the 413 response's error code and message: the code is RequestEntityTooLargeException but the message is "Request must be smaller than 6291456 bytes for the InvokeFunction operation" instead of "<submitted size> byte payload is too large for the RequestResponse invocation type (limit 6291456 bytes)".
4. After the fix, re-replay cloudwatch__lambda.metrics-lambda-oversized-payload-rejected-is-never-metered-as-an-invocation and let it run past the message assertion into GetMetricData on AWS/Lambda Invocations for the function, which must show exactly one invocation (the admitted one) and none for the refused request.
