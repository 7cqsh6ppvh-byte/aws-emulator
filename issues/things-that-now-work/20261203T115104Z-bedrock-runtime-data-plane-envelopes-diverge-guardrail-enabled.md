Issue-Source: trace-sweep-divergence
Issue-Trace: bedrock-runtime-invoke-model-with-response-stream-request-rejections
Issue-Step: task#3
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: bedrock-runtime-invoke-model-with-response-stream-request-rejections bedrockruntime-converse-envelope-and-rejections
Issue-Shape-Id: com.amazonaws.bedrockruntime#AmazonBedrockFrontendService
Issue-Key: bedrock-runtime|InvokeModelWithResponseStream|4xx->4xx|$.message
Issue-Key: bedrock-runtime|Converse|2xx->2xx|$.usage.serverToolUsage
Issue-Commit: d7f9103f317769679ae1462c2cca465a3b329472

# bedrock-runtime data-plane envelopes diverge: guardrail-enabled streaming refusal is reworded and Converse usage omits serverToolUsage (2 causes)

> _Note: this issue was identified against the code base at commit `d7f9103f317769679ae1462c2cca465a3b329472`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
InvokeModelWithResponseStream

## Description
Two independently fixable defects in the bedrock-runtime data plane, both found by replaying the wire corpus: a guardrail-enabled streaming invocation is refused with an emulator-authored message instead of AWS's, and the Converse response's usage envelope drops a member AWS always emits. A fixer must close BOTH before submitting.

Related open issues that do NOT cover these: 20261127T194642Z-bedrock-runtime-streaming-inference-performs-none-of-the.md (its Cause 8 is the opposite direction — an UNKNOWN guardrail identifier that must answer 'The provided guardrail identifier is invalid.'; Cause 1 here is the guardrail-enabled-but-badly-formatted-input refusal, a different rule and a different message), 20261023T232022Z-bedrock-runtime-synchronous-inference-guardrailconfig-and-toolconfig-silently.md (guardrail/tool config being ignored during synchronous inference, not the usage envelope) and 20261028T194707Z-bedrock-runtime-generation-stage-serves-a-constant-emulator.md (the generated text). None of them states either requirement below.

=== Cause 1 of 2: a guardrail-enabled InvokeModelWithResponseStream refusal is reworded as a missing-guardrailVersion complaint ===
AWS: when a streaming invocation turns a guardrail on but the native request body is not in the format guardrail-enabled invocation requires, Bedrock refuses the call before the event stream opens with HTTP 400 and error code ValidationException whose message is the fixed sentence 'Guardrail was enabled but input is in incorrect format.' — the whole message is fixed text, with no variable part interpolated from the request or from state. Smithy: InvokeModelWithResponseStream models guardrailIdentifier (httpHeader X-Amzn-Bedrock-GuardrailIdentifier, @length max 2048, pattern ^(|([a-z0-9]+)|(arn:aws(-[^:]+)?:bedrock:[a-z0-9-]{1,20}:[0-9]{12}:guardrail/[a-z0-9]+))$) and guardrailVersion (httpHeader X-Amzn-Bedrock-GuardrailVersion, pattern ^(|([1-9][0-9]{0,7})|(DRAFT))$), neither @required, and models ValidationException (errorKind client, httpError 400); the body is an httpPayload blob with no modeled structure, so the guardrail input-format rule and its wording are recorded behavior only. Note what the model does NOT say: guardrailVersion is not declared as a conditional co-requirement of guardrailIdentifier, and the recording shows AWS rejecting the guardrail-enabled call on the body's format rather than on an absent version.
Emulator: same status and code (HTTP 400 ValidationException) but a different, emulator-authored message — 'guardrailVersion must be specified when guardrailIdentifier is provided.' The replay reports only the message key diverging: $.message value_mismatch, expected 'Guardrail was enabled but input is in incorrect format.', got 'guardrailVersion must be specified when guardrailIdentifier is provided.'
Why: the message is the only part of the refusal that says what to change. A client (or an SDK retry/branch that matches on it) is told to add a guardrail version, which does not make the call succeed, instead of being told to reformat the body for guardrail-enabled invocation. It will keep resubmitting a request that can never be accepted, and anything asserting on AWS's wording sees a sentence AWS never emits.
Fix: the guardrail precondition check in the InvokeModelWithResponseStream input validation — gate on the guardrail-enabled body format and emit AWS's fixed sentence, instead of synthesizing a missing-member complaint about guardrailVersion.
Traces: bedrock-runtime-invoke-model-with-response-stream-request-rejections#task#3

=== Cause 2 of 2: Converse's usage envelope omits serverToolUsage ===
AWS: a successful Converse answers HTTP 200 with a @required usage member, and that usage object carries serverToolUsage reporting the server-side tool work performed for the turn. It is present on every successful turn: when no server-side tool ran, it is serialized as an empty object ({}), not omitted. Smithy: Converse.output.usage is @required targeting TokenUsage (inputTokens/outputTokens/totalTokens @required, plus cacheReadInputTokens, cacheWriteInputTokens, cacheDetails); the on-disk model has no ServerToolUsage shape at all, so the member and its always-present-even-when-empty serialization are recorded behavior only. The recording shows usage.serverToolUsage = {} for a turn that invoked no server-side tool.
Emulator: the Converse response is HTTP 200 with a usage object that has no serverToolUsage member at all. The replay reports $.usage.serverToolUsage missing (expected {}, got None); every other key of the response envelope matched.
Why: a client that meters or audits server-side tool usage reads usage.serverToolUsage unconditionally, because AWS always emits it; against the emulator that read is absent/None, so the client either faults on a missing key or silently records no server-tool usage. Typed SDKs and schema-validating consumers see a usage envelope narrower than the one the service documents.
Fix: the Converse response serializer / usage-envelope construction in the Converse handler — always emit serverToolUsage inside usage, defaulting to an empty object when no server-side tool was invoked.
Traces: bedrockruntime-converse-envelope-and-rejections#task#1

## Evidence
Replay of trace set simparity-wire-aws-v1 (75 steps, 73 passed, 2 mismatched, score 97.3%; emulator up, /__admin/health 200).

Cause 1 — fixture bedrock-runtime-invoke-model-with-response-stream-request-rejections, step task#3, operation InvokeModelWithResponseStream, verdict mismatch.
  Expected: HTTP 400, ValidationException, $.message = 'Guardrail was enabled but input is in incorrect format.'
  Actual:   HTTP 400, ValidationException, $.message = 'guardrailVersion must be specified when guardrailIdentifier is provided.'
  Divergence detail: "$.message: value_mismatch (expected 'Guardrail was enabled but input is in incorrect format.', got 'guardrailVersion must be specified when guardrailIdentifier is provided.')"; divergence_key service=bedrock-runtime|InvokeModelWithResponseStream|status=400->400|keys=$.message. The status and the error code are correct; only the message text diverges, and the expected text is fixed — it contains no request- or state-derived value.

Cause 2 — fixture bedrockruntime-converse-envelope-and-rejections, step task#1, operation Converse, verdict mismatch.
  Expected: HTTP 200 with $.usage.serverToolUsage = {}
  Actual:   HTTP 200 with $.usage.serverToolUsage absent (None)
  Divergence detail: "$.usage.serverToolUsage: missing (expected {}, got None)"; divergence_key service=bedrock-runtime|Converse|status=200->200|keys=$.usage.serverToolUsage. No other member of the response envelope diverged.

## Steps to Reproduce
Cause 1:
1. Replay fixture bedrock-runtime-invoke-model-with-response-stream-request-rejections, step task#3, against the emulator: it is a POST /model/{modelId}/invoke-with-response-stream that enables a guardrail via the X-Amzn-Bedrock-Guardrail* headers while the native body is not in the format guardrail-enabled invocation requires.
2. Read the HTTP 400 ValidationException body: $.message is 'guardrailVersion must be specified when guardrailIdentifier is provided.' where AWS answers the fixed sentence 'Guardrail was enabled but input is in incorrect format.'

Cause 2:
3. Replay fixture bedrockruntime-converse-envelope-and-rejections, step task#1: a successful POST /model/{modelId}/converse that invokes no server-side tool.
4. Read the HTTP 200 body's usage object: serverToolUsage is absent, where AWS emits it as an empty object ({}).

After fixing, re-replay both bindings (bedrock-runtime-invoke-model-with-response-stream-request-rejections#task#3 and bedrockruntime-converse-envelope-and-rejections#task#1) and confirm both steps pass.
