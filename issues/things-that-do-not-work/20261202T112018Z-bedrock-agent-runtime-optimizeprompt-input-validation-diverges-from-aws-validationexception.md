Issue-Source: trace-sweep-divergence
Issue-Trace: bedrock-agent-runtime-optimize-prompt-text-refused-before-stream
Issue-Step: task#3
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: bedrock-agent-runtime-optimize-prompt-text-refused-before-stream bedrock-agent-runtime-optimize-prompt-workflow
Issue-Shape-Id: com.amazonaws.bedrockagentruntime#AmazonBedrockAgentRunTimeService
Issue-Key: bedrock-agent-runtime|OptimizePrompt|4xx->2xx|$.message
Issue-Key: bedrock-agent-runtime|OptimizePrompt|4xx->2xx|$headers.content-type
Issue-Key: bedrock-agent-runtime|OptimizePrompt|4xx->2xx|$headers.x-amzn-errortype
Issue-Key: bedrock-agent-runtime|OptimizePrompt|4xx->2xx|status
Issue-Key: bedrock-agent-runtime|OptimizePrompt|4xx->4xx|$.message
Issue-Commit: f2780b0dcdb9a8eb6c3786c18efbced22816a686

# OptimizePrompt input validation diverges from AWS ValidationException

> _Note: this issue was identified against the code base at commit `f2780b0dcdb9a8eb6c3786c18efbced22816a686`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
OptimizePrompt

## Description
The emulator's OptimizePrompt implementation does not reject invalid input the way AWS does. AWS validates the OptimizePrompt request BEFORE it opens the event stream and answers a plain, non-streaming ValidationException; the emulator either skips the check entirely and opens a 200 event stream, or raises ValidationException with wording it invented. This bundle has 2 causes, both in OptimizePrompt's input validation path.

Cause 1 of 2 - over-long prompt text is not refused before the stream opens (fixture bedrock-agent-runtime-optimize-prompt-text-refused-before-stream, step task#3).
AWS: OptimizePrompt (Smithy: OptimizePrompt, POST /optimize-prompt, http code 200, output member optimizedPrompt -> OptimizedPromptStream @streaming @httpPayload; modeled error ValidationException, errorKind client, httpError 400, doc "Input validation failed. Check your request parameters and retry the request."). The prompt token budget enforced at request time is not in the model (TextPrompt.text only carries @length min 1 max 200000 characters), so for the token limit this is recorded behavior only: the recording shows AWS counting the prompt's tokens and, when the count exceeds the service's maximum prompt length, refusing the call up front with HTTP 400, a non-streaming JSON body and an x-amzn-errortype header naming ValidationException. The message's FIXED text is "Input validation failed. Check your request parameters and retry the request. The input you've provided is <tokenCount> tokens, which exceeds the maximum prompt length of <maxTokens> tokens. Shorten your input and try again."; its VARIABLE parts are <tokenCount>, computed from the input.textPrompt.text in the request, and <maxTokens>, the service's configured prompt-token limit. (The recorded run happens to show 10125 and 10000 - those are that run's values filling the template, not the requirement.) Because the refusal happens before the stream is established, Content-Type is application/json, not an event-stream type.
Emulator: returns HTTP 200 with Content-Type application/vnd.amazon.eventstream, no $.message and no x-amzn-errortype header - i.e. it accepts the over-long prompt and begins streaming an optimized prompt instead of failing validation.
Why: a client relying on AWS's behavior expects an SDK-modeled ValidationException it can catch and surface as "shorten your input". Against the emulator the call appears to succeed, so the oversize-input guard never fires: callers never learn their prompt was too long, retry/truncate logic and prompt-budget accounting are dead code, and any test asserting the 400 passes vacuously. Worse, the error arrives (if at all) framed as event-stream bytes rather than a JSON error document, so error handling that parses the modeled shape breaks.
Fix: OptimizePrompt's request validation, which must run in the operation's handler BEFORE the event-stream response is initialized - the token-budget check belongs with the other pre-stream input checks and must raise ValidationException (400, application/json, x-amzn-errortype: ValidationException) rather than fall through into the streaming serializer.
Traces: bedrock-agent-runtime-optimize-prompt-text-refused-before-stream#task#3.

Cause 2 of 2 - ValidationException message for an invalid targetModelId is reworded and leaks the request value (fixture bedrock-agent-runtime-optimize-prompt-workflow, step task#2).
AWS: Smithy: OptimizePrompt.targetModelId is required, target String, @length min 1 max 2048, with a @pattern restricting it to a model id, custom-model/foundation-model/provisioned-model ARN form. A value that does not denote a usable model is refused with ValidationException (client, httpError 400). The recorded response's message is entirely FIXED text with no variable parts: "Input validation failed. Check your request parameters and retry the request. Invalid model ID: The provided model identifier is invalid." Notably AWS does NOT echo the supplied identifier back, and it classifies the condition as an invalid model ID rather than a missing resource.
Emulator: returns the right status (400) but the message text "Input validation failed. Check your request parameters and retry the request. Model not found: totally-bogus-model-xyz" - the fixed sentence after the ValidationException preamble is wrong ("Model not found:" instead of "Invalid model ID: The provided model identifier is invalid.") and it appends the caller-supplied identifier, which AWS's template has no slot for.
Why: the error message is part of the contract. Clients and operators match on this text to distinguish a malformed/unsupported model identifier from a transient lookup failure; "Model not found" reads as a resource-existence problem and will route to the wrong remediation. Echoing the request value back also changes the message shape, so log scrapers, snapshot tests and support tooling calibrated against AWS mis-parse it, and it reflects caller input into an error string AWS keeps value-free.
Fix: OptimizePrompt's validation/error construction for targetModelId - emit the fixed AWS ValidationException wording for an invalid model identifier and stop interpolating the requested id into the message.
Traces: bedrock-agent-runtime-optimize-prompt-workflow#task#2.

## Evidence
Replay of trace set simparity-wire-aws-v1 (65 fixtures, 302 steps, 289 passed, 13 mismatched, score 95.7%).

Cause 1 - fixture bedrock-agent-runtime-optimize-prompt-text-refused-before-stream, step task#3, operation OptimizePrompt, verdict mismatch:
  status: expected 400, got 200
  $.message: missing (expected "Input validation failed. Check your request parameters and retry the request. The input you've provided is 10125 tokens, which exceeds the maximum prompt length of 10000 tokens. Shorten your input and try again.", got None)
  $headers.content-type: value_mismatch (expected 'application/json', got 'application/vnd.amazon.eventstream')
  $headers.x-amzn-errortype: missing (expected a ValidationException errortype, got None)
  Expected: a pre-stream ValidationException, HTTP 400, JSON body. Actual: HTTP 200 event stream, no error at all.

Cause 2 - fixture bedrock-agent-runtime-optimize-prompt-workflow, step task#2, operation OptimizePrompt, verdict mismatch:
  status: 400 as expected
  $.message: value_mismatch
    expected: 'Input validation failed. Check your request parameters and retry the request. Invalid model ID: The provided model identifier is invalid.'
    actual:   'Input validation failed. Check your request parameters and retry the request. Model not found: totally-bogus-model-xyz'
  Divergence is in the error message's fixed text plus an interpolated request value AWS's template does not contain.

Model evidence (services/service-com-amazonaws-bedrockagentruntime-amazonbedrockagentruntimeservice/smithy-model): OptimizePrompt POST /optimize-prompt, http code 200; output optimizedPrompt -> OptimizedPromptStream (@streaming, @httpPayload, required); errors include ValidationException (client, httpError 400, doc 'Input validation failed. Check your request parameters and retry the request.'); input targetModelId required, @length 1..2048 with model-id/ARN @pattern; InputPrompt is a union whose textPrompt -> TextPrompt.text is required with @length 1..200000. No token-count limit is modeled, so the 10000-token prompt ceiling in cause 1 is recorded behavior only.

No open issue covers OptimizePrompt (list_existing_issues query 'OptimizePrompt' returned nothing). Two other bedrock-agent-runtime clusters in this replay are already owned and were skipped: flow-execution reads (20261129T222830Z-bedrock-agent-runtime-flow-execution-reads-do-not.md) and Rerank relevanceScore (20261129T065013Z-bedrock-agent-runtime-rerank-relevancescore-values-diverge-from.md).

## Steps to Reproduce
Boot the emulator from this checkout and replay the bedrock-agent-runtime OptimizePrompt fixtures (replay_wire_corpus over trace set simparity-wire-aws-v1).

Cause 1 (bedrock-agent-runtime-optimize-prompt-text-refused-before-stream, step task#3):
1. POST /optimize-prompt with a valid targetModelId and input.textPrompt.text whose token count exceeds the service prompt-token limit (the fixture's prompt counts 10125 tokens against a 10000-token ceiling).
2. Observe the emulator answers HTTP 200 with Content-Type application/vnd.amazon.eventstream and streams an optimized prompt.
3. Expected: HTTP 400, Content-Type application/json, x-amzn-errortype naming ValidationException, and body $.message = 'Input validation failed. Check your request parameters and retry the request. The input you've provided is <tokenCount> tokens, which exceeds the maximum prompt length of <maxTokens> tokens. Shorten your input and try again.' with <tokenCount> derived from the request text and <maxTokens> the configured limit.

Cause 2 (bedrock-agent-runtime-optimize-prompt-workflow, step task#2):
1. POST /optimize-prompt with input.textPrompt.text set to any valid prompt and targetModelId set to an identifier that denotes no usable model (fixture uses 'totally-bogus-model-xyz').
2. Observe HTTP 400 with $.message = 'Input validation failed. Check your request parameters and retry the request. Model not found: totally-bogus-model-xyz'.
3. Expected: HTTP 400 with the fixed message 'Input validation failed. Check your request parameters and retry the request. Invalid model ID: The provided model identifier is invalid.' and no echo of the submitted identifier.

Re-replay both fixture steps after the fix; both must pass.
