Issue-Source: trace-sweep-divergence
Issue-Trace: bedrock-agent-runtime-flow-execution-not-found
Issue-Step: task#4
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: bedrock-agent-runtime-flow-execution-not-found bedrock-agent-runtime-list-executions-and-events-unknown-flow
Issue-Shape-Id: com.amazonaws.bedrockagentruntime#AmazonBedrockAgentRunTimeService
Issue-Key: bedrock-agent-runtime|ListFlowExecutions|4xx->2xx|$.message
Issue-Key: bedrock-agent-runtime|ListFlowExecutions|4xx->2xx|$headers.x-amzn-errortype
Issue-Key: bedrock-agent-runtime|ListFlowExecutions|4xx->2xx|status
Issue-Commit: 21c75484a58e512e19cadc7c1778a8846b9cd002

# bedrock-agent-runtime flow-execution reads do not resolve the flow: unknown flowIdentifier answers 200 instead of ResourceNotFoundException

> _Note: this issue was identified against the code base at commit `21c75484a58e512e19cadc7c1778a8846b9cd002`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListFlowExecutions

## Description
1 net-new cause.

Cause 1 of 1: the flow-execution listing path never resolves the `flowIdentifier` path label against service state, so a request naming a flow that does not exist is served as an empty successful page instead of a modeled 404.

AWS: Smithy: `ListFlowExecutions` is `GET /flows/{flowIdentifier}/executions` with `flowIdentifier` an `@required` `@httpLabel`; its modeled errors include `ResourceNotFoundException` (errorKind client, httpError 404), documented as "The specified resource Amazon Resource Name (ARN) was not found. Check the Amazon Resource Name (ARN) and try your request again." The operation's output has `flowExecutionSummaries` `@required`, i.e. an empty list is the legitimate answer only for a flow that EXISTS and has no executions. AWS therefore resolves the flow (and the optional `flowAliasIdentifier`) BEFORE it reads the execution index, and fails a syntactically valid but unknown identifier with HTTP 404 `ResourceNotFoundException`. Recorded response for that case: status 400-class 404, error code `ResourceNotFoundException`, body `$.message` = `Resource not found, type: Flow`, and header `x-amzn-errortype` = `ResourceNotFoundException:http://internal.amazon.com/coral/com.amazon.bedrock.agent.runtimeservice/`. In that message the fixed text is `Resource not found, type: ` and the only variable part is the resource-type token that follows it (`Flow` here, taken from the kind of resource the request's identifier addresses); no id, name or timestamp from the request appears in it, so the message must not be built by interpolating the recorded identifier.

Emulator: the request is accepted and answered HTTP 200 with a body carrying no `message` and no `x-amzn-errortype` header. Replay reports `status: expected 404, got 200`, `$.message: missing (expected 'Resource not found, type: Flow', got None)` and `$headers.x-amzn-errortype: missing (expected 'ResourceNotFoundException:http://internal.amazon.com/coral/com.amazon.bedrock.agent.runtimeservice/', got None)`. The same cluster covers the follow-on listing step of an unknown flow, so the whole unknown-flow read path is affected, not one call.

Why: a client cannot distinguish "this flow does not exist" from "this flow has no executions yet". Error handling keyed on `ResourceNotFoundException` never fires, so a typo'd or deleted flow identifier silently yields an empty page: polling loops report zero executions and terminate as success, and code that creates-then-lists to confirm a flow is reachable gets a false positive. Because the status is 200, SDK retry/except paths and `botocore` error classes are bypassed entirely.

Fix: the operation's handler plus its state lookup — resolve `flowIdentifier` (and `flowAliasIdentifier` when supplied) in the service state at the top of the handler, before any execution-index read, and return the modeled `ResourceNotFoundException` (404, `x-amzn-errortype` set to the shape name with the service's coral namespace suffix, `message` = `Resource not found, type: <ResourceType>`) when it resolves to nothing. The existing open issue `20261127T134743Z-bedrock-agent-runtime-listflowexecutions-stub.md` asks only that `ListFlowExecutions` be implemented at all and does not cover this lookup ordering; the operation now answers (no stub refusal was replayed), so this fidelity gap is net-new and must be closed in addition to it.

Traces: `bedrock-agent-runtime-flow-execution-not-found#task#4`, `bedrock-agent-runtime-list-executions-and-events-unknown-flow#task#1`, `bedrock-agent-runtime-list-executions-and-events-unknown-flow#task#2` (one cluster, same root cause).

## Evidence
Fixture bedrock-agent-runtime-flow-execution-not-found, step task#4 (operation ListFlowExecutions), cluster key `service=bedrock-agent-runtime|ListFlowExecutions|status=404->200|keys=$.message,$headers.x-amzn-errortype,status`.

Expected (AWS, recorded): HTTP 404; `x-amzn-errortype: ResourceNotFoundException:http://internal.amazon.com/coral/com.amazon.bedrock.agent.runtimeservice/`; body `{"message": "Resource not found, type: Flow"}`.

Actual (emulator): HTTP 200; no `x-amzn-errortype` header; body with no `message` member (an empty/successful listing page).

Replay detail verbatim:
  status: expected 404, got 200
  $.message: missing (expected 'Resource not found, type: Flow', got None)
  $headers.x-amzn-errortype: missing (expected 'ResourceNotFoundException:http://internal.amazon.com/coral/com.amazon.bedrock.agent.runtimeservice/', got None)

Also affected by the same cause: bedrock-agent-runtime-list-executions-and-events-unknown-flow#task#1 and #task#2 (affected_count 3).

Model evidence: Smithy ListFlowExecutions — http {method: GET, uri: /flows/{flowIdentifier}/executions, code: 200}; input member flowIdentifier (required, httpLabel, length max 2048, pattern ^(arn:aws:bedrock:...:flow/[0-9a-zA-Z]{10})|([0-9a-zA-Z]{10})$); errors include ResourceNotFoundException (client, httpError 404); output member flowExecutionSummaries required.

## Steps to Reproduce
1. Boot the bedrock-agent-runtime emulator from this checkout.
2. Replay fixture `bedrock-agent-runtime-flow-execution-not-found` and observe step `task#4`: call ListFlowExecutions with a syntactically valid flowIdentifier that was never created in the emulator's state.
3. Observe HTTP 200 with an empty flowExecutionSummaries page, no `message` and no `x-amzn-errortype` header, where AWS answers HTTP 404 ResourceNotFoundException with message `Resource not found, type: Flow`.
4. Replay `bedrock-agent-runtime-list-executions-and-events-unknown-flow` steps `task#1` and `task#2` for the same divergence on the unknown-flow listing path.
