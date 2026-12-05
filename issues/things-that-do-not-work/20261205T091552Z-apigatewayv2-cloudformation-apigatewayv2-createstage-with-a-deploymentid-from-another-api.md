Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: apigatewayv2__cloudformation.deploy-apigatewayv2-cfn-deployment-getatt-id-staged-on-another-api-rejected
Issue-Key: apigatewayv2__cloudformation.deploy-apigatewayv2-cfn-deployment-getatt-id-staged-on-another-api-rejected|run#29|AssertionError|assert got == ("BadRequestException", "Deployment id does not exist"), (
Issue-Commit: 0bd78cb06818d38569ce8d68192f12f730cc184b

# apigatewayv2 CreateStage with a DeploymentId from another API is refused 404 NotFoundException "Invalid Deployment identifier specified" instead of 400 BadRequestException "Deployment id does not exist"

> _Note: this issue was identified against the code base at commit `0bd78cb06818d38569ce8d68192f12f730cc184b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateStage

## Description
One net-new root cause in the apigatewayv2 stage-creation surface.

Cause 1 of 1: CreateStage classifies a cross-API DeploymentId as a not-found condition instead of a bad request, and words the refusal itself.

AWS: Smithy (services/service-com-amazonaws-apigatewayv2-apigatewayv2/smithy-model/com-amazonaws-apigatewayv2-apigatewayv2.json) models CreateStage as POST /v2/apis/{ApiId}/stages with success 201 and errors BadRequestException (httpError 400), ConflictException (409), NotFoundException (404), TooManyRequestsException (429); DeploymentId is an optional input member targeting Id. The model does not say which error covers a DeploymentId that belongs to a different API, so for that rule this is recorded behavior only: AWS refuses CreateStage whose DeploymentId names a deployment minted by some OTHER api id with HTTP 400, error code BadRequestException and the message "Deployment id does not exist". That message is entirely fixed text — it has no variable parts: it names neither the supplied deployment id, nor the ApiId, nor the stage name. The recording also shows the refusal creates nothing: GetStages on the other API still lists no stages afterwards, while the identical CreateStage against the deployment's OWN ApiId succeeds and the resulting stage reports that DeploymentId.

Emulator: the same call is refused with error code NotFoundException and the message "Invalid Deployment identifier specified" (per the modeled httpError for that shape, HTTP 404). Both the code and the wording diverge; only the fact of refusal matches.

Why: a client relying on AWS's behavior branches on the error code. BadRequestException/400 is a permanent, non-retryable input error — the caller passed an id that does not belong to this API and must fix the request. NotFoundException/404 reads as "the thing I addressed does not exist yet", which SDK retry wrappers, CloudFormation-style resource providers and IaC tools treat as a transient/eventual-consistency state: they poll, re-create the API, or report the API (not the DeploymentId) as missing. A caller matching on the documented sentence "Deployment id does not exist" also never matches, so cross-API deployment staging is silently misdiagnosed.

Fix: the CreateStage handler's DeploymentId validation in the apigatewayv2 service crate. When DeploymentId resolves to no deployment of the request's ApiId (including the case where it resolves to a deployment of a different API), it must answer the modeled BadRequestException with AWS's fixed sentence, rather than reusing the deployment-lookup NotFoundException path and the emulator-authored "Invalid Deployment identifier specified" wording. The existing behaviour of creating nothing on refusal is already correct and must be kept.

Traces: apigatewayv2__cloudformation.deploy-apigatewayv2-cfn-deployment-getatt-id-staged-on-another-api-rejected (the check first proves Fn::GetAtt DeploymentId, Ref, GetDeployments, GetStage and the physical resource id all agree and survive an in-place update — those all pass; it fails only on this refusal).

## Evidence
Failing check: apigatewayv2__cloudformation.deploy-apigatewayv2-cfn-deployment-getatt-id-staged-on-another-api-rejected [mismatch]

Call under test (check source, lines 5439-5444 of the replay report):
    got = _refusal(lambda: agw.create_stage(ApiId=other_id, StageName="probe",
                                            DeploymentId=dep_id))
    assert got == ("BadRequestException", "Deployment id does not exist")
where dep_id is the DeploymentId of a Deployment created on api_id and other_id is a different API in the same stack.

Expected (AWS, recorded): HTTP 400, Code=BadRequestException, Message="Deployment id does not exist"; no stage created on the other API.
Actual (emulator): Code=NotFoundException, Message="Invalid Deployment identifier specified".

Replay output:
    AssertionError: staging the deployment on another API gave ('NotFoundException', 'Invalid Deployment identifier specified')

Message breakdown: "Deployment id does not exist" is 100% fixed text; there are no request- or state-derived substitutions to fill in.

## Steps to Reproduce
1. Create two ApiGatewayV2 APIs in the same account/region: API A and API B (the check does this with a CloudFormation stack declaring two AWS::ApiGatewayV2::Api resources plus a Deployment and a 'live' Stage on A).
2. Create a Deployment on API A and note its DeploymentId D (Fn::GetAtt DeploymentId / Ref of the Deployment, or apigatewayv2 GetDeployments ApiId=A).
3. Call apigatewayv2 CreateStage(ApiId=B, StageName='probe', DeploymentId=D).
4. Observe the refusal: AWS answers HTTP 400 BadRequestException with Message "Deployment id does not exist"; the emulator answers NotFoundException with Message "Invalid Deployment identifier specified".
5. Confirm GetStages(ApiId=B) lists no stages, and that CreateStage(ApiId=A, StageName='probe', DeploymentId=D) succeeds and reports DeploymentId=D (both already hold in the emulator).
