Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: apigateway__bedrock-agentcore__bedrock-agentcore-control.gateway-rest-stage-target-method-outside-role-policy-call-rejected
Issue-Key: apigateway__bedrock-agentcore__bedrock-agentcore-control.gateway-rest-stage-target-method-outside-role-policy-call-rejected|run#45|AssertionError|assert text.startswith(prefix), f"the tool error does not relay a 403: {text[:120]!r}"
Issue-Commit: c42619e9f8ab4905843dd9715713918d40702fb4

# AgentCore gateway REST-stage target: the relayed 403 tool error uses a non-AWS prefix and the invoking session is not the gateway's invocation session (2 causes)

> _Note: this issue was identified against the code base at commit `c42619e9f8ab4905843dd9715713918d40702fb4`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
InvokeGateway (MCP tools/call on an AWS::ApiGateway REST stage target)

## Description
An AgentCore gateway target of type `mcp.apiGateway` with `credentialProviderConfigurations=[{credentialProviderType: GATEWAY_IAM_ROLE}]` (Smithy: bedrock-agentcore-control `ApiGatewayTargetConfiguration` {restApiId, stage, apiGatewayToolConfiguration}; `CredentialProviderType` enum includes GATEWAY_IAM_ROLE) calls the REST stage as the gateway's role. When the role's identity-based policy does not allow `execute-api:Invoke` on the method being called, execute-api answers 403 and the gateway relays that failure back through MCP as a tool error (`result.isError == true`). Two distinct things diverge on that relay path. Both are grounded in the single failing check apigateway__bedrock-agentcore__bedrock-agentcore-control.gateway-rest-stage-target-method-outside-role-policy-call-rejected; cause 1 is the assertion that fires, cause 2 is visible in the same recorded text and will still fail once cause 1 is fixed.

Cause 1 of 2 — the relayed tool-error text does not use AWS's wording for an upstream HTTP failure.
AWS: recorded behavior only (the MCP tool-error text is not in the Smithy model). The recording shows the gateway relaying an upstream REST-stage failure as the fixed text `Client error: API request failed with status: <status> - ` immediately followed by the upstream response body verbatim. The fixed part is `Client error: API request failed with status: `, ` - `; the only variable parts are the upstream HTTP status (here 403) and the upstream body.
Emulator: the text starts with `403 Forbidden: ` and then the body, i.e. `403 Forbidden: {"Message":"User: arn:aws:sts::<account>:assumed-role/<role>/<session> is not authorized to perform: execute-api:Invoke on resource: ..."}`. The status code and the reason phrase replace AWS's fixed prefix entirely.
Why: a client (or an agent) that parses the tool error to recover the upstream status and the JSON body — exactly what the `Client error: API request failed with status: N - ` prefix is for — cannot split the emulator's text at all, so an authorization failure of a gateway target is indistinguishable from any other tool error. The surrounding assertions about WHICH principal and WHICH resource were denied are unreachable.
Fix: the AgentCore gateway data-plane tool-invocation path that wraps a non-2xx response from an `mcp.apiGateway` target into an MCP tool error (the gateway target invoker/relay, not the apigateway execute-api handler — the 403 body itself already has AWS's shape).
Traces: apigateway__bedrock-agentcore__bedrock-agentcore-control.gateway-rest-stage-target-method-outside-role-policy-call-rejected.

Cause 2 of 2 — the gateway invokes the target under the wrong assumed-role session name, so the denied principal is not the gateway's invocation session.
AWS: recorded behavior only. The recording shows the gateway calling the REST stage as `arn:aws:sts::<account>:assumed-role/<gateway role name>/gateway-session-invocation` — the role name is the gateway's `roleArn` role and the session-name component is the fixed literal `gateway-session-invocation`.
Emulator: the denied principal in the relayed 403 body is `arn:aws:sts::<account>:assumed-role/<gateway role name>/BedrockAgentCo…` — the role name is right but the session name is an emulator-chosen `BedrockAgentCo…` value, not `gateway-session-invocation`. (Only the first 120 characters of the text are in the replay output, so the full session name is truncated there; what is shown already cannot be `gateway-session-invocation`.)
Why: the assumed-role session name is part of the caller identity that appears in execute-api denials, CloudTrail and any policy condition keyed on the session; a client reading the denial cannot tell that the call came from the gateway's invocation session, and policies or assertions written against `.../gateway-session-invocation` do not match.
Fix: the AssumeRole call the AgentCore gateway makes for a GATEWAY_IAM_ROLE credential provider before invoking a target (the gateway's credential-provider/role-assumption component), which must use the fixed session name `gateway-session-invocation`.
Traces: apigateway__bedrock-agentcore__bedrock-agentcore-control.gateway-rest-stage-target-method-outside-role-policy-call-rejected.

Note: no open issue covers this path. The nearest ones are 20261025T022656Z-bedrock-agentcore-lambda-s3-an-agentcore-gateway-mcp.md (a Lambda target that is never executed) and 20261102T055559Z-bedrock-agentcore-control-creategateway-and-getgateway-gateway-representation-diverges-gatewayurl-carries.md (the gatewayUrl representation); neither concerns the REST-stage target's relayed 403 text or the role session name.

## Evidence
Check: apigateway__bedrock-agentcore__bedrock-agentcore-control.gateway-rest-stage-target-method-outside-role-policy-call-rejected [mismatch]

The positive control passes: the gateway lists both tools (`records___readOpen`, `records___readGuarded`) and serves `records___readOpen` while the role's inline policy grants `execute-api:Invoke` on `.../edge/GET/open` only — so the role is assumed, effective, and scoped.

Cause 1 — expected vs actual tool-error text for the ungranted method:
  expected prefix: 'Client error: API request failed with status: 403 - '
  actual text:     '403 Forbidden: {"Message":"User: arn:aws:sts::000000000000:assumed-role/sim2real-xsvc-aclrole2346c8e8ad7f/BedrockAgentCo…'
  assertion: AssertionError: the tool error does not relay a 403: '403 Forbidden: {"Message":"User: arn:aws:sts::000000000000:assumed-role/sim2real-xsvc-aclrole2346c8e8ad7f/BedrockAgentCo'
(`403 Forbidden: ` is the emulator's own fixed text; `{"Message":...}` is the upstream body. The account id, role name and api id in the actual text are per-run values, not requirements.)

Cause 2 — expected vs actual denied principal inside the relayed body:
  expected: arn:<partition>:sts::<account>:assumed-role/<gateway role name>/gateway-session-invocation
  actual:   arn:aws:sts::<account>:assumed-role/<gateway role name>/BedrockAgentCo…  (session-name component is not `gateway-session-invocation`)
The body's message text itself is otherwise AWS-shaped: fixed text `User: `, ` is not authorized to perform: execute-api:Invoke on resource: `, ` because no identity-based policy allows the execute-api:Invoke action`, with the principal ARN and the method ARN (`arn:<partition>:execute-api:<region>:<account>:<api-id>/<stage>/<verb>/<path>`) taken from the caller and the request.

## Steps to Reproduce
1. apigateway: CreateRestApi (REGIONAL), add resources `open` and `guarded`, give each a `GET` method with authorizationType=AWS_IAM and operationName `readOpen`/`readGuarded`, back both with MOCK integrations returning a JSON body, then CreateDeployment to stage `edge`.
2. iam: CreateRole trusting `bedrock-agentcore.amazonaws.com` (sts:AssumeRole, condition aws:SourceAccount = the account), then PutRolePolicy granting `execute-api:Invoke` on `arn:<partition>:execute-api:<region>:<account>:<api-id>/edge/GET/open` ONLY.
3. bedrock-agentcore-control: CreateGateway with that roleArn, authorizerType=AWS_IAM, exceptionLevel=DEBUG; wait for status READY.
4. bedrock-agentcore-control: CreateGatewayTarget with targetConfiguration.mcp.apiGateway = {restApiId, stage: 'edge', apiGatewayToolConfiguration.toolFilters = [{/open, [GET]}, {/guarded, [GET]}]} and credentialProviderConfigurations=[{credentialProviderType: 'GATEWAY_IAM_ROLE'}]; wait for target status READY.
5. POST a SigV4-signed (service `bedrock-agentcore`) JSON-RPC `tools/list` to <gatewayUrl>/mcp — both tools are advertised.
6. POST `tools/call` for `records___readOpen` — served (positive control).
7. POST `tools/call` for `records___readGuarded` (the method the role may NOT invoke). The reply has result.isError == true; read result.content[0].text.
   Cause 1: the text begins with `403 Forbidden: ` instead of `Client error: API request failed with status: 403 - `.
   Cause 2: parse the JSON after the prefix; its `Message` names the denied principal, whose assumed-role session name is an emulator value beginning `BedrockAgentCo` instead of `gateway-session-invocation`.
8. PutRolePolicy again granting both `/open` and `/guarded`, then re-call `records___readGuarded` — it is served, confirming the refusal in step 7 was the policy scope and not an unrelated failure.
