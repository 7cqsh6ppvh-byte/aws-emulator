Issue-Severity: LOW
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: bedrock-agentcore__lambda.code-evaluator-span-level-reference-input-rejected bedrock-agentcore__lambda.evaluate-span-level-reference-input-rejected-for-tool-call-evaluator
Issue-Key: bedrock-agentcore__lambda.code-evaluator-span-level-reference-input-rejected|run#27|AssertionError|assert got == (
Issue-Key: bedrock-agentcore__lambda.evaluate-span-level-reference-input-rejected-for-tool-call-evaluator|run#27|AssertionError|assert got == want, f"a span-level reference input was answered {got!r}, expected {want!r}"
Issue-Commit: f217524c7904abc5880afaf656105842d587dae9

# Evaluate: span-level reference-input ValidationException message ends with the wrong clause ('reference input' instead of 'context')

> _Note: this issue was identified against the code base at commit `f217524c7904abc5880afaf656105842d587dae9`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
Evaluate

## Description
One net-new root cause.

Cause 1 of 1: The ValidationException Evaluate raises when an entry of evaluationReferenceInputs carries a spanId in its context has the wrong remediation clause in its message. Failing checks: bedrock-agentcore__lambda.code-evaluator-span-level-reference-input-rejected, bedrock-agentcore__lambda.evaluate-span-level-reference-input-rejected-for-tool-call-evaluator.

AWS: Evaluate (POST /evaluations/evaluate/{evaluatorId}) models ValidationException (client, HTTP 400) among its errors; evaluationReferenceInputs is a list (length 1..1000, sensitive). The model does not spell the message text, so this is recorded behavior only: when a reference input's spanContext names a spanId, AWS refuses the whole call synchronously with ValidationException and the message
  "Invalid evaluation reference input at index <N>. Span-level reference inputs are not currently supported. Remove the spanId from the context, or use a session-level or trace-level context."
Fixed text: "Invalid evaluation reference input at index ", ". Span-level reference inputs are not currently supported. Remove the spanId from the context, or use a session-level or trace-level context." Variable part: <N>, the zero-based index of the offending entry in the request's evaluationReferenceInputs list (1 in both recordings only because the offending entry is the second one — the index is taken from the request, never fixed).

Emulator: same HTTP status and same error code (ValidationException), same index, but the message's final clause is wrong — it answers "... or use a session-level or trace-level reference input." where AWS says "... or use a session-level or trace-level context." Everything before "or use a session-level or trace-level" matches byte for byte.

Why: the error message is part of the contract. A client (or an SDK/agent framework) that matches on the documented remediation text, asserts on it in tests, or surfaces it to an operator sees a message AWS never emits; guidance pointing at the wrong field name ("reference input" rather than the context that holds spanId) misdirects whoever has to fix the request. The refusal itself and the no-invoke behaviour are correct — only the wording diverges.

Fix: the Evaluate handler's validation of evaluationReferenceInputs — the message template for the span-level rejection in services/service-com-amazonaws-bedrockagentcore-amazonbedrockagentcore/src/ops/evaluate.rs. The trailing clause must read "or use a session-level or trace-level context."; the index must stay the request-derived index.

Traces: the two failing checks listed above; both assert the identical expected tuple and both report the identical actual message, so they are one cause.

## Evidence
Expected (AWS): ('ValidationException', 'Invalid evaluation reference input at index 1. Span-level reference inputs are not currently supported. Remove the spanId from the context, or use a session-level or trace-level context.')

Actual (emulator): ('ValidationException', 'Invalid evaluation reference input at index 1. Span-level reference inputs are not currently supported. Remove the spanId from the context, or use a session-level or trace-level reference input.')

From bedrock-agentcore__lambda.evaluate-span-level-reference-input-rejected-for-tool-call-evaluator:
  AssertionError: a span-level reference input was answered ('ValidationException', '... or use a session-level or trace-level reference input.'), expected ('ValidationException', '... or use a session-level or trace-level context.')

From bedrock-agentcore__lambda.code-evaluator-span-level-reference-input-rejected:
  AssertionError: span-scoped reference input answered ('ValidationException', '... Remove the spanId from the context, or use a session-level or trace-level reference input.')

Diff is confined to the last clause: 'trace-level context.' (AWS) vs 'trace-level reference input.' (emulator). Status 400 and code ValidationException agree, the index agrees, and the function is correctly not invoked.

## Steps to Reproduce
1. Create a Lambda judge function and register a custom TOOL_CALL code-based evaluator for it via bedrock-agentcore-control.
2. Call bedrock-agentcore Evaluate with evaluatorId = that evaluator, an evaluationInput carrying sessionSpans for one trace, evaluationTarget={"spanIds": [<a tool span id>]}, and evaluationReferenceInputs = two entries: [0] context.spanContext={sessionId}, [1] context.spanContext={sessionId, traceId, spanId}.
3. Observe the ClientError: code is ValidationException (HTTP 400) as AWS does, but the message's final sentence ends "...or use a session-level or trace-level reference input." instead of AWS's "...or use a session-level or trace-level context."
4. Control: the same call with the spanId removed from entry [1] evaluates cleanly, confirming only the refusal message diverges.
