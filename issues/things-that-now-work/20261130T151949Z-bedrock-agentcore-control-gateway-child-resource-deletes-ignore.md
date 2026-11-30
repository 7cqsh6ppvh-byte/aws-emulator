Issue-Source: trace-sweep-divergence
Issue-Trace: bedrock-agentcore-control-gateway-rule-routing-workflow
Issue-Step: task#4
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: bedrock-agentcore-control-gateway-rule-routing-workflow bedrock-agentcore-control-gateway-target-workflow
Issue-Shape-Id: com.amazonaws.bedrockagentcorecontrol#AmazonBedrockAgentCoreControl
Issue-Key: bedrock-agentcore-control|DeleteGatewayRule|4xx->4xx|$.message
Issue-Key: bedrock-agentcore-control|DeleteGatewayRule|4xx->4xx|$headers.x-amzn-errortype
Issue-Key: bedrock-agentcore-control|DeleteGatewayRule|4xx->4xx|status
Issue-Key: bedrock-agentcore-control|DeleteGatewayTarget|4xx->4xx|$.message
Issue-Key: bedrock-agentcore-control|DeleteGatewayTarget|4xx->4xx|$headers.x-amzn-errortype
Issue-Key: bedrock-agentcore-control|DeleteGatewayTarget|4xx->4xx|status
Issue-Commit: 269c7b218973f10c2b9eec0c7ac3d8f9c7998453

# bedrock-agentcore-control: gateway child-resource deletes ignore the parent gateway's non-READY state and answer 404 ResourceNotFoundException instead of 400 ValidationException

> _Note: this issue was identified against the code base at commit `269c7b218973f10c2b9eec0c7ac3d8f9c7998453`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DeleteGatewayRule

## Description
Two causes, one shared fault: when a gateway is still CREATING, AWS refuses a delete of one of its child resources (rule, target) as a state-precondition failure (400 ValidationException), naming the gateway and its current status. The emulator skips that precondition entirely, goes straight to resolving the child id, fails to find it, and answers 404 ResourceNotFoundException. So the whole class of "parent gateway not READY" refusals is reported to clients as a missing child resource.

Cause 1 of 2: DeleteGatewayRule on a gateway in CREATING status (fixture bedrock-agentcore-control-gateway-rule-routing-workflow, step task#4).
AWS: Smithy: DeleteGatewayRule DELETE /gateways/{gatewayIdentifier}/rules/{ruleId}, success 202, modeled errors include ValidationException (httpError 400) and ResourceNotFoundException (httpError 404). Recorded behavior: the gateway's state is checked FIRST and the request is refused 400 with x-amzn-errortype: ValidationException and message "Gateway <gatewayIdentifier> is not in READY state. Current status: <Status>". Fixed text of that message is "Gateway " ... " is not in READY state. Current status: "; the variable parts are the gatewayIdentifier taken from the request URI label and the gateway's current lifecycle status taken from emulator state, rendered in AWS's capitalised form (e.g. Creating).
Emulator: answers 404 with x-amzn-errortype: ResourceNotFoundException and message "GatewayRule <ruleId> not found" — and the ruleId it reports is the all-zero nil UUID, i.e. the rule created against a still-CREATING gateway was never registered under a usable id either.
Why: a client that waits for a gateway to become READY by catching ValidationException/400 and retrying instead sees 404 ResourceNotFoundException, a terminal "this rule does not exist" verdict. It stops retrying and reports the rule as already gone, while the rule in fact still exists and is simply not deletable yet. The error class is also wrong (not-found vs validation), so retry/backoff policies keyed on the error type take the wrong branch.
Fix: DeleteGatewayRule's handler — add the parent-gateway state precondition before the child-rule lookup, and render the ValidationException for it; the rule-id registration in gateway-rule state also needs to retain the created rule's id instead of the nil UUID.
Traces: bedrock-agentcore-control-gateway-rule-routing-workflow#task#4.

Cause 2 of 2: DeleteGatewayTarget on a gateway in CREATING status (fixture bedrock-agentcore-control-gateway-target-workflow, step task#4).
AWS: Smithy: DeleteGatewayTarget DELETE /gateways/{gatewayIdentifier}/targets/{targetId}/, success 202, modeled errors include ValidationException (httpError 400) and ResourceNotFoundException (httpError 404). Recorded behavior: refused 400 with x-amzn-errortype: ValidationException and message "Cannot perform operation DeleteGatewayTarget when gateway is in CREATING status". Fixed text is "Cannot perform operation " ... " when gateway is in " ... " status"; the variable parts are the operation name being attempted and the gateway's current lifecycle status from emulator state, rendered in AWS's upper-case form (e.g. CREATING).
Emulator: answers 404 with x-amzn-errortype: ResourceNotFoundException and message "Failed to retrieve target because it doesn't exist. Retry the request with a different resource identifier."
Why: same consequence as cause 1 — a caller cleaning up or re-driving a gateway whose creation has not settled is told the target does not exist, so it treats the delete as a no-op success and leaves the target behind, and its error-class-keyed retry logic never retries.
Fix: DeleteGatewayTarget's handler — same missing precondition: check the parent gateway's status before resolving targetId and emit the ValidationException instead of falling through to the not-found path.
Traces: bedrock-agentcore-control-gateway-target-workflow#task#4.

No open issue covers this: the nearest bedrock-agentcore-control gateway issue (20261102T055559Z-bedrock-agentcore-control-creategateway-and-getgateway-gateway-representation-diverges-gatewayurl-carries.md) is about CreateGateway/GetGateway representation (gatewayUrl, workloadIdentityDetails), not about delete-time state preconditions.

## Evidence
Cause 1 — DeleteGatewayRule, fixture bedrock-agentcore-control-gateway-rule-routing-workflow step task#4:
  Expected: HTTP 400, x-amzn-errortype: ValidationException, $.message = "Gateway sim2real-probe-gwrule-a479c794-h3dwthsrm4 is not in READY state. Current status: Creating"
  Actual:   HTTP 404, x-amzn-errortype: ResourceNotFoundException, $.message = "GatewayRule 00000000-0000-0000-0000-000000000000 not found"
  (the gateway identifier and the status word are request/state values; the fixed text and the 400/ValidationException classification are the requirement)

Cause 2 — DeleteGatewayTarget, fixture bedrock-agentcore-control-gateway-target-workflow step task#4:
  Expected: HTTP 400, x-amzn-errortype: ValidationException, $.message = "Cannot perform operation DeleteGatewayTarget when gateway is in CREATING status"
  Actual:   HTTP 404, x-amzn-errortype: ResourceNotFoundException, $.message = "Failed to retrieve target because it doesn't exist. Retry the request with a different resource identifier."

Model evidence (smithy_query operation=DeleteGatewayRule,DeleteGatewayTarget): both operations model ValidationException (client, httpError 400) alongside ResourceNotFoundException (client, httpError 404), so the 400 branch is a modeled outcome the emulator never produces for these ops.

## Steps to Reproduce
1. Replay the wire corpus (replay_wire_corpus) against the emulator built from this checkout.
2. Cause 1: replay fixture bedrock-agentcore-control-gateway-rule-routing-workflow and look at step task#4 — CreateGateway is issued, the gateway is still in CREATING status, then DeleteGatewayRule is called on one of its rules. Observe 404 ResourceNotFoundException instead of 400 ValidationException.
3. Cause 2: replay fixture bedrock-agentcore-control-gateway-target-workflow and look at step task#4 — DeleteGatewayTarget is called while the parent gateway is still CREATING. Observe 404 ResourceNotFoundException instead of 400 ValidationException.
4. Both steps re-pass only when the handlers check the parent gateway's lifecycle status before resolving the child resource id and refuse with 400 ValidationException using AWS's wording for each operation.
