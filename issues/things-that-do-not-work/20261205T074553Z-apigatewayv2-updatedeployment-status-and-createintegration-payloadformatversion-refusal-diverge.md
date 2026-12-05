Issue-Source: trace-sweep-divergence
Issue-Trace: apigatewayv2-authorizer-deployment-cache-status-codes
Issue-Step: task#7
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: apigatewayv2-authorizer-deployment-cache-status-codes apigatewayv2-sstr-traj-http-lambda-integration-request-forms
Issue-Shape-Id: com.amazonaws.apigatewayv2#ApiGatewayV2
Issue-Key: apigatewayv2|UpdateDeployment|2xx->2xx|status
Issue-Key: apigatewayv2|CreateIntegration|4xx->4xx|$.message
Issue-Commit: 8a8db093f17b121a42d1b4ba81166bf318628d54

# apigatewayv2 UpdateDeployment status and CreateIntegration PayloadFormatVersion refusal diverge from AWS (2 causes)

> _Note: this issue was identified against the code base at commit `8a8db093f17b121a42d1b4ba81166bf318628d54`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
UpdateDeployment

## Description
Two independent ApiGatewayV2 control-plane divergences, both of them wire-visible on a single request/response: a successful UpdateDeployment answers the wrong success status, and CreateIntegration's refusal of an unsupported payloadFormatVersion carries emulator-authored text instead of AWS's message. Each cause is listed separately so both can be re-replayed.

Cause 1 of 2: UpdateDeployment success status.
AWS: 201 for a successful PATCH /v2/apis/{ApiId}/deployments/{DeploymentId} that returns the deployment body (deploymentId/deploymentStatus/description/createdDate/autoDeployed). Recorded behavior only for the status: Smithy (com.amazonaws.apigatewayv2#UpdateDeployment) declares @http PATCH /v2/apis/{ApiId}/deployments/{DeploymentId} code 200, but the recorded service answers 201, so the recording governs the wire. This is the same family as the already-open issue '20261029T220031Z-apigateway-mutating-operations-answer-the-modeled-http-code' (which lists UpdateApi, UpdateRoute, UpdateRouteResponse and others answering the modeled code instead of AWS's), but that issue does NOT name UpdateDeployment and therefore does not cover it.
Emulator: 200 OK. The body matched; only the status line diverged.
Why: a client, SDK waiter or integration test that branches on the recorded 201 for a deployment update sees an unexpected status and treats a successful redeploy/description update as a failed or unrecognised response; conversely code that only accepts 2xx silently loses the distinction AWS draws between its PATCH deployment code and its plain 200 reads.
Fix: the UpdateDeployment handler's success-status selection (it is deriving the status from the model's @http code rather than from AWS's observed wire code).
Traces: apigatewayv2-authorizer-deployment-cache-status-codes#task#7.

Cause 2 of 2: CreateIntegration refusal message for an unsupported payloadFormatVersion.
AWS: 400 BadRequestException with message 'Unsupported PayloadFormatVersion: <payloadFormatVersion>'. Recorded behavior only for the text: Smithy (com.amazonaws.apigatewayv2#CreateIntegration) models PayloadFormatVersion as StringWithLengthBetween1And64 with no enum and lists BadRequestException httpError 400, so the model states the error class and status but not the sentence; the recording supplies it. In that message the fixed text is 'Unsupported PayloadFormatVersion: ' and the only variable part is the payloadFormatVersion value copied verbatim from the request. AWS names neither the integration type nor the supported versions.
Emulator: 400 with message 'PayloadFormatVersion <value> is not supported for integration of type AWS_PROXY' - an emulator-authored sentence that reworded the fixed text and added the request's integrationType, which AWS's message does not mention.
Why: callers and test suites match API Gateway refusals on the message (the SDKs surface only code + message for BadRequestException, which is not further discriminated by an error subtype here). A client that greps for AWS's 'Unsupported PayloadFormatVersion' fails to classify the refusal, so a configuration mistake surfaces as an unknown 400 rather than the specific payload-format error, and a user-facing message differs from what AWS shows.
Fix: the CreateIntegration validation path that rejects payloadFormatVersion - it must emit AWS's sentence with the request's value interpolated, not its own integration-type-qualified wording.
Traces: apigatewayv2-sstr-traj-http-lambda-integration-request-forms#task#3.

## Evidence
Replay of corpus simparity-wire-aws-v1 (score 97.4%, 24 diverged steps), two unowned mismatch clusters:

Cause 1 - divergence_key service=apigatewayv2|UpdateDeployment|status=201->200|keys=status; fixture apigatewayv2-authorizer-deployment-cache-status-codes step task#7; verdict mismatch; detail 'status: expected 201, got 200'. Expected status 201, actual 200. No stub_path, no owned_by.

Cause 2 - divergence_key service=apigatewayv2|CreateIntegration|status=400->400|keys=$.message; fixture apigatewayv2-sstr-traj-http-lambda-integration-request-forms step task#3; verdict mismatch; detail '$.message: value_mismatch (expected \'Unsupported PayloadFormatVersion: 2\', got \'PayloadFormatVersion 2 is not supported for integration of type AWS_PROXY\')'. Status matched at 400; only the message text diverged. No stub_path, no owned_by.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the wire corpus simparity-wire-aws-v1.
2. Cause 1: replay fixture apigatewayv2-authorizer-deployment-cache-status-codes, step task#7 - create an HTTP API, create a deployment, then PATCH /v2/apis/{apiId}/deployments/{deploymentId} with a new description and read the status line: the emulator answers 200 where the recording has 201.
3. Cause 2: replay fixture apigatewayv2-sstr-traj-http-lambda-integration-request-forms, step task#3 - POST /v2/apis/{apiId}/integrations with integrationType AWS_PROXY and payloadFormatVersion set to an unsupported value, and read $.message in the 400 body: the emulator's own 'PayloadFormatVersion <v> is not supported for integration of type AWS_PROXY' instead of AWS's 'Unsupported PayloadFormatVersion: <v>'.
