Issue-Source: trace-sweep-divergence
Issue-Trace: bedrock-agent-runtime-agentic-retrieve-stream-iteration-bounds
Issue-Step: task#1
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: bedrock-agent-runtime-agentic-retrieve-stream-iteration-bounds
Issue-Shape-Id: com.amazonaws.bedrockagentruntime#AmazonBedrockAgentRunTimeService
Issue-Key: bedrock-agent-runtime|AgenticRetrieveStream|4xx->4xx|$.message
Issue-Key: bedrock-agent-runtime|AgenticRetrieveStream|4xx->4xx|$headers.x-amzn-errortype
Issue-Key: bedrock-agent-runtime|AgenticRetrieveStream|4xx->4xx|status
Issue-Commit: 7987c32adf918fe29b585a06de528d79eeb67076

# bedrock-agent-runtime AgenticRetrieveStream never answers ResourceNotFoundException for an absent knowledgeBaseId

> _Note: this issue was identified against the code base at commit `7987c32adf918fe29b585a06de528d79eeb67076`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
AgenticRetrieveStream

## Description
1 net-new root cause in AgenticRetrieveStream's request resolution.

Cause 1 of 1: a request whose retrievers name a knowledge base that does not exist is not refused as a missing resource — the emulator refuses it on the maxAgentIteration ceiling instead, with a 400 ValidationException, and never resolves the knowledgeBaseId at all.

AWS: AgenticRetrieveStream resolves each retriever's knowledgeBaseId against the account's knowledge bases and, when the id names no knowledge base, answers 404 with the modeled ResourceNotFoundException. Smithy: AgenticRetrieveStream errors include ResourceNotFoundException (errorKind client, httpError 404, doc "The specified resource Amazon Resource Name (ARN) was not found. Check the Amazon Resource Name (ARN) and try your request again."); KnowledgeBaseRetrieverConfiguration$knowledgeBaseId is required, @length max 10, @pattern ^[0-9a-zA-Z]+$ — so a syntactically valid but absent id is a resource-resolution failure, not an input-shape failure. The message text is recorded behavior only: the fixed text "Knowledge Base with id " ... " does not exist", whose single variable part is the knowledgeBaseId taken verbatim from the request's retrievers[].configuration.knowledgeBase.knowledgeBaseId (in the recording, the absent id KBABSENT42). This resolution outranks the maxAgentIteration ceiling: the recorded request carries a maxAgentIteration above the ceiling AND an absent knowledge base, and AWS still answers the 404 rather than the ceiling's ValidationException. Smithy states no maximum for AgenticRetrieveConfiguration$maxAgentIteration (Integer, @range min 0, @default 5), so the ceiling itself is recorded behavior only; Hypothesis: AWS cannot evaluate an iteration ceiling before the retriever it applies to has been resolved, which is why resource resolution comes first.

Emulator: answers 400 with x-amzn-errortype ValidationException and message "maxAgentIteration must not exceed 5." The absent knowledgeBaseId is never looked up, so no ResourceNotFoundException is produced for this operation and the response carries the wrong status (400 instead of 404) and the wrong error class (ValidationException instead of ResourceNotFoundException).

Why: a client that branches on the error class — retry/abort logic, the SDK's ResourceNotFoundException catch block, or a provisioning loop that treats "knowledge base not ready yet" as retryable and a validation error as a permanent bad request — takes the wrong branch, and it is told its iteration setting is at fault when the real fault is a knowledge base that does not exist. Nothing the client can change about maxAgentIteration will reveal the missing resource, so the error is actively misleading rather than merely differently worded.

Fix: AgenticRetrieveStream's handler — resolve every retriever's knowledgeBaseId against state and raise ResourceNotFoundException (404) with the "Knowledge Base with id <knowledgeBaseId> does not exist" message before the request-level configuration checks (the maxAgentIteration ceiling check) run, so resource resolution precedes the ceiling validation.

Note on neighbouring open issues: 20261203T120228Z-bedrock-agent-runtime-agenticretrievestream-refusal-messages-are-emulator.md covers the WORDING of the maxAgentIteration ceiling refusal (it should name the requested value as well as the ceiling) on a request whose knowledge base DOES exist; it does not cover the absent-knowledge-base resolution or the precedence between the two, and the replay reports this fixture step as owned by no open issue. The other three open bedrock-agent-runtime issues cover the flow surface, flow-execution reads and OptimizePrompt.

## Evidence
Fixture bedrock-agent-runtime-agentic-retrieve-stream-iteration-bounds, step task#1 (POST /agenticRetrieveStream, retrievers naming an absent knowledge base id together with a maxAgentIteration above the ceiling):
  expected: HTTP 404, ResourceNotFoundException, $.message == "Knowledge Base with id KBABSENT42 does not exist" (fixed text "Knowledge Base with id " + " does not exist"; KBABSENT42 is the knowledgeBaseId echoed from the request)
  actual:   HTTP 400, $headers.x-amzn-errortype == "ValidationException", $.message == "maxAgentIteration must not exceed 5."
Replay detail, verbatim:
  status: expected 404, got 400
  $.message: value_mismatch (expected 'Knowledge Base with id KBABSENT42 does not exist', got 'maxAgentIteration must not exceed 5.')
  $headers.x-amzn-errortype: shape_mismatch (expected '<shaped-not-asserted>', got 'ValidationException')
Affected steps in the cluster: bedrock-agent-runtime-agentic-retrieve-stream-iteration-bounds#task#1.

## Steps to Reproduce
1. Build and boot the emulator from this checkout and point a bedrock-agent-runtime client at it.
2. Call AgenticRetrieveStream with messages=[{role:user,content:{text:<question>}}], retrievers=[{configuration:{knowledgeBase:{knowledgeBaseId:"KBABSENT42"}}}] where that id names no existing knowledge base, and agenticRetrieveConfiguration={maxAgentIteration:<a value above the service ceiling>}.
3. Observe HTTP 400 with x-amzn-errortype ValidationException and message "maxAgentIteration must not exceed 5." instead of HTTP 404 ResourceNotFoundException with message "Knowledge Base with id KBABSENT42 does not exist".
4. Repeat with a maxAgentIteration inside the ceiling and the same absent knowledgeBaseId: the operation must still answer 404 ResourceNotFoundException naming the id.
5. Re-replay fixture bedrock-agent-runtime-agentic-retrieve-stream-iteration-bounds step task#1 to confirm.
