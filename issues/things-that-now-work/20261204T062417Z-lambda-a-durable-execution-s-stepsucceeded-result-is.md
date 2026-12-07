Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: lambda.durable-handler-exception-recorded-in-execution-failed-history-event
Issue-Shape-Id: com.amazonaws.lambda#AWSGirApiService
Issue-Key: lambda.durable-handler-exception-recorded-in-execution-failed-history-event|run#24|AssertionError|assert step_result == amount * 3, f"the step recorded result {step_result!r}, not {amount * 3}"
Issue-Commit: 1050cb17ad4f9cab5baedb2b1742b1bae7a74b1e

# lambda: a durable execution's StepSucceeded result is recorded as a typed-value envelope instead of the JSON value the step returned

> _Note: this issue was identified against the code base at commit `1050cb17ad4f9cab5baedb2b1742b1bae7a74b1e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetDurableExecutionHistory

## Description
One cause, grounded in a failing behavioral check.

Cause 1 of 1: StepSucceededDetails.Result.Payload carries the durable SDK's typed-value envelope where AWS records the step's own JSON result.
  AWS: Smithy (lambda): in the durable-execution history, StepSucceededDetails.Result and ExecutionSucceededDetails.Result target the SAME shape (EventResult), so both are encoded the same way. Recorded behavior: the step's Result.Payload is the JSON value the step function returned (for a step returning an integer, the bare number), exactly as the execution's Result.Payload is the JSON the handler returned.
  Emulator: for one and the same execution, ExecutionSucceededDetails.Result.Payload is the plain JSON object the handler returned (that assertion passes), while StepSucceededDetails.Result.Payload is a typed envelope of the form {"t": <type tag>, "v": <value>} — e.g. {"t": "i", "v": <integer>} for a step that returned an integer. The two Results of one history are encoded differently.
  Why: a client reading step checkpoints out of the history — including the durable SDK's own replay — gets a {"t","v"} object where AWS gives the value, so any comparison of a recorded step result against what the step returned mismatches and typed decoding must be guessed per event type.
  Fix: the durable-execution history serializer in the lambda durable-execution handlers (the StepSucceeded result payload encoding), making it the same encoding as ExecutionSucceeded's. Note that Cause 4 of the resolved 20261127T103003Z-kms-lambda-5-causes-kms-key-state-is.md asked for a typed envelope at this very member; this check, recorded against AWS, grades the plain value, so the two must be reconciled in favour of the recording. Not covered by the open 20261128T011751Z-lambda-durable-execution-is-unusable-end-to-end.md, which does not carry this check.
  Traces: lambda.durable-handler-exception-recorded-in-execution-failed-history-event (check line 274).

## Evidence
lambda.durable-handler-exception-recorded-in-execution-failed-history-event, check line 274: AssertionError: the step recorded result {'t': 'i', 'v': 42}, not 42.
The check first reads the sibling succeeding execution's ExecutionSucceededDetails.Result.Payload and finds the plain {'total': 42} it expects (that assertion passes), then reads the single StepSucceeded event of the raising execution and finds the typed envelope. The number 42 is this run's amount * 3 and is not part of the requirement; the requirement is that the step's Result.Payload decodes to the value the step returned.

## Steps to Reproduce
1. Deploy a durable function whose handler calls one @durable_step returning amount * 3 and then raises a custom exception when the event asks it to.
2. Start one execution that succeeds and one that raises; wait for both to be terminal.
3. Call get_durable_execution_history(IncludeExecutionData=True) for both: ExecutionSucceededDetails.Result.Payload of the first is the handler's JSON object; for the second, json.loads(StepSucceededDetails.Result.Payload) of its single StepSucceeded event must equal the value the step returned.
4. Observe {'t': 'i', 'v': <value>} instead of <value>.
