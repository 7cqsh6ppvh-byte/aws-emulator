Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: bedrock-agentcore__lambda.harness-before-tool-call-lambda-deny-skips-tool-and-loop-continues
Issue-Key: bedrock-agentcore__lambda.harness-before-tool-call-lambda-deny-skips-tool-and-loop-continues|run#40|AssertionError|assert stops.count("tool_use") == stops.count("tool_result") == len(asked), (
Issue-Commit: e736a2c9b2bb0fd41fe4d92f2626f963b7a54749

# bedrock-agentcore InvokeHarness: a before_tool_call hook denial ends the turn instead of feeding a skipped tool_result back to the model, so the agent loop does not continue

> _Note: this issue was identified against the code base at commit `e736a2c9b2bb0fd41fe4d92f2626f963b7a54749`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
InvokeHarness

## Description
One cause. 1 of 1: when a beforeToolCall hook returns a deny decision, the harness records the denial but does not hand a skipped tool_result back to the model and resume the loop — the turn is closed instead.

AWS:      Recorded behavior only; the harness invocation stream is not a modeled shape. Smithy (com.amazonaws.bedrockagentcorecontrol): CreateHarness's hooks member is a union of beforeInvocation/afterInvocation/beforeToolCall/afterToolCall, so a hook is bound to exactly one hook point and a beforeToolCall hook decides per proposed tool request. The recording shows that a denied tool request is NOT silently dropped: for every tool request the model makes, the harness emits one tool_use stop reason, synthesises a skipped tool_result for the denied request, feeds it back to the model, and the conversation continues — so over a turn the stop reasons pair each denied tool request with a tool_result, with end_turn only after the model has seen the skipped result. The requirement is the pairing (one tool_result fed back per denied tool_use before the turn ends), not any one run's reason string or tool id.
Emulator: the hook payload itself is now correct (the earlier assertion on the deny hookEvent's reason, which the resolved issue 20261130T221842Z-bedrock-agentcore-lambda-bedrock-agentcore-before-tool-call-hook-payload-carries.md covered, passes). The run now fails one assertion later: the stream's stop reasons are ['tool_use', 'end_turn'] for one denied tool request, i.e. the model is never given a tool_result for the denied call and the loop stops rather than continuing.
Why:      A deny hook is the AgentCore authorization point for tools. On AWS a denial is a turn the model can recover from — it is told the tool was skipped and can answer another way. Here a single denial truncates the agent's reasoning: the model never learns the tool was refused, so a client that installs a deny hook for one tool silently loses every turn in which the model proposes it, instead of getting an answer produced without that tool.
Fix:      The harness runtime's tool-invocation loop — after a beforeToolCall hook returns deny, emit a skipped tool_result for that toolUseId back into the model conversation and continue the loop, so the stream's stop reasons pair each denied tool_use with a tool_result before end_turn.
Related, does not cover this: the resolved 20261130T221842Z-bedrock-agentcore-lambda-bedrock-agentcore-before-tool-call-hook-payload-carries.md lists this check id, but its Cause 1 was the hook payload's missing event/context members, which now pass; the loop-continuation assertion is a different failure and is not carried by any open issue. The open 20261130T221842Z-bedrock-agentcore-bedrock-agentcore-cont-bedrock-agentcore-harness-hooks-the-lifecycle-hook-lambda.md is about the lifecycle-hook payload and the duplicate-hook-name refusal, not the loop.

## Evidence
bedrock-agentcore__lambda.harness-before-tool-call-lambda-deny-skips-tool-and-loop-continues, at check line 345:
  assert stops.count("tool_use") == stops.count("tool_result") == len(asked)
  AssertionError: stop reasons ['tool_use', 'end_turn'] do not pair each of the 1 denied tool requests with a skipped result fed back to the model

Expected: for the one denied tool request the stream carries one 'tool_use' and one 'tool_result' stop reason before 'end_turn'. Observed: 'tool_use' then straight to 'end_turn' — no tool_result was fed back. The preceding assertion (one deny hookEvent per tool request, carrying the reason the hook built from its payload) passes, so the hook runs and its decision is recorded; only the loop continuation is missing.

## Steps to Reproduce
1. Create a Lambda hook that returns {"decision": "deny", "reason": ...} for a beforeToolCall hook point, and an inline-function tool.
2. CreateHarness with that function bound as the beforeToolCall hook and the tool attached.
3. InvokeHarness with a prompt that makes the model request the tool, and read the invocation event stream.
4. Collect the stop reasons: they are ['tool_use', 'end_turn'] — the denial is recorded as a hookEvent but no skipped tool_result is fed back, so the count of tool_result stop reasons is 0 where it must equal the number of denied tool requests.
5. Re-replay bedrock-agentcore__lambda.harness-before-tool-call-lambda-deny-skips-tool-and-loop-continues to confirm the fix.
