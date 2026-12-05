Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: bedrock-agent-runtime.start-flow-execution-unknown-input-node-rejected
Issue-Shape-Id: com.amazonaws.bedrockagentruntime#AmazonBedrockAgentRunTimeService
Issue-Key: bedrock-agent-runtime.start-flow-execution-unknown-input-node-rejected|run#20|AssertionError|assert got == expected, (
Issue-Commit: ed08be4c77cd38d0a107ed70a4e21e4872583bd8

# bedrock-agent-runtime StartFlowExecution answers DependencyFailedException for an input addressed to a node the flow lacks, instead of the ValidationException naming the flow's input node

> _Note: this issue was identified against the code base at commit `ed08be4c77cd38d0a107ed70a4e21e4872583bd8`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StartFlowExecution

## Description
One net-new root cause.

Cause 1 of 1: StartFlowExecution does not validate `inputs[].nodeName` against the executed flow version's input node, and refuses the request with the wrong error class and a generic, emulator-authored message.
Failing check ids: bedrock-agent-runtime.start-flow-execution-unknown-input-node-rejected

AWS: StartFlowExecution takes `inputs` (Smithy: StartFlowExecutionRequest.inputs, required, list @length min 1 max 1) whose single member addresses a node of the flow version resolved through `flowAliasIdentifier`. When that nodeName is not the flow version's input node, AWS refuses the call before any execution is created with ValidationException (Smithy: StartFlowExecution errors include ValidationException, errorKind client, httpError 400) and the message — recorded behavior, this exact wording is what the recording shows — "Node 'Elsewhere' is not the flow input node of the flow version being executed. Provide 'Entry'." In that message the fixed text is "Node '" … "' is not the flow input node of the flow version being executed. Provide '" … "'."; the first variable part is the rejected `inputs[0].nodeName` taken verbatim from the request, and the second is the name of the Input-type node of the flow version being executed, taken from the emulator's stored flow definition (here the node named "Entry"). No execution is started: the alias afterwards lists only executions from accepted calls.
Smithy also models DependencyFailedException (errorKind client, httpError 424) on this operation, but that error is for a failed downstream dependency of the flow, not for a malformed/mis-addressed input.

Emulator: the same request is refused with error code 'DependencyFailedException' and the message 'There was an issue with a dependency. Check the resource configurations and retry the request.' — the generic sentence of the DependencyFailedException shape, carrying none of the request's or the flow's values. So the emulator never performs the input-node check at all; it surfaces a dependency failure for what is a request-validation problem.

Why: a client that distinguishes its own bad request (400 ValidationException — fix the nodeName, do not retry) from an upstream dependency fault (424 DependencyFailedException — retryable, "check the resource configurations") takes the wrong branch: SDK retry/error-handling policies treat this as a transient dependency problem and retry a request that can never succeed, and the operator is given no indication of which node name was wrong or which node the flow actually accepts. Any test or tool asserting the documented refusal fails against the emulator.

Fix: StartFlowExecution's request validation in the bedrock-agent-runtime handler — resolve the flow version behind `flowAliasIdentifier`, look up the node named by `inputs[0].nodeName` in that version's definition, and when it is not the version's Input node return ValidationException (HTTP 400) with the message template above, filling the rejected node name from the request and the input node's name from the stored definition; no flow execution may be created on that path. The generic DependencyFailedException must be reserved for genuine dependency failures.

Traces: bedrock-agent-runtime.start-flow-execution-unknown-input-node-rejected — creates a two-node passthrough flow (Input node "Entry" -> Output node "Exit"), prepares it, versions it, creates an alias, then calls StartFlowExecution with inputs=[{nodeName: "Elsewhere", nodeOutputName: "document", content: {document: <nonce>}}]; the assertion at line 169 of the check reports got ('DependencyFailedException', 'There was an issue with a dependency. Check the resource configurations and retry the request.') where ('ValidationException', "Node 'Elsewhere' is not the flow input node of the flow version being executed. Provide 'Entry'.") was expected.

## Evidence
Check bedrock-agent-runtime.start-flow-execution-unknown-input-node-rejected [mismatch]:

Expected (AWS): HTTP 400, code ValidationException, message
  "Node 'Elsewhere' is not the flow input node of the flow version being executed. Provide 'Entry'."
  (fixed text = "Node '…' is not the flow input node of the flow version being executed. Provide '…'."; variables = the request's inputs[0].nodeName, and the Input node name of the executed flow version)

Actual (emulator): HTTP 424, code DependencyFailedException, message
  "There was an issue with a dependency. Check the resource configurations and retry the request."

Assertion text from the replay:
  AssertionError: an input addressed to a node the flow lacks must be refused; got ('DependencyFailedException', 'There was an issue with a dependency. Check the resource configurations and retry the request.')

Model: StartFlowExecution (POST /flows/{flowIdentifier}/aliases/{flowAliasIdentifier}/executions) models ValidationException (client, 400) and DependencyFailedException (client, 424); inputs is required with @length min 1 max 1.

## Steps to Reproduce
1. iam.create_role with a bedrock.amazonaws.com trust policy; use its ARN as the flow execution role.
2. bedrock-agent CreateFlow with a passthrough definition: node "Entry" (type Input, output "document"/String) connected to node "Exit" (type Output, input "document"/String, expression $.data).
3. bedrock-agent PrepareFlow, wait for status Prepared, CreateFlowVersion, CreateFlowAlias routing to that version.
4. bedrock-agent-runtime StartFlowExecution(flowIdentifier=<flow id>, flowAliasIdentifier=<alias id>, inputs=[{"nodeName": "Elsewhere", "nodeOutputName": "document", "content": {"document": "<any text>"}}]).
5. Observe the refusal: the emulator answers DependencyFailedException with the generic dependency sentence; AWS answers ValidationException "Node 'Elsewhere' is not the flow input node of the flow version being executed. Provide 'Entry'."
6. Re-run the same call with nodeName="Entry" to confirm the flow itself executes and Succeeds, and that ListFlowExecutions lists only that accepted execution.
