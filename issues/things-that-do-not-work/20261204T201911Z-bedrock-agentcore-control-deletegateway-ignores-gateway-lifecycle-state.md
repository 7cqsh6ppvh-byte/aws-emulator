Issue-Source: trace-sweep-divergence
Issue-Trace: bedrock-agentcore-control-gateway-lifecycle-basic
Issue-Step: task#2
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: bedrock-agentcore-control-gateway-lifecycle-basic
Issue-Shape-Id: com.amazonaws.bedrockagentcorecontrol#AmazonBedrockAgentCoreControl
Issue-Key: bedrock-agentcore-control|DeleteGateway|4xx->2xx|$.message
Issue-Key: bedrock-agentcore-control|DeleteGateway|4xx->2xx|$headers.x-amzn-errortype
Issue-Key: bedrock-agentcore-control|DeleteGateway|4xx->2xx|status
Issue-Key: bedrock-agentcore-control|GetGateway|2xx->4xx|$
Issue-Key: bedrock-agentcore-control|GetGateway|2xx->4xx|$.authorizerType
Issue-Key: bedrock-agentcore-control|GetGateway|2xx->4xx|$.createdAt
Issue-Key: bedrock-agentcore-control|GetGateway|2xx->4xx|$.gatewayArn
Issue-Key: bedrock-agentcore-control|GetGateway|2xx->4xx|$.gatewayId
Issue-Key: bedrock-agentcore-control|GetGateway|2xx->4xx|$.gatewayUrl
Issue-Key: bedrock-agentcore-control|GetGateway|2xx->4xx|$.name
Issue-Key: bedrock-agentcore-control|GetGateway|2xx->4xx|$.roleArn
Issue-Key: bedrock-agentcore-control|GetGateway|2xx->4xx|$.status
Issue-Key: bedrock-agentcore-control|GetGateway|2xx->4xx|$.updatedAt
Issue-Key: bedrock-agentcore-control|GetGateway|2xx->4xx|$.workloadIdentityDetails
Issue-Key: bedrock-agentcore-control|GetGateway|2xx->4xx|status
Issue-Key: bedrock-agentcore-control|DeleteGateway|2xx->4xx|status
Issue-Commit: 8093f674b9f6600952eeed7e6ae9d5873f2c3bee

# bedrock-agentcore-control DeleteGateway ignores gateway lifecycle state: a CREATING gateway is destroyed instead of refused

> _Note: this issue was identified against the code base at commit `8093f674b9f6600952eeed7e6ae9d5873f2c3bee`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DeleteGateway

## Description
The emulator's DeleteGateway has no lifecycle-state precondition: it accepts a delete against a gateway that is still CREATING, removes the gateway from state, and reports success. AWS refuses that delete and leaves the gateway alone to finish provisioning. Because the gateway is gone, every later read and the real teardown delete on the same gateway then diverge too. Three clusters, one shared root cause.

This bundle contains 3 causes.

Cause 1 of 3: DeleteGateway on a gateway in CREATING state is accepted (202) instead of refused 400 ValidationException.
AWS: Smithy: DeleteGateway, HTTP DELETE /gateways/{gatewayIdentifier}/, success code 202; modeled errors include ValidationException (errorKind client, httpError 400, required members `message` and `reason`). GatewayStatus is an enum whose values are CREATING, UPDATING, UPDATE_UNSUCCESSFUL, DELETING, READY, FAILED — so a gateway's provisioning state is part of the modeled resource and a delete is only valid from a terminal state. The model does not spell out the state machine itself, so for the refusal text this is recorded behavior only: the recording answers HTTP 400 with header `x-amzn-errortype: ValidationException` and body member `message` = "DeleteGateway operation can't be performed on gateway when it is in Creating state. Retry the request when the gateway is in a valid state." In that message the fixed text is the template "<Operation> operation can't be performed on gateway when it is in <State> state. Retry the request when the gateway is in a valid state."; the variable parts are the operation name ("DeleteGateway", taken from the request) and the gateway's current status rendered in capitalised form ("Creating" for GatewayStatus CREATING), taken from the emulator's own state. No identifier, timestamp or request id from the recording is part of the requirement.
Emulator: answers HTTP 202 with a normal DeleteGateway success body — no `message` member and no `x-amzn-errortype` response header at all — and performs the deletion.
Why: a client that uses the create-then-delete race as a guard (or that retries a delete while provisioning) is told the destructive call succeeded when AWS would have rejected it, and the gateway it expected to still be provisioning is gone. The ValidationException is also how an SDK knows to retry later; with a 202 there is nothing to retry on.
Fix: the DeleteGateway handler's precondition validation in the bedrock-agentcore-control gateway handler — gate the delete on the gateway's GatewayStatus and emit ValidationException (400, x-amzn-errortype: ValidationException) with the templated message above for non-terminal states.
Traces: bedrock-agentcore-control-gateway-lifecycle-basic#task#2.

Cause 2 of 3: GetGateway on the gateway that CREATING-delete removed answers 404 ResourceNotFoundException instead of 200 with the READY gateway.
AWS: Smithy: GetGateway, HTTP GET /gateways/{gatewayIdentifier}/, success code 200; output requires gatewayArn, gatewayId, createdAt, updatedAt, status (GatewayStatus), name, authorizerType, and may carry gatewayUrl, roleArn, protocolType and workloadIdentityDetails. ResourceNotFoundException (404) is modeled, but only for an identifier that names no gateway. Because AWS refused the premature delete (cause 1), the gateway survives and the recording shows it polling to status READY and GetGateway returning the full representation.
Emulator: answers HTTP 404 with body {"__type": "ResourceNotFoundException", "message": "Failed to retrieve gateway because it doesn't exist. Retry the request with a different resource identifier."} for the whole poll window (capped at 180s), so none of the required output members is ever served.
Why: the gateway a client created and never successfully deleted reads as nonexistent, so any wait-for-READY loop never terminates and the resource cannot be used or inspected. The 404 is a correct classification for a gateway that is genuinely absent — the defect is that this one should not be absent.
Fix: follows from cause 1 (DeleteGateway precondition in the gateway handler's state layer); once a CREATING gateway is not removed, GetGateway must serve it and let it reach READY.
Traces: bedrock-agentcore-control-gateway-lifecycle-basic#task#5.

Cause 3 of 3: the real teardown DeleteGateway answers 404 instead of 202.
AWS: Smithy: DeleteGateway success code is 202 and its output requires gatewayId and status (GatewayStatus); ResourceNotFoundException (404) applies only when the identifier names no gateway. In the recording the teardown delete is the FIRST valid delete of that gateway (the earlier one was refused) and so answers 202.
Emulator: answers HTTP 404, because the earlier CREATING-state delete already removed the gateway.
Why: a teardown/cleanup path gets ResourceNotFoundException for a resource it legitimately owns and has not deleted, so idempotent cleanup scripts and IaC destroy flows report a spurious failure instead of the 202 accept.
Fix: follows from cause 1 — the gateway must still exist at teardown; the DeleteGateway handler must only remove it on a delete it actually accepted.
Traces: bedrock-agentcore-control-gateway-lifecycle-basic#teardown#6.

Not covered by an existing issue: the open issues 20261102T055559Z-bedrock-agentcore-control-creategateway-and-getgateway-gateway-representation-diverges-gatewayurl-carries (gatewayUrl/workloadIdentityDetails representation on CreateGateway/GetGateway) and 20261103T045151Z-bedrock-agentcore-control-deletebrowserprofile-skips-client-token-validation-and-reports-deleting (browser-profile client-token and DELETING/DELETED status) own the other clusters in this replay. Neither addresses DeleteGateway's gateway lifecycle-state precondition, which is the fault here.

## Evidence
Replay of trace set simparity-wire-aws-v1 (58 fixtures, 298 steps, score 95.3%).

Cause 1 — bedrock-agentcore-control-gateway-lifecycle-basic#task#2, DeleteGateway:
  expected status 400, actual 202
  expected $.message = "DeleteGateway operation can't be performed on gateway when it is in Creating state. Retry the request when the gateway is in a valid state.", actual: member absent
  expected header x-amzn-errortype = ValidationException, actual: header absent

Cause 2 — bedrock-agentcore-control-gateway-lifecycle-basic#task#5, GetGateway:
  expected status 200, actual 404 (poll capped at 180s)
  expected body: authorizerType=AWS_IAM, gatewayArn, gatewayId, gatewayUrl, name, roleArn, status=READY, createdAt, updatedAt, workloadIdentityDetails
  actual body: {"__type": "ResourceNotFoundException", "message": "Failed to retrieve gateway because it doesn't exist. Retry the request with a different resource identifier."} — every required output member missing

Cause 3 — bedrock-agentcore-control-gateway-lifecycle-basic#teardown#6, DeleteGateway:
  expected status 202, actual 404

Model references: DeleteGateway http {method: DELETE, uri: /gateways/{gatewayIdentifier}/, code: 202}, errors ValidationException(400)/ConflictException(409)/ResourceNotFoundException(404); GetGateway http {GET, /gateways/{gatewayIdentifier}/, code: 200} with required status member; GatewayStatus enum = [CREATING, UPDATING, UPDATE_UNSUCCESSFUL, DELETING, READY, FAILED]; ValidationException = client error, httpError 400, required members message + reason.

## Steps to Reproduce
1. Replay fixture bedrock-agentcore-control-gateway-lifecycle-basic against the emulator.
2. setup#1 CreateGateway returns 202 with the gateway in CREATING.
3. task#2 issues DELETE /gateways/{gatewayId}/ while the gateway is still CREATING. AWS answers 400 ValidationException with x-amzn-errortype: ValidationException and the message "DeleteGateway operation can't be performed on gateway when it is in Creating state. Retry the request when the gateway is in a valid state."; the emulator answers 202 and deletes the gateway.
4. task#5 polls GET /gateways/{gatewayId}/ for status READY. AWS answers 200 with the full gateway; the emulator answers 404 ResourceNotFoundException until the 180s poll cap.
5. teardown#6 issues the real DELETE /gateways/{gatewayId}/. AWS answers 202; the emulator answers 404 because step 3 already removed the gateway.
Also reproducible for causes 1 and 3 via the gateway identifier from any fixture that deletes a gateway before it leaves CREATING.
