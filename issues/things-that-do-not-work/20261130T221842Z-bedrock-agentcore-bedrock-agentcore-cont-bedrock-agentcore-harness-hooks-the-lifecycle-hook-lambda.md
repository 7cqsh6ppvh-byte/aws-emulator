Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: bedrock-agentcore__bedrock-agentcore-control__lambda.harness-before-invocation-lambda-deny-stops-with-hook-stopped bedrock-agentcore__bedrock-agentcore-control__lambda.harness-duplicate-lambda-hook-names-rejected
Issue-Key: bedrock-agentcore__bedrock-agentcore-control__lambda.harness-before-invocation-lambda-deny-stops-with-hook-stopped|run#40|AssertionError|assert mine[0].get("reason") == want_reason, (
Issue-Key: bedrock-agentcore__bedrock-agentcore-control__lambda.harness-duplicate-lambda-hook-names-rejected|run#21|AssertionError|assert got == want, f"duplicate hook names were refused with {got!r}"
Issue-Commit: 16236d0c6ed2eab86aa01d0d4ffbc6574a120d80

# bedrock-agentcore harness hooks: the lifecycle-hook Lambda payload omits the hook-point `event` member, and the duplicate-hook-name refusal message is the emulator's own prose (2 causes)

> _Note: this issue was identified against the code base at commit `16236d0c6ed2eab86aa01d0d4ffbc6574a120d80`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateHarness

## Description
Two net-new causes in the AgentCore harness lifecycle-hook surface. Both are grounded in failing checks of this service heading. Note: open issue 20261127T140224Z-bedrock-agentcore-bedrock-agentcore-cont-bedrock-agentcore-bedrock-agentcore-control-lambda-createharness-accepts.md names the same two checks, but it describes CreateHarness ACCEPTING a duplicate hook name; the emulator now refuses it, so neither failure below is the behaviour that issue describes and neither carries its replay key.

Cause 1 of 2: the hook invocation payload handed to a lifecycle-hook Lambda carries no `event` member naming the hook point.
AWS: recorded behavior only — the hook invocation payload is a Lambda event, not a modeled shape. Smithy (bedrock-agentcore-control): CreateHarness.hooks -> HarnessHooks (@uniqueItems, @length max 20) whose member HarnessHook is a union of beforeInvocation/afterInvocation/beforeToolCall/afterToolCall, so a hook is registered against exactly one hook point. The recording shows the payload delivered to the hook function carrying that hook point as its top-level `event` member: a hook registered as beforeInvocation receives `event == "before_invocation"`. The check's hook function builds its decision `reason` by joining `str(event.get("event"))`, `str(event.get("name"))` and the reversed request text, and the harness records that reason verbatim on the hookEvent.
Emulator: the first segment of the reason the hook returned is the literal string `None`, i.e. `event.get("event")` was absent from the payload. Replay output: `AssertionError: hookEvent reason was 'None|screen_request|esaelp <id> neercs', expected 'before_invocation|screen_request|esaelp <id> neercs'`. The fixed text of the expected value is the hook point name and the `|` separators; `screen_request` is the hook's own registered name from the request and the trailing segment is derived from the request's message text, so only the leading `None` diverges.
Why: a hook function that branches on which hook point invoked it (the common pattern when one function serves several points) cannot tell before_invocation from before_tool_call, so it either denies everything or allows everything. Any reason or audit string it derives from the payload is wrong.
Fix: the harness runtime's hook-invocation payload builder — the component that serialises the hook event before invoking the hook Lambda — must emit the registered hook point as the payload's `event` member.
Traces: bedrock-agentcore__bedrock-agentcore-control__lambda.harness-before-invocation-lambda-deny-stops-with-hook-stopped.

Cause 2 of 2: CreateHarness refuses a duplicate hook name with the wrong message.
AWS: Smithy: CreateHarness errors include ValidationException (httpError 400); hooks is @uniqueItems with @length max 20. The recording shows CreateHarness refusing a hook list that repeats a hook name with code `ValidationException` and message `Lifecycle hook names must be unique within a harness: <name>` — fixed text `Lifecycle hook names must be unique within a harness: ` plus the duplicated hook name taken from the request's hook list.
Emulator: the code is right but the message is the emulator's own prose: `('ValidationException', 'hooks: a hook named gate is already configured on this harness')` where `gate` is the duplicated name from the request. Replay output: `AssertionError: duplicate hook names were refused with ('ValidationException', 'hooks: a hook named gate is already configured on this harness')`.
Why: a client or operator matching on AWS's refusal text (log scraping, test assertions, user-facing error surfacing) does not recognise the refusal, and the message does not state the rule AWS states.
Fix: the message template in CreateHarness's input validation for the hook-name uniqueness rule.
Traces: bedrock-agentcore__bedrock-agentcore-control__lambda.harness-duplicate-lambda-hook-names-rejected.

## Evidence
Cause 1 — expected hookEvent reason `before_invocation|screen_request|<reversed request text>`; actual `None|screen_request|<reversed request text>` (AssertionError raised at check line 327). The hook source computes the reason as `"|".join([str(event.get("event")), str(event.get("name")), text[::-1]])`, so `None` proves the payload has no `event` member.

Cause 2 — expected `('ValidationException', 'Lifecycle hook names must be unique within a harness: gate')`; actual `('ValidationException', 'hooks: a hook named gate is already configured on this harness')` (AssertionError raised at check line 276). HTTP status for both is 400.

## Steps to Reproduce
Cause 1:
1. Create a Lambda function whose handler returns {"decision": "deny", "reason": "|".join([str(event.get("event")), str(event.get("name")), ...])}.
2. CreateHarness with hooks=[{"beforeInvocation": {"lambda": {...}, "name": "screen_request"}}] and an execution role allowed to invoke it.
3. InvokeHarness with a user message and read the recorded hookEvent.
4. Observe the reason's first segment is `None` instead of `before_invocation`.

Cause 2:
1. Create one Lambda hook function.
2. CreateHarness with two hook entries that share one name (e.g. both named `gate`).
3. Observe HTTP 400 ValidationException with message `hooks: a hook named gate is already configured on this harness` instead of `Lifecycle hook names must be unique within a harness: gate`.
