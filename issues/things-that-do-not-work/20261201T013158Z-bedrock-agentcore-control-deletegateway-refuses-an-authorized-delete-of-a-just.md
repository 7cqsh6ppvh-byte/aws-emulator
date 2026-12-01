Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: bedrock-agentcore-control.delete-gateway-without-iam-permission-denied
Issue-Shape-Id: com.amazonaws.bedrockagentcorecontrol#AmazonBedrockAgentCoreControl
Issue-Key: bedrock-agentcore-control|DeleteGateway|ValidationException
Issue-Commit: 86c06c0e338d4a9febe80eb8d1718d975c682900

# DeleteGateway refuses an authorized delete of a just-created gateway with ValidationException "in Creating state"

> _Note: this issue was identified against the code base at commit `86c06c0e338d4a9febe80eb8d1718d975c682900`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DeleteGateway

## Description
One root cause. Cause 1 of 1: a gateway the emulator has just created is still reported as CREATING when its owner deletes it, so the authorized DeleteGateway is refused instead of accepted.

AWS: DeleteGateway is `DELETE /gateways/{gatewayIdentifier}/` with success status 202 and output `gatewayId` (required), `status` (required, GatewayStatus: CREATING | DELETING | FAILED | READY | UPDATE_UNSUCCESSFUL | UPDATING) and optional `statusReasons` (Smithy: operation=DeleteGateway, @idempotent, errors AccessDeniedException 403 / ConflictException 409 / InternalServerException 500 / ResourceNotFoundException 404 / ThrottlingException 429 / ValidationException 400; ValidationException is documented as "The input fails to satisfy the constraints specified by the service" and ConflictException as "there is a conflict performing an operation"). Gateway creation is asynchronous: CreateGateway answers 202 with status CREATING and the gateway then settles into READY, after which a DeleteGateway by a principal holding bedrock-agentcore:DeleteGateway on a gateway with no attached targets is ACCEPTED (202, status DELETING) and GetGateway eventually answers ResourceNotFoundException (404) "Failed to retrieve gateway because it doesn't exist. Retry the request with a different resource identifier." Recorded behavior: in the recording this check replays, the sequence CreateGateway -> (denied DeleteGateway by a role with no bedrock-agentcore permissions, which is correctly refused AccessDeniedException) -> GetGateway -> DeleteGateway by the owning caller SUCCEEDS; the gateway has reached a deletable state by the time the owner's delete is issued.

Emulator: the final, fully-authorized DeleteGateway on that same gateway is refused HTTP 400 ValidationException with message "DeleteGateway operation can't be performed on gateway when it is in Creating state. Retry the request when the gateway is in a valid state." In that message the fixed text is "<Operation> operation can't be performed on gateway when it is in <Status> state. Retry the request when the gateway is in a valid state."; the variable parts are the operation name (DeleteGateway) and the status word rendered from the stored GatewayStatus token (here "Creating" from CREATING). So the emulator is still reporting the gateway as CREATING at a point in the sequence where AWS reports READY, and the refusal is raised unconditionally for every non-READY status, including a status the gateway should already have left. The delete is never accepted, so the gateway can never be removed by this sequence and the check's positive control (delete succeeds, then GetGateway answers ResourceNotFoundException) can never be reached. Note that the two preceding steps of the same check DO match AWS: the restricted-role DeleteGateway is refused AccessDeniedException with the exact IAM denial message, and the gateway is not moved into DELETING by the denied call — only the owner's delete diverges.

Why: a client that follows the documented gateway lifecycle (create a gateway, then delete it) gets a 400 ValidationException instead of a 202 acceptance, and no amount of retrying inside the client's own control flow converts it into a success, because the gateway's transition to READY is not observable in the window the caller works in. Every teardown path built on DeleteGateway leaks the gateway, the account fills up against the emulator's gateway cap, and code that treats ValidationException as a non-retryable input error (which is what AWS documents the error class as) reports a permanent input failure for a perfectly valid request.

Fix: the gateway status clock and the DeleteGateway handler's state gate. The settled/transient status the gateway reports must be the READY the create owes it by the time the caller's next calls run, and the handler's refusal must be raised only for a gateway genuinely mid-transition. If the gateway really is still CREATING, the model classifies "a conflict performing an operation" as ConflictException (409), not ValidationException (400), so the error class of that refusal is worth re-checking at the same time.

Traces: bedrock-agentcore-control.delete-gateway-without-iam-permission-denied. Relevant code: services/service-com-amazonaws-bedrockagentcorecontrol-amazonbedrockagentcorecontrol/src/ops/delete_gateway.rs lines 195-202 (the `status != STATUS_READY` gate that produces this ValidationException via `crate::state::gateway_status_conflict`), src/state.rs line 295 (`gateway_status_conflict` message template) and line 4274 (`GATEWAY_SETTLE_DELAY`), src/ops/create_gateway.rs lines 325-329 (transient CREATING / settled READY / `settles_at`).

## Evidence
Check: bedrock-agentcore-control.delete-gateway-without-iam-permission-denied (verdict: error)

Expected (AWS / recording): the owning caller's DeleteGateway on the gateway it just created is accepted — HTTP 202, body carries `gatewayId` equal to the created gateway's id and `status` DELETING — and GetGateway on it then answers HTTP 404 ResourceNotFoundException with message "Failed to retrieve gateway because it doesn't exist. Retry the request with a different resource identifier."

Actual (emulator): the DeleteGateway call raises
  botocore.errorfactory.ValidationException: An error occurred (ValidationException) when calling the DeleteGateway operation: DeleteGateway operation can't be performed on gateway when it is in Creating state. Retry the request when the gateway is in a valid state.
i.e. HTTP 400, error code ValidationException. The exception propagates out of the check body uncaught, because the check's positive-control delete is not guarded.

Message breakdown — fixed text: "<Operation> operation can't be performed on gateway when it is in <Status> state. Retry the request when the gateway is in a valid state."; values from the request/state: the operation name (DeleteGateway) and the gateway's stored GatewayStatus rendered as a prose word ("Creating" for CREATING).

Steps of the check that DID match AWS and bound the divergence: CreateGateway(name=<unique>, roleArn=<role>, authorizerType=NONE) succeeded; DeleteGateway by an assumed role holding only sts:GetCallerIdentity was refused AccessDeniedException with exactly "User: arn:aws:sts::<account>:assumed-role/<role-name>/sim2real-behav is not authorized to perform: bedrock-agentcore:DeleteGateway on resource: <gatewayArn> because no identity-based policy allows the bedrock-agentcore:DeleteGateway action"; GetGateway then reported the gateway's own name and a status other than DELETING. The divergence is only in the following owner-authorized DeleteGateway.

## Steps to Reproduce
1. Boot the emulator and point a botocore client at it with full credentials.
2. account = sts.get_caller_identity()['Account']
3. gw = bedrock-agentcore-control.create_gateway(name='<unique-name>', roleArn='arn:aws:iam::<account>:role/<some-role>', authorizerType='NONE')  -> note gw['gatewayId'] and gw['gatewayArn'].
4. Create an IAM role whose only inline policy allows sts:GetCallerIdentity, assume it, and call delete_gateway(gatewayIdentifier=gw['gatewayId']) with those credentials. Observe the correct AccessDeniedException.
5. get_gateway(gatewayIdentifier=gw['gatewayId']) with the original credentials. Observe status is not DELETING.
6. delete_gateway(gatewayIdentifier=gw['gatewayId']) with the original, fully-authorized credentials.
   EXPECTED: HTTP 202 with status DELETING, and a subsequent get_gateway eventually raising ResourceNotFoundException.
   ACTUAL: HTTP 400 ValidationException "DeleteGateway operation can't be performed on gateway when it is in Creating state. Retry the request when the gateway is in a valid state." — the gateway is never deleted.
