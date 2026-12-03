Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: bedrock-agentcore__lambda.harness-before-tool-call-lambda-deny-skips-tool-and-loop-continues bedrock-agentcore__lambda.gateway-streaming-response-interceptor-sees-is-streaming-response
Issue-Key: bedrock-agentcore__lambda.harness-before-tool-call-lambda-deny-skips-tool-and-loop-continues|run#37|AssertionError|assert reasons == want, (
Issue-Key: bedrock-agentcore__lambda.gateway-streaming-response-interceptor-sees-is-streaming-response|run#29|AssertionError|assert _report(reply) == {"flag": False}, (
Issue-Commit: 16236d0c6ed2eab86aa01d0d4ffbc6574a120d80

# bedrock-agentcore: before_tool_call hook payload carries neither the hook point nor the tool context, and a RESPONSE interceptor's transformed response is dropped for a buffered tools/call on a streaming-enabled gateway (2 causes)

> _Note: this issue was identified against the code base at commit `16236d0c6ed2eab86aa01d0d4ffbc6574a120d80`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
InvokeHarness

## Description
Two net-new causes in the AgentCore harness-hook and gateway-interceptor data planes. Both are grounded in failing checks of this service heading, and neither is covered by the open bundle 20261127T140224Z-bedrock-agentcore-lambda-10-causes-code-based-evaluators.md (which owns the other 60+ failures here) nor by the resolved 20261127T140224Z-bedrock-agentcore-lambda-7-more-causes-lambda-target.md.

Cause 1 of 2: the before_tool_call hook invocation payload carries neither the hook point nor the tool context, so the hook's own decision reason is wrong.
AWS: recorded behavior only — the hook invocation payload is a Lambda event, not a modeled shape. Smithy (bedrock-agentcore-control): CreateHarness.hooks member HarnessHook is a union of beforeInvocation/afterInvocation/beforeToolCall/afterToolCall, so one hook is bound to one hook point. The recording shows the payload carrying the hook point as its top-level `event` member (`before_tool_call`) and the tool being proposed under `context`: `toolName`, `toolType` and `toolUseId`. The check's veto function returns `reason = "|".join([str(event.get("event")), str(ctx.get("toolName")), str(ctx.get("toolType")), str(ctx.get("toolUseId"))])` and the harness records that reason verbatim on each deny hookEvent, one per tool request.
Emulator: the harness does record the hookEvent with type `before_tool_call` and decision `deny` (the preceding assertion passes), but not one of the reasons the hook returned matches the expected join — `0 of them carrying the function's reason`. Expected per request: `before_tool_call|<toolName>|inline_function|<toolUseId>`, where `before_tool_call` and `inline_function` are fixed text for this hook point and tool type and `<toolName>`/`<toolUseId>` come from the model's tool request. The members the hook reads are therefore absent from the payload it was given.
Why: a hook that decides from the proposed tool (allow this tool, deny that one) cannot see which tool it is being asked about, so it cannot implement a per-tool policy at all; and every audit reason it emits is `None|None|None|None`.
Fix: the harness runtime's hook-invocation payload builder — emit the hook point as `event` and the proposed tool's `toolName`, `toolType` and `toolUseId` under `context` for a beforeToolCall hook.
Traces: bedrock-agentcore__lambda.harness-before-tool-call-lambda-deny-skips-tool-and-loop-continues.

Cause 2 of 2: on a gateway with enableResponseStreaming true, a RESPONSE interceptor's transformedGatewayResponse is not applied to a buffered (Accept: application/json) tools/call.
AWS: recorded behavior only for the interceptor payload; the gateway's protocolConfiguration.mcp.streamingConfiguration.enableResponseStreaming is stored and read back unchanged (that assertion passes). The recording shows the RESPONSE interceptor invoked for every tools/call regardless of the client's Accept, receiving the complete `mcp.gatewayResponse` (including `isStreamingResponse`, false for a JSON-only call and true for an SSE call), and the `mcp.transformedGatewayResponse` it returns replacing what the caller receives.
Emulator: for the buffered call the caller receives the raw target result, not the interceptor's rewrite — `the buffered call's rewritten result is {'content': [{'type': 'text', 'text': '{"station":"dock-<id>","open":true}'}], 'isError': False}, expected flag false`. The rewritten text the interceptor produced (`{"flag": false}`) never reaches the caller, so either the RESPONSE interceptor is not invoked for a buffered call on a streaming-enabled gateway or its transformedGatewayResponse is discarded. The target's own output (`station`/`open`) is a value of this run and is not itself a requirement; what is required is that the body the interceptor returned is the body served.
Why: a client relying on a RESPONSE interceptor to redact, reshape or annotate tool results silently receives unfiltered target output whenever it does not ask for SSE — a data-exposure hazard, not just a shape divergence.
Fix: the gateway's MCP response pipeline — the stage that invokes the RESPONSE interceptor and substitutes its transformedGatewayResponse must run on the buffered JSON path of a streaming-enabled gateway, and must populate `isStreamingResponse` on the gatewayResponse it passes in.
Traces: bedrock-agentcore__lambda.gateway-streaming-response-interceptor-sees-is-streaming-response.

## Evidence
Cause 1 — `AssertionError: 1 deny hookEvents for 1 tool requests, 0 of them carrying the function's reason for one of those requests; each request gets exactly one denial built from its own payload` (check line 335). Expected reason per tool request: `before_tool_call|<toolName>|inline_function|<toolUseId>`.

Cause 2 — `AssertionError: the buffered call's rewritten result is {'content': [{'type': 'text', 'text': '{"station":"dock-<id>","open":true}'}], 'isError': False}, expected flag false` (check line 146). Expected: the tools/call result content is the interceptor's single text item `{"flag": false}`; the SSE leg of the same check reached its result and the gateway's stored streamingConfiguration read back as {"enableResponseStreaming": true}.

## Steps to Reproduce
Cause 1:
1. Create a Lambda hook returning {"decision": "deny", "reason": "|".join([str(event.get("event")), str((event.get("context") or {}).get("toolName")), str((event.get("context") or {}).get("toolType")), str((event.get("context") or {}).get("toolUseId"))])}.
2. CreateHarness with that function as a beforeToolCall hook and an inline-function tool.
3. InvokeHarness with a prompt that makes the model request the tool.
4. Read the deny hookEvent's reason: every segment is `None` instead of `before_tool_call|<toolName>|inline_function|<toolUseId>`.

Cause 2:
1. Create a Lambda target function and a Lambda RESPONSE interceptor that rewrites any body containing `result` into a fixed report and returns {"interceptorOutputVersion": "1.0", "mcp": {"transformedGatewayResponse": {...}}}.
2. CreateGateway with protocolConfiguration.mcp.streamingConfiguration.enableResponseStreaming=true and the interceptor attached at interceptionPoints=["RESPONSE"]; add the Lambda target.
3. POST a tools/call to the MCP endpoint with Accept: application/json only.
4. Observe the raw target result rather than the interceptor's rewritten body.
