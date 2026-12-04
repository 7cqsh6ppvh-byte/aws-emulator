Issue-Source: trace-sweep-divergence
Issue-Trace: ecs-gateway-lifecycle-and-deletion-protection
Issue-Step: task#7
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: ecs-gateway-lifecycle-and-deletion-protection ecs-gateway-not-found-error-paths
Issue-Shape-Id: com.amazonaws.ecs#AmazonEC2ContainerServiceV20141113
Issue-Key: ecs|DeleteGateway|4xx->2xx|$.__type
Issue-Key: ecs|DeleteGateway|4xx->2xx|$.message
Issue-Key: ecs|DeleteGateway|4xx->2xx|status
Issue-Key: ecs|DescribeGateway|2xx->4xx|$
Issue-Key: ecs|DescribeGateway|2xx->4xx|$.gateway
Issue-Key: ecs|DescribeGateway|2xx->4xx|$.gateway.status
Issue-Key: ecs|DescribeGateway|2xx->4xx|status
Issue-Key: ecs|DeleteGateway|2xx->4xx|$.gatewayArn
Issue-Key: ecs|DeleteGateway|2xx->4xx|$.name
Issue-Key: ecs|DeleteGateway|2xx->4xx|$.status
Issue-Key: ecs|DeleteGateway|2xx->4xx|status
Issue-Key: ecs|DeleteGateway|4xx->4xx|$.message
Issue-Key: ecs|DeleteGateway|4xx->4xx|$.__type
Issue-Commit: 1712ffcdfcc152e3d068b5c7770be0f07bbb0cde

# ECS gateway deletion path diverges: protection unenforced and delete refusals misclassified

> _Note: this issue was identified against the code base at commit `1712ffcdfcc152e3d068b5c7770be0f07bbb0cde`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DeleteGateway

## Description
The ECS gateway DELETE path has no guard and no lifecycle: DeleteGateway destroys a deletion-protected gateway instead of refusing, the destroyed gateway then poisons the rest of the lifecycle, the successful-delete response is never produced, and both of the delete-time not-found refusals carry the wrong error class or the wrong message text. 5 causes.

Related but NOT covering: open issue 20261126T145134Z-ecs-gateway-reads-diverge-created-and-updated-gateway.md covers DescribeGateway only — the create-time configuration that is discarded, UpdateGateway being a no-op whose status never leaves ACTIVE, and the DescribeGateway not-found misclassification (its replay keys are DescribeGateway 2xx->2xx and DescribeGateway 4xx->4xx, fixture steps task#4/task#6/task#12). It carries none of the DeleteGateway keys below, and it does not cover the missing enforcement in the DeleteGateway handler: even once UpdateGateway correctly persists deletionProtection, DeleteGateway as written would still delete the gateway, because it never consults the flag. Open issue 20261120T005727Z-ecs-gateway-operations-answer-a-generic-smithy-required.md covers only missing-@required-member refusals for CreateGateway/UpdateGateway/AssociateGatewayWithCluster/DescribeGatewayRoute.

Cause 1 of 5: DeleteGateway deletes a gateway that has deletion protection enabled instead of refusing it.
AWS: Smithy: Gateway$deletionProtection is documented 'Specifies whether deletion protection is enabled for the gateway.', UpdateGateway takes deletionProtection, and DeleteGateway models ClientException ('These errors are usually caused by a client action... it might be specifying an identifier that isn't valid.'), httpError 400. The recorded refusal for deleting a protected gateway is HTTP 400 with __type 'ClientException' and message 'Gateway has deletion protection enabled. Disable it before deleting.' — that message is entirely fixed text for this error class, with no part interpolated from the request or from state. The rule is the one the flag states: while deletionProtection is true on the addressed gateway, DeleteGateway must refuse and the gateway must survive.
Emulator: DeleteGateway answers HTTP 200 with no __type and no message, and removes the gateway from state. No deletion-protection check exists on the delete path at all.
Why: deletion protection is the one control a client has to make an accidental or mis-scoped delete fail safely. A client (or an operator console, or a teardown script with a stale target) that relies on it getting a 400 instead of destroying the resource is told the delete succeeded and loses the gateway — an irreversible, destructive divergence rather than a cosmetic one. Code that catches ClientException to report 'disable deletion protection first' never fires.
Fix: the DeleteGateway handler's pre-delete validation — it must read deletionProtection from the addressed gateway's state record and refuse with ClientException and AWS's fixed message before any state mutation.
Traces: ecs-gateway-lifecycle-and-deletion-protection#task#7.

Cause 2 of 5: once DeleteGateway has wrongly destroyed the gateway, the subsequent DescribeGateway poll for the update lifecycle is refused not-found instead of returning the gateway.
AWS: Smithy: DescribeGateway is @readonly and returns the Gateway; GatewayStatus documents the update lifecycle (UPDATE_IN_PROGRESS / UPDATE_COMPLETE / UPDATE_FAILED) and the terminal DELETED. After an UpdateGateway that clears deletionProtection, the gateway still exists, so DescribeGateway answers HTTP 200 with the gateway body — deletionProtection false, status settling at UPDATE_COMPLETE — and a client polling for a terminal update status reaches it.
Emulator: DescribeGateway answers HTTP 400 with __type 'GatewayNotFoundException' and message 'Gateway not found.', because the gateway no longer exists (cause 1 removed it). The fixture's poll for status in [UPDATE_COMPLETE, UPDATE_FAILED] made 19 attempts and was cut at its 180 s cap, with gateway absent from every response.
Why: a gateway that must still exist is reported absent, so every read-after-update reconciliation on it fails and a client waiting for the documented terminal update status waits until its own timeout. The resource the caller still owns has become unaddressable.
Fix: primarily the DeleteGateway guard from cause 1 (the gateway must not have been removed); additionally the gateway state's delete handling must keep the deleted-gateway lifecycle distinguishable from 'never existed' (see cause 4).
Traces: ecs-gateway-lifecycle-and-deletion-protection#task#9.

Cause 3 of 5: the successful DeleteGateway response — gatewayArn, name and status DELETED — is never produced.
AWS: Smithy: DeleteGatewayResponse carries gatewayArn, name and status (GatewayStatus), whose DELETED value is documented 'The gateway is deleted.' So a DeleteGateway of an existing, unprotected gateway answers HTTP 200 with gatewayArn set to the addressed gateway's ARN, name set to its name, and status 'DELETED' — all three taken from the gateway being deleted, not fixed text.
Emulator: DeleteGateway answers HTTP 400 and the response carries none of gatewayArn, name or status, because the gateway was already destroyed by the unguarded delete in cause 1 and the handler now takes its not-found branch.
Why: a client that deletes a gateway and reads status 'DELETED' off the response to confirm the terminal state gets an error instead, and cannot distinguish 'the delete failed' from 'the delete already happened'. Teardown automation that gates on the 200 and the DELETED status cannot proceed.
Fix: the DeleteGateway handler and its serializer — a successful delete must emit gatewayArn, name and status 'DELETED' from the gateway's state record; and the gateway must still exist to be deleted (cause 1).
Traces: ecs-gateway-lifecycle-and-deletion-protection#task#10.

Cause 4 of 5: DeleteGateway of an already-deleted gateway omits the gateway identifier from the GatewayNotFoundException message.
AWS: Smithy: GatewayNotFoundException is documented 'The specified gateway wasn't found. Check that the gateway name or ARN is correct and that the gateway exists in your account and Region.' The recorded refusal for re-deleting a gateway that was just deleted is HTTP 400, __type 'GatewayNotFoundException' (which the emulator gets right), with message 'Gateway not found: <gateway>' — the fixed text is 'Gateway not found: ' and the variable part is the gateway identifier the request addressed (the gateway ARN or name, copied from DeleteGatewayRequest$gateway), not a per-run value invented by the server.
Emulator: HTTP 400, __type 'GatewayNotFoundException', message 'Gateway not found.' — a different fixed string that both drops the ': <gateway>' interpolation and adds a trailing period, so the identifier the caller named is nowhere in the message.
Why: the message is the only place the refusal says WHICH gateway was missing. A client deleting several gateways concurrently, or logging the failure for an operator, cannot tell from the emulator's message which identifier was rejected, and log- or message-matching assertions on the AWS wording fail.
Fix: the DeleteGateway handler's not-found refusal message — it must format 'Gateway not found: ' followed by the gateway identifier from the request.
Traces: ecs-gateway-lifecycle-and-deletion-protection#task#11.

Cause 5 of 5: DeleteGateway with a gateway identifier the account cannot resolve is refused GatewayNotFoundException instead of AWS's AccessDeniedException.
AWS: Smithy: DeleteGateway models AccessDeniedException ('You don't have authorization to perform the requested action'), ClientException, GatewayNotFoundException, InvalidParameterException, ServerException and UnsupportedFeatureException. The recorded refusal for a gateway identifier that the caller cannot see is __type 'AccessDeniedException' with message 'You are not authorized to perform this operation on the specified gateway, or it does not exist.' — wholly fixed text, no request or state value interpolated. The recorded HTTP status is 400 and the emulator also answers 400, so the status itself does not diverge even though the model marks AccessDeniedException httpError 403. AWS deliberately conflates not-authorized with does-not-exist on this path so a caller cannot probe for gateways it cannot see; the same conflated message is what DescribeGateway and AssociateGatewayWithCluster are recorded answering. Hypothesis: the two not-found shapes differ by provenance — an identifier that the account once owned and has deleted yields GatewayNotFoundException naming it (cause 4), whereas an identifier that never resolved for this account yields the conflated AccessDeniedException.
Emulator: HTTP 400 with __type 'GatewayNotFoundException' and message 'Gateway not found.' for every unresolvable identifier, with no authorization-shaped refusal at all.
Why: a client that treats AccessDeniedException as an operator-facing permissions problem — surface the role/policy, do not retry, do not re-create — instead takes the resource-lifecycle branch, concludes the gateway is simply absent, and may create or re-create a gateway it is not allowed to see. Error-code matching on the modeled AccessDeniedException never fires.
Fix: the DeleteGateway handler's addressing/authorization refusal — an identifier that does not resolve for the caller's account must be refused with AccessDeniedException and AWS's conflated message, keeping GatewayNotFoundException for the deleted-gateway case of cause 4.
Traces: ecs-gateway-not-found-error-paths#task#5.

## Evidence
Cause 1 — fixture ecs-gateway-lifecycle-and-deletion-protection, step task#7, DeleteGateway, expected 400 vs actual 200:
  status: expected 400, got 200
  $.__type: expected 'ClientException', got (member absent)
  $.message: expected 'Gateway has deletion protection enabled. Disable it before deleting.', got (member absent)
  The gateway is removed from emulator state by this call; the message is wholly fixed text for this error class.

Cause 2 — fixture ecs-gateway-lifecycle-and-deletion-protection, step task#9, DescribeGateway, expected 200 vs actual 400:
  status: expected 200, got 400
  $.gateway: expected the gateway body (deletionProtection false, status 'UPDATE_COMPLETE', gatewayArn/name of the gateway, ipv4 networkConfiguration with the four created subnets), got (member absent)
  $.gateway.status: poll: not in ['UPDATE_COMPLETE', 'UPDATE_FAILED'] after 19 attempt(s), capped at 180 s; expected 'UPDATE_COMPLETE', got None
  actual body: {'__type': 'GatewayNotFoundException', 'message': 'Gateway not found.'}

Cause 3 — fixture ecs-gateway-lifecycle-and-deletion-protection, step task#10, DeleteGateway, expected 200 vs actual 400:
  status: expected 200, got 400
  $.gatewayArn: expected the addressed gateway's ARN, got (member absent)
  $.name: expected the addressed gateway's name, got (member absent)
  $.status: expected 'DELETED', got (member absent)

Cause 4 — fixture ecs-gateway-lifecycle-and-deletion-protection, step task#11, DeleteGateway, 400 vs 400 (__type matches: GatewayNotFoundException):
  $.message: expected 'Gateway not found: <gateway ARN from the request>', got 'Gateway not found.'
  Fixed text 'Gateway not found: ' + variable part = the gateway identifier named in DeleteGatewayRequest$gateway. The emulator's string is a different fixed text with the identifier dropped, so this is not a per-run value difference.

Cause 5 — fixture ecs-gateway-not-found-error-paths, step task#5, DeleteGateway, 400 vs 400:
  $.__type: expected 'AccessDeniedException', got 'GatewayNotFoundException'
  $.message: expected 'You are not authorized to perform this operation on the specified gateway, or it does not exist.', got 'Gateway not found.'
  Both messages are wholly fixed text; neither interpolates a request or state value.

All five clusters are reported by the replay with no owning open issue and no blocking stub (owned_by: [], stub_path: "").

## Steps to Reproduce
1. Replay fixture ecs-gateway-lifecycle-and-deletion-protection against the emulator.
2. task#7 (cause 1): with deletion protection enabled on the gateway, call DeleteGateway on it -> expect HTTP 400, __type 'ClientException', message 'Gateway has deletion protection enabled. Disable it before deleting.', and the gateway still present; the emulator answers 200 and destroys it.
3. task#9 (cause 2): UpdateGateway the same gateway to clear deletionProtection, then poll DescribeGateway for status in [UPDATE_COMPLETE, UPDATE_FAILED] -> expect 200 with the gateway body; the emulator answers 400 GatewayNotFoundException / 'Gateway not found.' on every attempt until the poll is cut at its 180 s cap.
4. task#10 (cause 3): DeleteGateway the (now unprotected) gateway -> expect 200 with gatewayArn, name and status 'DELETED'; the emulator answers 400 with none of those members.
5. task#11 (cause 4): DeleteGateway the same gateway identifier again -> expect 400 GatewayNotFoundException with message 'Gateway not found: <that gateway identifier>'; the emulator answers 'Gateway not found.' with the identifier dropped.
6. Replay fixture ecs-gateway-not-found-error-paths; task#5 (cause 5): DeleteGateway with a gateway identifier that does not resolve for the account -> expect 400 __type 'AccessDeniedException', message 'You are not authorized to perform this operation on the specified gateway, or it does not exist.'; the emulator answers 400 'GatewayNotFoundException' / 'Gateway not found.'.
