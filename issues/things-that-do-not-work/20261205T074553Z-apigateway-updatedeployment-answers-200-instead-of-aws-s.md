Issue-Source: trace-sweep-divergence
Issue-Trace: apigatewayv2-deployment-lifecycle
Issue-Step: task#6
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: apigatewayv2-deployment-lifecycle
Issue-Shape-Id: com.amazonaws.apigatewayv2#ApiGatewayV2
Issue-Key: apigateway|UpdateDeployment|2xx->2xx|status
Issue-Commit: 8a8db093f17b121a42d1b4ba81166bf318628d54

# apigateway UpdateDeployment answers 200 instead of AWS's 201 on a successful deployment update

> _Note: this issue was identified against the code base at commit `8a8db093f17b121a42d1b4ba81166bf318628d54`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
UpdateDeployment

## Description
Cause 1 of 1: UpdateDeployment success status on the ApiGatewayV2 deployment lifecycle path.
AWS: 201 for a successful PATCH /v2/apis/{ApiId}/deployments/{DeploymentId}, returning the deployment body (deploymentId, deploymentStatus, description, createdDate, autoDeployed). Recorded behavior only for the status: Smithy (com.amazonaws.apigatewayv2#UpdateDeployment) declares @http PATCH /v2/apis/{ApiId}/deployments/{DeploymentId} code 200 with errors BadRequestException 400 / ConflictException 409 / NotFoundException 404 / TooManyRequestsException 429, but the recorded service answers 201 on success, so the recording governs the wire.
Emulator: 200 OK. The response body matched the recording; only the status line diverged.
Why: the deployment-update status is what a client uses to confirm the redeploy was accepted. A caller, SDK waiter or CI assertion written against AWS's 201 sees an unexpected status and reports a successful update as a failed or unrecognised response, and any code that distinguishes AWS's PATCH-deployment code from an ordinary 200 read loses that distinction.
Fix: the UpdateDeployment handler's success-status selection - it is emitting the status from the model's @http code rather than the code AWS actually answers.
Related: the already-open issue '20261029T220031Z-apigateway-mutating-operations-answer-the-modeled-http-code' records the same root pattern for UpdateApi, UpdateRoute, UpdateRouteResponse, CreateApiMapping, ImportApi, ReimportApi, DeleteDomainName and DeleteVpcLink, but it does not name UpdateDeployment and does not carry this fixture step, so it does not cover this divergence.
Traces: apigatewayv2-deployment-lifecycle#task#6.

## Evidence
Replay of corpus simparity-wire-aws-v1 (score 97.4%, 24 diverged steps), unowned mismatch cluster: divergence_key service=apigateway|UpdateDeployment|status=201->200|keys=status; fixture apigatewayv2-deployment-lifecycle step task#6; verdict mismatch; detail 'status: expected 201, got 200'; expected_status 201, actual_status 200; affected_count 1. No stub_path and no owned_by, so nothing already filed carries this replay key.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the wire corpus simparity-wire-aws-v1.
2. Replay fixture apigatewayv2-deployment-lifecycle, step task#6: create an API, create a deployment, then PATCH /v2/apis/{apiId}/deployments/{deploymentId} with a changed description.
3. Read the response status line: the emulator answers 200 where the recorded service answers 201 (body otherwise matching).
