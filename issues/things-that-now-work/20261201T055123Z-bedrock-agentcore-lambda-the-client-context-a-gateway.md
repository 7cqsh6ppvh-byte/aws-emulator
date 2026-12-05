Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: bedrock-agentcore__lambda.gateway-tools-call-by-unqualified-lambda-tool-name-rejected
Issue-Key: bedrock-agentcore__lambda.gateway-tools-call-by-unqualified-lambda-tool-name-rejected|run#28|AssertionError|assert tags_now[ok_key] == qualified, (
Issue-Commit: c42619e9f8ab4905843dd9715713918d40702fb4

# bedrock-agentcore__lambda: the client context a gateway passes to a Lambda target carries the bare tool name in bedrockAgentCoreToolName instead of <target>___<tool>

> _Note: this issue was identified against the code base at commit `c42619e9f8ab4905843dd9715713918d40702fb4`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
tools/call

## Description
Cause 1 of 1: when a gateway invokes a Lambda target for a tools/call, the Lambda client context's custom value `bedrockAgentCoreToolName` is the unqualified tool name from the target's tool schema rather than the target-qualified name the gateway advertises and the caller invoked.
AWS: recorded behavior only — the gateway MCP JSON-RPC surface is not a modeled Smithy operation. The recording shows that a Lambda target's tools are advertised and callable only as `<targetName>___<toolName>`, and that the gateway invokes the function with the tool arguments as the event and a client context whose custom map carries `bedrockAgentCoreToolName` = that same qualified name (fixed separator `___`; the variable parts are the target name from CreateGatewayTarget and the tool name from its inlinePayload schema).
Emulator: the function observes `bedrockAgentCoreToolName` = the bare tool name (`describeParcel`) where the qualified name (`<target>___describeParcel`) was invoked. The rest of this check now passes: the bare-name tools/call is refused with JSON-RPC (-32602, 'Unknown tool: <tool>') and never runs the function, and the qualified call does reach it — only the delivered tool name diverges.
Why: a Lambda target that dispatches on, logs, or authorizes by the delivered tool name cannot tell which gateway target routed the call, and a function serving several targets' identically-named tools cannot disambiguate them; code that splits the name on `___` sees no separator.
Fix: the client-context construction in the gateway data plane's Lambda-target invocation path (it must pass the qualified `<target>___<tool>` name, not the schema's bare tool name).
Traces: bedrock-agentcore__lambda.gateway-tools-call-by-unqualified-lambda-tool-name-rejected.

Related open issue: 20261127T140224Z-bedrock-agentcore-lambda-10-causes-code-based-evaluators.md, whose Cause 4 describes the same unqualified-tool-name defect alongside the missing gateway/target/message client-context values. That issue's replay key for this check is bound to its earlier (-32602 unknown-tool message) assertion, which now passes, so this check is no longer covered by it and is filed here; a fixer closing Cause 4 of that issue should re-replay this check too.

## Evidence
Check bedrock-agentcore__lambda.gateway-tools-call-by-unqualified-lambda-tool-name-rejected (verdict: mismatch).

The target function tags itself on every invocation with `seen-<parcelRef>` = the `bedrockAgentCoreToolName` it observed in its client context. After the qualified tools/call succeeds:

actual:   ListTags shows `seen-q<marker>` = 'describeParcel'
expected: ListTags shows `seen-q<marker>` = '<targetName>___describeParcel'

(The marker and the generated target-name suffix are per-run values; the requirement is that the delivered name equals the qualified name the caller used.)

Earlier assertions in the same check pass: the bare-name tools/call answers JSON-RPC error (-32602, 'Unknown tool: describeParcel') and leaves no invocation tag, and the qualified call returns a non-error result.

## Steps to Reproduce
1. iam + lambda: create an execution role (lambda.amazonaws.com trust, lambda:TagResource on the function) and a python3.13 function whose handler tags itself with the `bedrockAgentCoreToolName` value from `context.client_context.custom`; wait for State Active.
2. iam: create a gateway role trusted by bedrock-agentcore.amazonaws.com with lambda:InvokeFunction on that function.
3. bedrock-agentcore-control: CreateGateway (protocolType MCP, authorizerType AWS_IAM) with that role; CreateGatewayTarget named e.g. `parcels<suffix>` with targetConfiguration.mcp.lambda = {lambdaArn, toolSchema.inlinePayload: [{name: describeParcel, ...}]} and credentialProviderConfigurations = [{credentialProviderType: GATEWAY_IAM_ROLE}]; wait for READY.
4. POST a SigV4-signed JSON-RPC `tools/call` to `<gatewayUrl>/mcp` with name `<targetName>___describeParcel`.
5. lambda ListTags on the function: the recorded `bedrockAgentCoreToolName` is `describeParcel`, not `<targetName>___describeParcel`.
