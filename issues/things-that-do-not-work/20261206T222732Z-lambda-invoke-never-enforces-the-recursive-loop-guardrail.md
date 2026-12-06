Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: lambda.invoke-recursion-depth-exceeded-rejected
Issue-Shape-Id: com.amazonaws.lambda#AWSGirApiService
Issue-Key: lambda.invoke-recursion-depth-exceeded-rejected|_metric_sums#31|Timeout|return sums
Issue-Commit: e24582bdf5eadbb2e17da9b2a6cac93db78f6f7b

# lambda: Invoke never enforces the recursive-loop guardrail, so a self-invoking chain runs unbounded instead of being refused with RecursiveInvocationException

> _Note: this issue was identified against the code base at commit `e24582bdf5eadbb2e17da9b2a6cac93db78f6f7b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
Invoke

## Description
One net-new cause, grounded in one failing behavioral check.

NOTE ON OVERLAP: lambda.recursion-config-terminate-stops-a-self-invocation-chain is a different check and is already OWNED by 20261119T000000Z-lambda-7-of-the-parent-reports-10-causes-remain-the-sandbox-filesystem-the-runtime-library-environment-reuse-memory-and-the-runtime-identity.md. The check below is NOT owned by it or by any other open issue, and it exercises the depth guardrail on plain Invoke rather than PutFunctionRecursionConfig.

Cause 1 of 1: the recursion guardrail is not applied to nested synchronous Invoke calls, so a self-invocation chain is never stopped.
  AWS: Smithy (lambda): Invoke declares the modeled error RecursiveInvocationException, errorKind client, httpError 400, documented as "Lambda has detected your function being invoked in a recursive loop with other Amazon Web Services resources and stopped your function's invocation." With the default recursion configuration (RecursiveLoop = Terminate), Lambda counts the invocations in one chain and, once the chain passes the guardrail (about 16 invocations of the same function), REFUSES the next Invoke: that nested call is answered 400 with error code RecursiveInvocationException and the message above (fixed text; it names no function, depth or account). The chain therefore ends at a bounded depth and the deepest level that was reached reports that code back to its caller.
  Emulator: no guardrail is applied at any depth. A function that synchronously invokes itself with an increasing level counter is never refused, so a chain asked to descend 24 levels — well past the documented guardrail — keeps descending and the check reaches no verdict at all: the replay ends with "Check timed out after 60.0s". No RecursiveInvocationException is ever produced.
  Hypothesis: the invocation context's recursion depth is neither recorded for an invoke that originates inside a running function nor propagated into the nested Invoke, so nothing in the Invoke path has a counter to compare against the guardrail.
  Why: the guardrail is a safety limit, not a nicety. A client that relies on Lambda to break an accidental self-invocation loop gets unbounded recursion against the emulator: nested environments and work multiply until the caller's own socket or deadline gives out, and the one observable signal AWS provides for the condition — a 400 RecursiveInvocationException whose message says the loop was detected and stopped — is never emitted, so error handling written for it is dead code and loop-detection tests can never pass.
  Fix: the lambda Invoke handler and the invocation-context propagation it performs for an invoke made from inside a running function — carry and increment a per-chain recursion depth, and refuse past the guardrail with the modeled RecursiveInvocationException (HTTP 400) and its documented message.
  Traces: lambda.invoke-recursion-depth-exceeded-rejected.

## Evidence
Failing check lambda.invoke-recursion-depth-exceeded-rejected:

  Error: Check timed out after 60.0s

The check creates one python3.13 function whose handler prints a marker and then calls lambda:Invoke on its OWN context.function_name with level+1, stopping at a target level; on a ClientError it returns the error Code and Message of the refused call. It drives a deep run with stop level 24 ('well past the documented guardrail of about 16 invocations') and a shallow run with stop level 5.

Expected (AWS): the deep chain is cut by the guardrail — the nested Invoke that crosses it is answered HTTP 400, error code RecursiveInvocationException, message 'Lambda has detected your function being invoked in a recursive loop with other Amazon Web Services resources and stopped your function's invocation.' (fixed text, no variable parts), so the deepest level returns that code and the check completes well inside its budget.
Actual (emulator): no call is ever refused; the chain keeps descending and the check is killed at its 60 s cap having produced no refusal. No per-run value (request id, timestamp, generated function name) is part of this requirement — only the status, the code and the fixed message text are.

## Steps to Reproduce
1. Create a Lambda function (e.g. python3.13, Timeout 10+) whose handler reads {level, stop, run} from the event, prints a marker, and if level < stop calls lambda:Invoke on context.function_name with {level: level+1, stop, run}; on ClientError it returns the error Code and Message.
2. Invoke it once with {level: 0, stop: 24, run: '<id>'} — a depth well past AWS's ~16-invocation guardrail — using the default recursion configuration (RecursiveLoop = Terminate).
3. Expect the chain to be stopped: one nested Invoke is answered HTTP 400 RecursiveInvocationException with the message 'Lambda has detected your function being invoked in a recursive loop with other Amazon Web Services resources and stopped your function's invocation.', and the outermost reply reports that code at a bounded depth.
4. Observe instead that no call is refused and the chain never terminates (the replay is killed at its 60 s cap).
5. Control: the same function invoked with stop: 5 (inside the guardrail) must complete with no error code.
