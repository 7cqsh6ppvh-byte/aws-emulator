Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: bedrock-agentcore__stepfunctions.gateway-connector-target-rejects-an-operation-outside-the-connector
Issue-Key: bedrock-agentcore__stepfunctions.gateway-connector-target-rejects-an-operation-outside-the-connector|run#11|AssertionError|assert (code, message) == ("ValidationException", expected), f"refusal answered {(code, message)!r}"
Issue-Commit: 41a37a33275e51a59c8990b41953ba07fd79f05e

# bedrock-agentcore: CreateGatewayTarget's refusal of a connector configuration the connector does not expose is emulator-authored prose instead of AWS's 'Connector target validation failed: Configuration '<name>': not found in connector.'

> _Note: this issue was identified against the code base at commit `41a37a33275e51a59c8990b41953ba07fd79f05e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateGatewayTarget

## Description
Cause 1 of 1: a CreateGatewayTarget whose MCP connector target configuration names an operation the connector does not expose is refused with the right error code but a completely reworded message. Failing check: bedrock-agentcore__stepfunctions.gateway-connector-target-rejects-an-operation-outside-the-connector.

AWS: Smithy (com-amazonaws-bedrockagentcorecontrol-amazonbedrockagentcorecontrol): CreateGatewayTarget POST /gateways/{gatewayIdentifier}/targets/, success code 202, modeled errors include ValidationException (httpError 400); targetConfiguration is required and its mcp.connector.source.connectorId selects the connector whose exposed operations the mcp.connector.configurations[].name values must name. The model does not spell the message text out, so for the wording this is recorded behavior only: AWS refuses with ValidationException and the message `Connector target validation failed: Configuration '<configuration name>': not found in connector.` The fixed text is `Connector target validation failed: Configuration '` + `': not found in connector.`; the only variable part is the offending `mcp.connector.configurations[].name` value copied verbatim from the request (in the recorded run that value was the Step Functions operation name the connector does not expose). AWS also leaves no target behind: a subsequent ListGatewayTargets for the gateway returns an empty items list.

Emulator: the code is right (ValidationException) but the message is emulator-authored prose keyed on the connector id and tool name instead of the configuration member: it answers `Connector states does not provide a tool named UpdateStateMachine. Verify the tool name is one the connector provides and retry.` That names the connector (`states`) and a 'tool', uses a two-sentence remediation form AWS does not use for this error, and omits the `Connector target validation failed: Configuration '...': not found in connector.` template entirely. Because the check asserts on the (code, message) pair, it stops at this message and the rest of the scenario (no target left behind; the same target with an exposed operation becoming the tool `<target>___DescribeStateMachine` over MCP tools/list) is never graded, so those may diverge too.

Why: a client that classifies this refusal — a gateway-provisioning tool, an IaC provider, or a test that pins AWS's message — cannot match it. The message is the only place the offending configuration entry is identified, and the emulator's wording identifies a 'tool' on a connector instead of the configuration whose name was rejected, so an operator fixing a multi-configuration target is pointed at the wrong element of the request.

Fix: the CreateGatewayTarget validation path for MCP connector targets in the bedrock-agentcore-control handler — the connector-configuration name check must raise ValidationException with AWS's `Connector target validation failed: Configuration '<name>': not found in connector.` template, filling <name> from the rejected mcp.connector.configurations[].name of the request, and must leave no target recorded in state.

Traces: bedrock-agentcore__stepfunctions.gateway-connector-target-rejects-an-operation-outside-the-connector.

## Evidence
Expected (AWS): ClientError with Error.Code == "ValidationException" and Error.Message == "Connector target validation failed: Configuration '<rejected configuration name>': not found in connector." (HTTP 400), followed by ListGatewayTargets returning no items.
Actual (emulator): Error.Code == "ValidationException" (correct) but Error.Message == "Connector states does not provide a tool named UpdateStateMachine. Verify the tool name is one the connector provides and retry."
Assertion from the replay: `AssertionError: refusal answered ('ValidationException', 'Connector states does not provide a tool named UpdateStateMachine. Verify the tool name is one the connector provides and retry.')` at check line 295, where the expected value is `f"Connector target validation failed: Configuration '{_FOREIGN}': not found in connector."`.

## Steps to Reproduce
1. CreateRole for states.amazonaws.com and CreateStateMachine (STANDARD, single Pass state) to get a state machine ARN.
2. CreateRole for bedrock-agentcore.amazonaws.com granting states:DescribeStateMachine on that ARN; CreateGateway with protocolType=MCP, authorizerType=AWS_IAM; wait for READY.
3. CreateGatewayTarget on that gateway with targetConfiguration={"mcp":{"connector":{"source":{"connectorId":"states"},"configurations":[{"name":"UpdateStateMachine","parameterValues":{"stateMachineArn":<arn>}}]}}} and credentialProviderConfigurations=[{"credentialProviderType":"GATEWAY_IAM_ROLE"}] — i.e. a configuration naming an operation the 'states' connector does not expose.
4. Observe the ValidationException message: it is the emulator's two-sentence connector/tool prose, not AWS's "Connector target validation failed: Configuration 'UpdateStateMachine': not found in connector."
5. Re-replay the check in trace_ids to confirm the fix (it also then grades the no-target-left-behind and the DescribeStateMachine tool exposure assertions that follow).
