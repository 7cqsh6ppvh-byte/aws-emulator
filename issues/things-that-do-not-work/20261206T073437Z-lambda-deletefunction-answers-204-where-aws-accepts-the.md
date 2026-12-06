Issue-Source: trace-sweep-divergence
Issue-Trace: lambda-update-function-configuration-durable-execution-timeout-bounds
Issue-Step: teardown#11
Issue-Severity: LOW
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: lambda-update-function-configuration-durable-execution-timeout-bounds
Issue-Shape-Id: com.amazonaws.lambda#AWSGirApiService
Issue-Key: lambda|DeleteFunction|2xx->2xx|status
Issue-Commit: 756e4f3f64713986baf55b5fe6ecd98dc638cd6a

# Lambda DeleteFunction answers 204 where AWS accepts the delete with 202

> _Note: this issue was identified against the code base at commit `756e4f3f64713986baf55b5fe6ecd98dc638cd6a`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DeleteFunction

## Description
One cause.

Cause 1 of 1: DeleteFunction returns a fixed 204 even on the path where AWS answers 202 Accepted.
AWS: Smithy: DeleteFunction, DELETE /2015-03-31/functions/{FunctionName}, and its output shape DeleteFunctionResponse carries a single member StatusCode bound with @httpResponseCode - i.e. the success status is deliberately variable, not a constant. The model does not say which status applies when, so the rule is recorded behavior only: deleting a plain function is recorded as 204 No Content elsewhere in this corpus, while deleting the function in this fixture - one whose configuration was updated to carry durable-execution settings - is recorded as 202 Accepted with no body. Hypothesis: when the function has work that must be torn down asynchronously (durable execution configured), AWS acknowledges the request with 202 rather than reporting the delete as already complete with 204.
Emulator: 204 on this path, i.e. a constant success status for DeleteFunction regardless of the function's configuration.
Why: 202 and 204 mean different things to a client. 204 says the function is gone, so a client proceeds immediately (recreating the same name, asserting the delete completed); 202 says the deletion was only accepted, so a client must poll. An emulator that always answers 204 hides the asynchronous path, and code written against it races on AWS.
Fix: DeleteFunction's handler - set the response status from the deletion path taken (the @httpResponseCode StatusCode member) instead of hard-coding one success status; return 202 when the function's teardown is accepted asynchronously and 204 when it is complete.
Traces: lambda-update-function-configuration-durable-execution-timeout-bounds#teardown#11.

## Evidence
lambda-update-function-configuration-durable-execution-timeout-bounds#teardown#11 (DeleteFunction): status expected 202, got 204; no body divergence (both responses are empty). Contrast within the same corpus: lambda-function-invocation-paths#teardown#6 records DeleteFunction's expected status as 204 for a function with no durable configuration, so the emulator's value is not wrong in general - it is invariant where AWS's is not.

## Steps to Reproduce
1. git_clone, then replay_wire_corpus.
2. Replay fixture lambda-update-function-configuration-durable-execution-timeout-bounds. The earlier steps update the function's configuration with durable-execution timeout settings; step teardown#11 then sends DELETE /2015-03-31/functions/{FunctionName}.
3. The emulator answers 204; the recorded AWS response for that step is 202 with an empty body.
