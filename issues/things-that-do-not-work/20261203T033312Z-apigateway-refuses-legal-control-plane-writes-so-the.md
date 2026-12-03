Issue-Source: trace-sweep-divergence
Issue-Trace: apigateway-mock-integration-connection-type-enum-rejected-on-put-and-patch
Issue-Step: task#5
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: apigateway-mock-integration-connection-type-enum-rejected-on-put-and-patch apigateway-stage-variable-name-value-and-length-constraints
Issue-Shape-Id: com.amazonaws.apigateway#BackplaneControlService
Issue-Key: apigateway|UpdateIntegration|2xx->4xx|$.passthroughBehavior
Issue-Key: apigateway|UpdateIntegration|2xx->4xx|$.timeoutInMillis
Issue-Key: apigateway|UpdateIntegration|2xx->4xx|status
Issue-Key: apigateway|CreateStage|2xx->4xx|$.createdDate
Issue-Key: apigateway|CreateStage|2xx->4xx|$.lastUpdatedDate
Issue-Key: apigateway|CreateStage|2xx->4xx|$.stageName
Issue-Key: apigateway|CreateStage|2xx->4xx|status
Issue-Key: apigateway|GetStage|2xx->4xx|$.createdDate
Issue-Key: apigateway|GetStage|2xx->4xx|$.lastUpdatedDate
Issue-Key: apigateway|GetStage|2xx->4xx|$.stageName
Issue-Key: apigateway|GetStage|2xx->4xx|status
Issue-Related: 20261130T050522Z-apigateway-rest-control-plane-views-and-refusals-diverge.md
Issue-Commit: f1957ac3f3a48fa2d91733ba48ec16a485e7b7ed

# apigateway refuses legal control-plane writes, so the integration patch and the stage never land (3 causes)

> _Note: this issue was identified against the code base at commit `f1957ac3f3a48fa2d91733ba48ec16a485e7b7ed`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
UpdateIntegration

## Description
THREE net-new causes on the apigateway (REST, BackplaneControlService) wire surface sharing ONE fault: a control-plane write AWS ACCEPTS is refused 400 by the emulator's own validation, so the object never enters state and the read-back that follows cannot find it. ALL THREE must be closed before this issue is submitted.

Cause 1 of 3: UpdateIntegration refuses a PATCH on a MOCK integration that AWS applies and answers 200 (fixture apigateway-mock-integration-connection-type-enum-rejected-on-put-and-patch, step task#5).
AWS: Smithy apigateway UpdateIntegration - PATCH /restapis/{restApiId}/resources/{resourceId}/methods/{httpMethod}/integration, success code 200, input {restApiId/resourceId/httpMethod @httpLabel @required, patchOperations: ListOfPatchOperation}, output Integration{type, httpMethod, uri, connectionType, connectionId, credentials, requestParameters, requestTemplates, passthroughBehavior, contentHandling, timeoutInMillis, cacheNamespace, cacheKeyParameters, integrationResponses, tlsConfig, responseTransferMode, integrationTarget}; errors BadRequestException 400, ConflictException 409, NotFoundException 404, LimitExceededException/TooManyRequestsException 429, UnauthorizedException 401. The model does not state which patches are admissible, so this is RECORDED BEHAVIOR ONLY: for this fixture's patch leg against the MOCK integration created earlier in the same fixture, AWS answers 200 and returns the integration view - type MOCK, passthroughBehavior WHEN_NO_MATCH, requestTemplates with the application/json mapping template, responseTransferMode BUFFERED, timeoutInMillis 29000, cacheKeyParameters empty, cacheNamespace equal to the integration's resource id - and NO connectionType member at all for a MOCK integration. So the admissible-patch set AWS applies here is wider than what the emulator enforces, and a MOCK integration carries no connectionType in AWS's view.
Emulator: answers 400 instead of 200 and serves none of those members (every member above is reported missing). The recording asserts no message on this step, so only the status and the absent integration view are evidenced; the emulator's refusal text is not graded here. Hypothesis: the same connectionType handling that makes the emulator store and echo connectionType='INTERNET' on a MOCK integration - the PutIntegration/GetIntegration clusters of this very fixture (task#4, task#6), which open issue 20261130T050522Z-apigateway-rest-control-plane-views-and-refusals-diverge.md owns - also makes its patch validator reject the connectionType patch leg AWS accepts.
Why: UpdateIntegration is how every client, CloudFormation/CDK update and console edit changes an existing integration. A legal patch refused 400 means the integration keeps its old configuration, the caller sees a validation failure AWS never raises, and a stack update or deploy pipeline fails at a step that works against AWS.
Fix: the UpdateIntegration handler's patchOperations validator (and the shared integration model it validates against) - accept the patch paths/values AWS accepts for the integration type under test and answer 200 with the integration view, instead of refusing with BadRequestException.
Traces: apigateway-mock-integration-connection-type-enum-rejected-on-put-and-patch#task#5 (UpdateIntegration, expected 200, got 400, keys $.type/$.cacheNamespace/$.cacheKeyParameters/$.passthroughBehavior/$.requestTemplates/$.responseTransferMode/$.timeoutInMillis + status, affected_count 1).

Cause 2 of 3: CreateStage refuses a stage-variable VALUE that AWS accepts, so the stage is never created (fixture apigateway-stage-variable-name-value-and-length-constraints, step task#11).
AWS: Smithy apigateway CreateStage - POST /restapis/{restApiId}/stages, success code 201, input {restApiId @httpLabel @required, stageName @required, deploymentId @required, description, cacheClusterEnabled (default false), cacheClusterSize, variables: MapOfStringToString, documentationVersion, canarySettings, tracingEnabled, tags}, output Stage; errors BadRequestException 400, ConflictException 409, NotFoundException 404, LimitExceededException/TooManyRequestsException 429, UnauthorizedException 401. Stage$variables is documented 'A map that defines the stage variables for a Stage resource. Variable names can have alphanumeric and underscore characters, and the values must match [A-Za-z0-9-._~:/?#&=,]+'. The RECORDING is authoritative about what the service actually enforces, and it shows AWS answering 201 for a variables map whose VALUE contains a space, returning the created Stage with that value stored verbatim (cacheClusterEnabled false, cacheClusterStatus NOT_AVAILABLE, methodSettings {}, tracingEnabled false, the requested stageName and deploymentId, createdDate/lastUpdatedDate). The same fixture's earlier step shows AWS DOES refuse an invalid variable NAME (with the message 'Invalid stage variable name: <name>.  Please use names with only word characters.'), so the service enforces the name rule and not the documented value pattern on this path.
Emulator: answers 400 and creates nothing. Its refusal reuses the model's documentation sentence as the message - 'Variable names can have alphanumeric and underscore characters, and the values must match [A-Za-z0-9-._~:/?#&=,]+' (the fixed text of the emulator's own validator, as seen on the sibling cluster of this fixture) - for a request AWS answers 201 to.
Why: stage variables routinely carry human-readable configuration whose values contain spaces. A CreateStage AWS accepts being refused 400 means the stage never exists on the emulator, so deployments, invokes and every later read of that stage fail, and a client or IaC template that works against AWS cannot bring up its stage at all.
Fix: the CreateStage handler's stage-variable validation - apply the rule the service actually enforces (reject invalid variable NAMES with AWS's message; do not reject a value a space appears in) and store the variables map as given.
Traces: apigateway-stage-variable-name-value-and-length-constraints#task#11 (CreateStage, expected 201, got 400, keys $.stageName/$.variables/$.deploymentId/$.cacheClusterEnabled/$.cacheClusterStatus/$.methodSettings/$.tracingEnabled/$.createdDate/$.lastUpdatedDate + status, affected_count 1).

Cause 3 of 3: the read-back of that stage answers 404 where AWS answers 200 (fixture apigateway-stage-variable-name-value-and-length-constraints, step task#12). This is a SEPARATE replay cluster that the same fix must close, and it must be re-replayed to confirm it.
AWS: Smithy apigateway GetStage - GET /restapis/{restApiId}/stages/{stageName}, success code 200, output Stage{deploymentId, clientCertificateId, stageName, description, cacheClusterEnabled, cacheClusterSize, cacheClusterStatus, methodSettings, variables, documentationVersion, accessLogSettings, canarySettings, tracingEnabled, webAclArn, tags, createdDate, lastUpdatedDate}; errors BadRequestException 400, ConflictException 409, NotFoundException 404, LimitExceededException/TooManyRequestsException 429, UnauthorizedException 401. The recording shows 200 with the stage created in cause 2, its variables map still carrying the space-bearing value and cacheClusterStatus NOT_AVAILABLE, methodSettings {}.
Emulator: answers 404 with no Stage members at all, because cause 2 refused the create, so the stage name the step reads was never persisted.
Why: a client that successfully created a stage against AWS and then reads it back gets NotFoundException from the emulator - the resource silently does not exist, which breaks every subsequent deploy/invoke/update in the flow.
Fix: no separate fix is expected beyond cause 2 (the CreateStage validation); verify by replaying this step, which must answer 200 with the stored variables once the stage is created.
Traces: apigateway-stage-variable-name-value-and-length-constraints#task#12 (GetStage, expected 200, got 404, keys $.stageName/$.variables/$.deploymentId/$.cacheClusterEnabled/$.cacheClusterStatus/$.methodSettings/$.tracingEnabled/$.createdDate/$.lastUpdatedDate + status, affected_count 1).

Related but NOT covering: open issue 20261130T050522Z-apigateway-rest-control-plane-views-and-refusals-diverge.md owns the PutIntegration/GetIntegration connectionType clusters of the SAME fixture (task#4 and task#6) but not the UpdateIntegration 200->400 cluster of cause 1; open issue 20261130T050522Z-apigateway-accepts-control-plane-requests-aws-refuses-so.md covers the opposite direction (requests AWS refuses and the emulator accepts, including task#13/task#14 of the stage-variable fixture); open issue 20261128T021230Z-apigateway-badrequestexception-messages-diverge-from-aws-wording-on.md owns the task#9 message-wording cluster of the stage-variable fixture, not these refusals of legal writes. All three clusters here are reported with stub_path "" and owned_by [].

## Evidence
Replay summary: trace_set_id simparity-wire-aws-v1, emulator_up true ('/__admin/health answered 200 and the :41299 data listener accepts'), 238 fixtures replayed, 2301 steps (2244 passed, 57 mismatched, 0 errored, 0 blocked), score 97.5%, 41 divergence clusters, bootstrap_signal false. All three clusters below: stub_path "", owned_by [].

Cause 1 - fixture apigateway-mock-integration-connection-type-enum-rejected-on-put-and-patch, step task#5, service apigateway, operation UpdateIntegration, verdict mismatch, affected_count 1:
  divergence_key: service=apigateway|UpdateIntegration|status=200->400|keys=$.cacheKeyParameters,$.cacheNamespace,$.passthroughBehavior,$.requestTemplates,$.responseTransferMode,$.timeoutInMillis,$.type,status
  status: expected 200, got 400
  $.type: missing (expected 'MOCK', got None)
  $.passthroughBehavior: missing (expected 'WHEN_NO_MATCH', got None)
  $.requestTemplates: missing (expected {'application/json': '{"statusCode": 200}'}, got None)
  $.responseTransferMode: missing (expected 'BUFFERED', got None)
  $.timeoutInMillis: missing (expected 29000, got None)
  $.cacheKeyParameters: missing (expected [], got None)
  $.cacheNamespace: missing (expected '1o0kio970w', got None) - a per-run resource id; the requirement is that cacheNamespace is present and equals the integration's resource id, not this literal.
  No connectionType member is expected in AWS's 200 view of this MOCK integration. The recording asserts no $.message on this step, so the emulator's 400 error code and message are not graded here - the divergence is that a write AWS applies is refused.
  Context from the same fixture (owned elsewhere): task#4 PutIntegration 201 reports '$.connectionType: unexpected_present (expected None, got INTERNET)' and task#6 GetIntegration 200 the same, i.e. the emulator attaches connectionType to a MOCK integration AWS leaves unset.
  Smithy: UpdateIntegration PATCH /restapis/{restApiId}/resources/{resourceId}/methods/{httpMethod}/integration, code 200, output Integration; errors BadRequestException 400 / ConflictException 409 / NotFoundException 404 / LimitExceededException 429 / TooManyRequestsException 429 / UnauthorizedException 401.

Cause 2 - fixture apigateway-stage-variable-name-value-and-length-constraints, step task#11, service apigateway, operation CreateStage, verdict mismatch, affected_count 1:
  divergence_key: service=apigateway|CreateStage|status=201->400|keys=$.cacheClusterEnabled,$.cacheClusterStatus,$.createdDate,$.deploymentId,$.lastUpdatedDate,$.methodSettings,$.stageName,$.tracingEnabled,$.variables,status
  status: expected 201, got 400
  $.variables: missing (expected {'k': 'has space'}, got None) - a variables map whose VALUE contains a space, accepted and stored by AWS.
  $.stageName: missing (expected 'spaced-value', got None); $.deploymentId: missing (expected 'rb7aq0', got None - per-run id); $.cacheClusterEnabled: missing (expected False); $.cacheClusterStatus: missing (expected 'NOT_AVAILABLE'); $.methodSettings: missing (expected {}); $.tracingEnabled: missing (expected False); $.createdDate / $.lastUpdatedDate: missing (shape-asserted only).
  Sibling cluster of the same fixture (task#9, owned by 20261128T021230Z): AWS's message for an invalid variable NAME is 'Invalid stage variable name: bad-name.  Please use names with only word characters.' while the emulator answers 'Variable names can have alphanumeric and underscore characters, and the values must match [A-Za-z0-9-._~:/?#&=,]+' - the emulator's own validator sentence, which is the same validator refusing the legal value here.
  Smithy: CreateStage POST /restapis/{restApiId}/stages, code 201, output Stage; Stage$variables doc 'A map that defines the stage variables for a Stage resource. Variable names can have alphanumeric and underscore characters, and the values must match [A-Za-z0-9-._~:/?#&=,]+' - the recording shows the service does not enforce that value pattern on this path.

Cause 3 - fixture apigateway-stage-variable-name-value-and-length-constraints, step task#12, service apigateway, operation GetStage, verdict mismatch, affected_count 1:
  divergence_key: service=apigateway|GetStage|status=200->404|keys=$.cacheClusterEnabled,$.cacheClusterStatus,$.createdDate,$.deploymentId,$.lastUpdatedDate,$.methodSettings,$.stageName,$.tracingEnabled,$.variables,status
  status: expected 200, got 404
  $.stageName: missing (expected '{{stage_spaced_created}}' - the stage created at task#11, got None); $.variables: missing (expected {'k': 'has space'}, got None); $.cacheClusterEnabled False, $.cacheClusterStatus 'NOT_AVAILABLE', $.methodSettings {}, $.tracingEnabled False, $.deploymentId 'rb7aq0' and the two shape-asserted dates all missing.
  Smithy: GetStage GET /restapis/{restApiId}/stages/{stageName}, code 200, output Stage; errors include NotFoundException 404.

Per-run values (generated rest-api/resource/deployment/stage ids, hosts, ports, timestamps, request ids) are not requirements; the requirements here are the STATUS and the presence of the view AWS returns for a write it accepts.

## Steps to Reproduce
1. git_clone(), then replay_wire_corpus(); all three clusters appear with stub_path "" and owned_by [].

Cause 1 (UpdateIntegration):
  a. Replay fixture apigateway-mock-integration-connection-type-enum-rejected-on-put-and-patch and stop at step task#5 (task#1-#4 create the rest api, resource, method and the MOCK integration; task#5 is the PATCH leg; task#6 reads the integration back).
  b. By hand: CreateRestApi, CreateResource, PutMethod, PutIntegration{type: MOCK, requestTemplates: {'application/json': '{"statusCode": 200}'}}, then PATCH /restapis/{id}/resources/{rid}/methods/{m}/integration with the fixture's patchOperations.
     Expected: 200 with the integration view - type MOCK, passthroughBehavior WHEN_NO_MATCH, requestTemplates as set, responseTransferMode BUFFERED, timeoutInMillis 29000, cacheKeyParameters [], cacheNamespace = the resource id, and no connectionType member.
     Actual: 400, no integration body.

Cause 2 (CreateStage):
  a. Replay fixture apigateway-stage-variable-name-value-and-length-constraints and stop at step task#11.
  b. By hand: CreateRestApi + CreateDeployment, then POST /restapis/{id}/stages with {"stageName":"spaced-value","deploymentId":"<id>","variables":{"k":"has space"}}.
     Expected: 201 with the Stage, variables {"k":"has space"} stored verbatim, cacheClusterEnabled false, cacheClusterStatus NOT_AVAILABLE, methodSettings {}, tracingEnabled false.
     Actual: 400 and no stage created; the refusal reuses the emulator's own sentence about the [A-Za-z0-9-._~:/?#&=,]+ value pattern.
  c. For contrast, POST the same stage with an invalid variable NAME ('bad-name'): AWS does refuse that one, with 'Invalid stage variable name: bad-name.  Please use names with only word characters.'

Cause 3 (GetStage, same fixture, step task#12):
  a. After cause 2's create, GET /restapis/{id}/stages/spaced-value.
     Expected: 200 with the stage and its space-bearing variable value.
     Actual: 404 - the stage was never persisted because the create was refused. Re-replay this step after fixing cause 2 to confirm it answers 200.
