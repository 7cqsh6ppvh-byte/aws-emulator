Issue-Source: trace-sweep-divergence
Issue-Trace: bedrock-agent-retrieval-instruction-input-refusals
Issue-Step: task#1
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: bedrock-agent-retrieval-instruction-input-refusals
Issue-Shape-Id: com.amazonaws.bedrockagent#AmazonBedrockAgentBuildTimeLambda
Issue-Key: bedrock-agent|GetRetrievalInstruction|4xx->4xx|$.message
Issue-Commit: b472db540629d64607fec62b6a1b6d3045ec215b

# GetRetrievalInstruction ResourceNotFoundException message is emulator-authored, not AWS wording

> _Note: this issue was identified against the code base at commit `b472db540629d64607fec62b6a1b6d3045ec215b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetRetrievalInstruction

## Description
One cause.

Cause 1 of 1: GetRetrievalInstruction returns the correct 404 status and error type for a retrieval-instruction id that does not exist, but the `message` field carries emulator-authored generic text instead of the message AWS words for this error class.

AWS: Smithy model services/service-com-amazonaws-bedrockagent-amazonbedrockagentbuildtimelambda — GetRetrievalInstruction, HTTP GET /retrievalinstructions/{retrievalInstructionId}, input member retrievalInstructionId is @httpLabel, @required, @length(min 10, max 10), @pattern ^[a-z0-9]{10}$; modeled error ResourceNotFoundException (errorKind client, httpError 404, doc: "The specified resource Amazon Resource Name (ARN) was not found. Check the Amazon Resource Name (ARN) and try your request again."). The model does not fix the message string, so the message requirement is recorded behavior only: the recorded AWS response for a non-existent retrieval instruction is status 404 with message 'Retrieval instruction zzzzzzzzz0 was not found in this account.' In that message the FIXED text is "Retrieval instruction " + " was not found in this account."; the only VARIABLE part is the retrievalInstructionId, taken verbatim from the request's {retrievalInstructionId} path label (zzzzzzzzz0 is just this recording's value and must not be hard-coded).

Emulator: returns status 404 (correct) with message "Couldn't perform GetRetrievalInstruction operation. Failed to retrieve resource type RetrievalInstruction because it doesn't exist. Check the resource ID and retry your request." This is a generic per-operation template: it names the operation and an internal resource-type label, and it never echoes the requested retrievalInstructionId at all.

Why: clients and test suites that assert on the not-found message, or that parse the missing id out of it for logging/retry decisions, see neither the AWS phrasing nor the id they asked for. Because the emulator's text is operation-and-type shaped rather than resource-and-id shaped, no amount of substring matching against the AWS wording succeeds, and the id is unrecoverable from the error body — the caller must re-derive it from its own request. Error-message assertions that pass against AWS fail against the emulator even though status and error type match.

Fix: the GetRetrievalInstruction handler's not-found path in the bedrock-agent service crate — where the ResourceNotFoundException is constructed. It must build the message from the AWS template, interpolating the retrievalInstructionId from the request path label instead of emitting the shared generic "Couldn't perform <Operation> operation..." string. If that generic builder is shared across bedrock-agent operations, this operation needs its own resource-specific message.

Traces: bedrock-agent-retrieval-instruction-input-refusals#task#1 (expected 404 message 'Retrieval instruction <retrievalInstructionId> was not found in this account.', got the generic "Couldn't perform GetRetrievalInstruction operation..." text).

## Evidence
Fixture bedrock-agent-retrieval-instruction-input-refusals, step task#1, operation GetRetrievalInstruction, verdict mismatch.

Status: expected 404, actual 404 (matches).

$.message: value_mismatch
  Expected (AWS): 'Retrieval instruction zzzzzzzzz0 was not found in this account.'
  Actual (emulator): "Couldn't perform GetRetrievalInstruction operation. Failed to retrieve resource type RetrievalInstruction because it doesn't exist. Check the resource ID and retry your request."

Error class: ResourceNotFoundException (modeled httpError 404 on GetRetrievalInstruction).

Message-template breakdown — fixed text: "Retrieval instruction " ... " was not found in this account."; variable: the retrievalInstructionId echoed from the request's {retrievalInstructionId} @httpLabel (here zzzzzzzzz0, a per-recording value). The emulator's message contains no variable part at all.

No open issue covers this step: the replay cluster reports owned_by = [] and stub_path = "", and list_existing_issues finds no issue mentioning RetrievalInstruction.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the wire corpus (replay_wire_corpus).
2. Fixture bedrock-agent-retrieval-instruction-input-refusals, step task#1: call bedrock-agent GetRetrievalInstruction with GET /retrievalinstructions/<id> for a syntactically valid but non-existent 10-char lowercase-alphanumeric retrievalInstructionId (the recording uses zzzzzzzzz0).
3. Observe the response is 404 ResourceNotFoundException as expected, then read $.message.
4. Expected the AWS wording 'Retrieval instruction <requested id> was not found in this account.'; the emulator instead returns "Couldn't perform GetRetrievalInstruction operation. Failed to retrieve resource type RetrievalInstruction because it doesn't exist. Check the resource ID and retry your request.", which omits the requested id entirely.
