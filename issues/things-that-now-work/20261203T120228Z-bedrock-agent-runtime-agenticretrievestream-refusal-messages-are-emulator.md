Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: bedrock-agent-runtime.agentic-retrieve-stream-incomplete-memory-configuration-rejected bedrock-agent-runtime.agentic-retrieve-stream-iteration-ceiling-rejected bedrock-agent-runtime.agentic-retrieve-stream-non-streaming-planner-model-ends-on-validation-event-rejected
Issue-Shape-Id: com.amazonaws.bedrockagentruntime#AmazonBedrockAgentRunTimeService
Issue-Key: bedrock-agent-runtime.agentic-retrieve-stream-incomplete-memory-configuration-rejected|run#17|AssertionError|assert message == (
Issue-Key: bedrock-agent-runtime.agentic-retrieve-stream-iteration-ceiling-rejected|run#10|AssertionError|assert message == "The max number of agent iterations (6) exceeds the maximum allowed (5).", (
Issue-Key: bedrock-agent-runtime.agentic-retrieve-stream-non-streaming-planner-model-ends-on-validation-event-rejected|run#21|AssertionError|assert message == (
Issue-Commit: d7f9103f317769679ae1462c2cca465a3b329472

# bedrock-agent-runtime AgenticRetrieveStream refusal messages are emulator/doc-authored: 3 net-new causes — incomplete memoryConfiguration, maxAgentIteration ceiling, and the planner's ConverseStream refusal on the stream

> _Note: this issue was identified against the code base at commit `d7f9103f317769679ae1462c2cca465a3b329472`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
AgenticRetrieveStream

## Description
AgenticRetrieveStream refuses three request/plan classes with the right HTTP status and the right error code/member, but with message text the emulator (or the Smithy doc prose) authored instead of the sentence AWS puts on the wire for that error class. A client that reads, logs or matches on the message — the only place AWS distinguishes these three refusals, since all three share ValidationException — sees a different sentence than AWS sends. 3 net-new root causes, all in AgenticRetrieveStream's refusal wording.

Cause 1 of 3: an incomplete memoryConfiguration is refused with the model's DOC sentence instead of AWS's wire message.
AWS: memoryConfiguration naming a memoryId but neither sessionBinding nor retrievalConfigs is refused 400 ValidationException. Smithy: AgenticRetrieveStreamRequest$memoryConfiguration -> AgenticRetrieveMemoryConfiguration, whose shape doc states the RULE as prose ("Set sessionBinding to restore and continue a session. Set retrievalConfigs to let the agent retrieve from long-term memory. You must specify at least one of the two."); the model does not state the wire message. Recorded behavior: the message is the fixed text "memoryConfiguration must include at least one of sessionBinding (short-term memory) or retrievalConfigs (long-term memory)." — all fixed text, nothing taken from the request or state.
Emulator: same status (400) and code (ValidationException), but the message is "You must specify at least one of the two." — the doc prose lifted verbatim, which names neither the member nor the two alternatives.
Why: a client cannot tell which member of which structure was incomplete; the sentence is also ambiguous against every other "one of two" rule in the request, and any assertion/log scraping on AWS's wording fails.
Fix: AgenticRetrieveStream's request validation — the refusal-message constant for the memory-configuration rule in the operation's handler (the MEMORY_NEEDS_A_LEG sentence used by the inconsistent-request check).
Traces: bedrock-agent-runtime.agentic-retrieve-stream-incomplete-memory-configuration-rejected.

Cause 2 of 3: the maxAgentIteration ceiling refusal does not name the requested value and the allowed maximum as AWS does.
AWS: agenticRetrieveConfiguration.maxAgentIteration above the service ceiling is refused 400 ValidationException. Smithy: AgenticRetrieveConfiguration$maxAgentIteration is an Integer with @range min 0 and default 5 and states no maximum, so the ceiling and its wording are recorded behavior only. Recorded behavior: the first value past the ceiling is refused with "The max number of agent iterations (<requested>) exceeds the maximum allowed (<ceiling>)." — fixed text "The max number of agent iterations (" ... ") exceeds the maximum allowed (" ... ").", with <requested> taken from the request's maxAgentIteration and <ceiling> the service's limit (5 in the recording).
Emulator: same status and code, but the message is "maxAgentIteration must not exceed 5." — it quotes only the bound and drops the requested value, and its fixed text is not AWS's.
Why: a client (or an operator reading a log) loses the value that was rejected, and message-based handling of the ceiling breaks.
Fix: AgenticRetrieveStream's request validation — the iteration-ceiling message builder in the operation's handler (iteration_ceiling_message), which must interpolate both the requested value and the ceiling.
Traces: bedrock-agent-runtime.agentic-retrieve-stream-iteration-ceiling-rejected.

Cause 3 of 3: the in-stream validationException for an unusable CUSTOM planner model carries the wrong inner ConverseStream sentence.
AWS: naming an EMBEDDING model as the CUSTOM planner (foundationModelType=CUSTOM with bedrockFoundationModelConfiguration.modelConfiguration.modelArn pointing at an embedding model) is admitted (200, the stream opens), and the stream then ends mid-flight on the modeled AgenticRetrieveStreamResponseOutput$validationException member, after trace events only and with no result event. Smithy says only that the union carries that error member; the message is recorded behavior: "An error occurred (ValidationException) when calling the ConverseStream operation: The model is unsupported for streaming." — fixed text, the envelope naming the planner's operation (ConverseStream) and the inner sentence being the ConverseStream refusal for a model that cannot stream.
Emulator: ends the stream on validationException with the right envelope, but the inner sentence is "This action doesn't support the model that you provided. Try again with a supported text or chat model.", i.e. the Converse (non-streaming) unsupported-model sentence, giving the full message "An error occurred (ValidationException) when calling the ConverseStream operation: This action doesn't support the model that you provided. Try again with a supported text or chat model."
Why: the inner sentence is what tells a client WHY the planner rejected the reference (unsupported for streaming vs. not a text/chat model at all); clients that branch on it to pick a different model take the wrong branch.
Fix: the streaming-model resolution the AgenticRetrieveStream planner uses — the ConverseStream refusal message produced by generation::resolve_streaming_model / StreamingModelRefusal::ConverseStream and rendered by the handler's planner_call_failed_message envelope (the envelope is correct; only the inner sentence diverges).
Traces: bedrock-agent-runtime.agentic-retrieve-stream-non-streaming-planner-model-ends-on-validation-event-rejected.

Note on neighbouring open issues: 20261130T051438Z-bedrock-agent-runtime-flow-surface-diverges-3-net.md and 20261129T222830Z-bedrock-agent-runtime-flow-execution-reads-do-not.md cover the FLOW surface, and 20261202T112018Z-bedrock-agent-runtime-optimizeprompt-input-validation-diverges-from-aws-validationexception.md covers OptimizePrompt; none of them covers AgenticRetrieveStream's refusal wording.

## Evidence
Cause 1 — check agentic-retrieve-stream-incomplete-memory-configuration-rejected, on a MANAGED knowledge base in ACTIVE whose memory-free control stream completes on a single result event:
  request: messages=[{role:user,content:{text:<question>}}], retrievers=[{configuration:{knowledgeBase:{knowledgeBaseId:<kb>}}}], agenticRetrieveConfiguration={foundationModelType:MANAGED}, generateResponse=false, memoryConfiguration={memoryId:<id>} (no sessionBinding, no retrievalConfigs)
  expected: 400 ValidationException, Message == "memoryConfiguration must include at least one of sessionBinding (short-term memory) or retrievalConfigs (long-term memory)."
  actual:   400 ValidationException, Message == "You must specify at least one of the two."
  (status and code matched; the assertion that failed was on the message: AssertionError: the incomplete memoryConfiguration was refused with message 'You must specify at least one of the two.')

Cause 2 — check agentic-retrieve-stream-iteration-ceiling-rejected, on an ingested knowledge base where maxAgentIteration=5 streams to a result carrying the ingested chunk:
  request: same shape with agenticRetrieveConfiguration={maxAgentIteration:6}
  expected: 400 ValidationException, Message == "The max number of agent iterations (6) exceeds the maximum allowed (5)."
  actual:   400 ValidationException, Message == "maxAgentIteration must not exceed 5."
  (AssertionError: maxAgentIteration=6 refusal message was 'maxAgentIteration must not exceed 5.')

Cause 3 — check agentic-retrieve-stream-non-streaming-planner-model-ends-on-validation-event-rejected, after the MANAGED-planner control stream completes on a result:
  request: same, with agenticRetrieveConfiguration={foundationModelType:CUSTOM, foundationModelConfiguration:{type:BEDROCK_FOUNDATION_MODEL, bedrockFoundationModelConfiguration:{modelConfiguration:{modelArn:arn:aws:bedrock:<region>::foundation-model/<embedding-model>}}}}
  expected: stream opens, carries trace events only, then ends on event member validationException with message "An error occurred (ValidationException) when calling the ConverseStream operation: The model is unsupported for streaming."
  actual:   stream ends on validationException with message "An error occurred (ValidationException) when calling the ConverseStream operation: This action doesn't support the model that you provided. Try again with a supported text or chat model."
  (AssertionError: validationException event carried message "...This action doesn't support the model that you provided. Try again with a supported text or chat model.")

In all three the emulator's status, error code and (for cause 3) the error MEMBER and the stream framing are correct; only the message text diverges.

## Steps to Reproduce
1. Build and boot the emulator from the checkout and point a botocore bedrock-agent-runtime client at it.
2. Cause 1: create an IAM role trusted by bedrock.amazonaws.com, create a MANAGED knowledge base (knowledgeBaseConfiguration={type:MANAGED, managedKnowledgeBaseConfiguration:{embeddingModelType:MANAGED}}), wait for ACTIVE. Call agentic_retrieve_stream with messages/retrievers/agenticRetrieveConfiguration={foundationModelType:MANAGED}/generateResponse=False plus memoryConfiguration={"memoryId": "absentMemory-9f8e7d6c5b"}. Read the ClientError: the code is ValidationException and the status 400, but the Message is "You must specify at least one of the two." instead of "memoryConfiguration must include at least one of sessionBinding (short-term memory) or retrievalConfigs (long-term memory)."
3. Cause 2: on a knowledge base with one ingested text document, call agentic_retrieve_stream with agenticRetrieveConfiguration={"maxAgentIteration": 5} (succeeds), then with {"maxAgentIteration": 6}. The refusal's Message is "maxAgentIteration must not exceed 5." instead of "The max number of agent iterations (6) exceeds the maximum allowed (5)."
4. Cause 3: on the same ACTIVE MANAGED knowledge base, call agentic_retrieve_stream with agenticRetrieveConfiguration={"foundationModelType": "CUSTOM", "foundationModelConfiguration": {"type": "BEDROCK_FOUNDATION_MODEL", "bedrockFoundationModelConfiguration": {"modelConfiguration": {"modelArn": "arn:aws:bedrock:<region>::foundation-model/<an embedding model>"}}}} and drain response["stream"]. The stream ends on validationException whose message's inner sentence is "This action doesn't support the model that you provided. Try again with a supported text or chat model." instead of "The model is unsupported for streaming."
5. Re-replay the three checks in trace_ids to confirm.
