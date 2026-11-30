Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: apigateway__cloudformation.deploy-apigateway-gateway-response-invalid-status-code-rejected apigateway__cloudformation.deploy-cfn-documentation-part-location-change-replaces-part apigateway__cloudformation.deploy-cfn-documentation-version-restapi-change-replaces-version
Issue-Key: apigateway__cloudformation.deploy-apigateway-gateway-response-invalid-status-code-rejected|run#14|AssertionError|assert got == _REJECTED, f"GatewayResponse reason {got!r}, expected {_REJECTED!r}"
Issue-Key: apigateway__cloudformation.deploy-cfn-documentation-part-location-change-replaces-part|run#16|AssertionError|assert status == "UPDATE_COMPLETE", f"stack update settled at {status!r}"
Issue-Key: apigateway__cloudformation.deploy-cfn-documentation-version-restapi-change-replaces-version|run#16|AssertionError|assert got == want, f"planned change to the version: {got!r}, expected {want!r}"
Issue-Commit: c3798ea055fa242ca487bfc5ef2debd6f1bc32f4

# apigateway__cloudformation: 3 net-new causes — a GatewayResponse CREATE_FAILED reason omits the SDK attempt-count clause, a DocumentationPart Location change rolls the update back instead of replacing the part, and a DocumentationVersion RestApiId change is planned as a non-replacing Modify

> _Note: this issue was identified against the code base at commit `c3798ea055fa242ca487bfc5ef2debd6f1bc32f4`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateStack

## Description
Three independent, net-new causes in how CloudFormation drives AWS::ApiGateway::GatewayResponse, AWS::ApiGateway::DocumentationPart and AWS::ApiGateway::DocumentationVersion. They are reported together because they share one service heading (apigateway__cloudformation); each must be closed on its own. A fixer must close all THREE causes before submitting.

Related open issue which does NOT cover these failures: 20261127T214652Z-apigateway-cloudformation-5-net-new-causes-api-gateway.md. Its Cause 2/Cause 3 are keyed on the PHYSICAL-ID assertions of two of the same checks (`assert _physical_id(cfn, stack_id, "Snapshot") == f"{_LABEL}|{origin}"` and the GetAtt DocumentationPartId assertions). Those assertions now pass: both checks run further and fail at new assertions (the change-set plan, and the settled update status), so these causes are unowned by it. Cause 1 below is the same formatting family as 20261126T020058Z-apigateway-cloudformation-wafv2-a-create-failed-aws-wafv2.md (which owns only the AWS::WAFv2::WebACL duplicate-priority check and in which BOTH SDK clauses are absent); here only the attempt-count clause is missing, on an AWS::ApiGateway::GatewayResponse resource.

Cause 1 of 3: the CREATE_FAILED ResourceStatusReason of a refused AWS::ApiGateway::GatewayResponse omits the ` (SDK Attempt Count: <n>)` clause.
AWS: Smithy com.amazonaws.apigateway#BackplaneControlService: PutGatewayResponse.statusCode targets StatusCode with @pattern ^[1-5]\d\d$, and the operation models BadRequestException (errorKind client, httpError 400). A stack whose GatewayResponse declares a StatusCode outside that pattern is refused by API Gateway, CloudFormation fails the resource and rolls the stack back, and the CREATE_FAILED row's ResourceStatusReason is the handler message wrapped in its envelope PLUS the full SDK exception suffix:
  Resource handler returned message: "1 validation error detected: Value '<declared StatusCode>' at 'putGatewayResponseInput.statusCode' failed to satisfy constraint: Member must satisfy regular expression pattern: [1-5]\d\d (Service: ApiGateway, Status Code: 400, Request ID: <id>) (SDK Attempt Count: <n>)" (RequestToken: <token>, HandlerErrorCode: GeneralServiceException)
Fixed text, for this error class: `1 validation error detected: Value '` + the StatusCode taken from the template + `' at 'putGatewayResponseInput.statusCode' failed to satisfy constraint: Member must satisfy regular expression pattern: [1-5]\d\d (Service: ApiGateway, Status Code: ` + the HTTP status of the refusal + `, Request ID: ` + the per-call request id + `) (SDK Attempt Count: ` + the attempt count + `)`. The request id, request token and attempt count are per-run values which the check masks before comparing — the requirement is the presence and fixed text of BOTH parenthesised SDK clauses, not their values.
Emulator: everything is correct up to and including ` (Service: ApiGateway, Status Code: 400, Request ID: <id>)` and HandlerErrorCode GeneralServiceException, but the quoted handler message stops there: ` (SDK Attempt Count: <n>)` is absent.
Why: tooling and operators scrape that suffix to recover how many SDK attempts the failed resource call took (retry/throttle classification) alongside the service, status and request id; a client parsing the reason for the attempt-count clause finds nothing and cannot distinguish a first-attempt 4xx from a retried call.
Fix: the CloudFormation resource-provider error path that formats a downstream service refusal into ResourceStatusReason for the AWS::ApiGateway::* providers — the envelope builder must append the SDK attempt-count clause after the Service/Status Code/Request ID clause. The API Gateway refusal itself is already correct.
Traces: apigateway__cloudformation.deploy-apigateway-gateway-response-invalid-status-code-rejected

Cause 2 of 3: changing an AWS::ApiGateway::DocumentationPart's Location fails the stack update instead of replacing the part.
AWS: recorded behavior only (the resource schema makes Location create-only; the Smithy model has no update operation that can move a part's location — UpdateDocumentationPart cannot change Location). An in-place template edit that moves the part from Location {"Type": "API"} to {"Type": "RESOURCE", "Path": "/"} is a replacement: CloudFormation creates a new documentation part, deletes the old one, settles the stack at UPDATE_COMPLETE, leaves the RestApi's physical id unchanged, publishes a NEW part id as the resource's physical id, GetDocumentationPart on the replaced id is refused NotFoundException "Invalid Documentation part identifier specified", and GetDocumentationParts(restApiId, type="API") is then empty.
Emulator: the update never completes — the stack settles at UPDATE_ROLLBACK_COMPLETE, so the part is never moved and the stack is left in a rolled-back state.
Why: a template change AWS accepts breaks the stack; a client that documents a resource path after documenting the API cannot deploy that change at all, and the stack is left needing manual recovery.
Fix: the AWS::ApiGateway::DocumentationPart resource provider's update path — classify Location as create-only and perform the create-then-delete replacement rather than failing the resource update.
Traces: apigateway__cloudformation.deploy-cfn-documentation-part-location-change-replaces-part

Cause 3 of 3: a change set that points an AWS::ApiGateway::DocumentationVersion at another RestApi previews a non-replacing Modify.
AWS: recorded behavior only (RestApiId is create-only on AWS::ApiGateway::DocumentationVersion; the version's identity is `<label>|<rest api id>`). DescribeChangeSet for an update whose DocumentationVersion RestApiId changes from one API in the template to another reports the resource change with Action="Modify", Replacement="True", and a Details entry whose Target.Name is "RestApiId" and Target.RequiresRecreation is "Always". Executing it moves the label: the resource's physical id becomes `<label>|<new api id>`, GetDocumentationVersion on the new API answers, the first API is refused NotFoundException "Invalid Documentation version specified", and neither RestApi is replaced.
Emulator: the same plan is previewed as Action="Modify" with Replacement="False" and the RestApiId detail carrying RequiresRecreation="Never".
Why: the change set is the contract a client reviews before executing. A plan that says a create-only change is an in-place modify makes replacement-blocking review gates (cfn deploy / CDK diff / a change-set approval step that refuses Replacement=True) pass on a change that must recreate the resource, so the executed update does not match the approved plan.
Fix: the AWS::ApiGateway::DocumentationVersion resource schema / the change-set classifier that derives Replacement and per-property RequiresRecreation — RestApiId must be create-only (RequiresRecreation Always, Replacement True).
Traces: apigateway__cloudformation.deploy-cfn-documentation-version-restapi-change-replaces-version

## Evidence
Cause 1 — check apigateway__cloudformation.deploy-apigateway-gateway-response-invalid-status-code-rejected, verdict [mismatch]:
  AssertionError: GatewayResponse reason ("1 validation error detected: Value '999' at 'putGatewayResponseInput.statusCode' failed to satisfy constraint: Member must satisfy regular expression pattern: [1-5]\\d\\d (Service: ApiGateway, Status Code: 400, Request ID: <id>)", 'GeneralServiceException'), expected ("1 validation error detected: Value '999' at 'putGatewayResponseInput.statusCode' failed to satisfy constraint: Member must satisfy regular expression pattern: [1-5]\\d\\d (Service: ApiGateway, Status Code: 400, Request ID: <id>) (SDK Attempt Count: <n>)", 'GeneralServiceException')
Expected: the quoted handler message ends with ` (Service: ApiGateway, Status Code: 400, Request ID: <id>) (SDK Attempt Count: <n>)`. Actual: it ends after `Request ID: <id>)`. '999' is the StatusCode the template declared (a value, not fixed text); the request id and attempt count are per-run and are masked to <id>/<n> by the check before comparison, so the divergence is the missing clause itself, not a value.

Cause 2 — check apigateway__cloudformation.deploy-cfn-documentation-part-location-change-replaces-part, verdict [mismatch]:
  AssertionError: stack update settled at 'UPDATE_ROLLBACK_COMPLETE'
Expected: UPDATE_COMPLETE, then a new documentation part id, the same RestApi physical id, NotFoundException "Invalid Documentation part identifier specified" for the replaced part, and no API-level parts left. Actual: the update rolls back, so none of those states is reached. Everything before the update passes: the stack reaches CREATE_COMPLETE and the first part reads back with location type API and the declared properties.

Cause 3 — check apigateway__cloudformation.deploy-cfn-documentation-version-restapi-change-replaces-version, verdict [mismatch]:
  AssertionError: planned change to the version: ('Modify', 'False', [('RestApiId', 'Never')]), expected ('Modify', 'True', [('RestApiId', 'Always')])
Expected: DescribeChangeSet reports Replacement 'True' with Details Target RestApiId / RequiresRecreation 'Always'. Actual: Replacement 'False' and RequiresRecreation 'Never'. Everything before the plan passes: the stack reaches CREATE_COMPLETE, the version's physical id is '<label>|<first api id>' and the label is listed on the first API only.

## Steps to Reproduce
Cause 1:
1. CreateStack with an AWS::ApiGateway::RestApi and an AWS::ApiGateway::GatewayResponse whose StatusCode is outside ^[1-5]\d\d$ (e.g. "999").
2. Poll DescribeStacks until the stack settles — it correctly reaches ROLLBACK_COMPLETE.
3. DescribeStackEvents and read ResourceStatusReason on the GatewayResponse row with ResourceStatus CREATE_FAILED.
4. Expect: Resource handler returned message: "1 validation error detected: Value '999' at 'putGatewayResponseInput.statusCode' failed to satisfy constraint: Member must satisfy regular expression pattern: [1-5]\d\d (Service: ApiGateway, Status Code: 400, Request ID: <id>) (SDK Attempt Count: <n>)" (RequestToken: <token>, HandlerErrorCode: GeneralServiceException).
5. Observed: the same string with ` (SDK Attempt Count: <n>)` absent.

Cause 2:
1. CreateStack with an AWS::ApiGateway::RestApi plus an AWS::ApiGateway::DocumentationPart whose Location is {"Type": "API"}; wait for CREATE_COMPLETE.
2. UpdateStack with the same template except Location {"Type": "RESOURCE", "Path": "/"}.
3. Poll DescribeStacks until it settles. Expect UPDATE_COMPLETE with a new part id (the RestApi id unchanged) and NotFoundException on the old part id; observed UPDATE_ROLLBACK_COMPLETE.

Cause 3:
1. CreateStack with two AWS::ApiGateway::RestApi resources (Origin, Target) and an AWS::ApiGateway::DocumentationVersion whose RestApiId refs Origin; wait for CREATE_COMPLETE.
2. CreateChangeSet for the same template with the version's RestApiId refs Target, and DescribeChangeSet.
3. Expect the version's ResourceChange: Action Modify, Replacement 'True', Details Target {Name: RestApiId, RequiresRecreation: Always}; observed Replacement 'False' and RequiresRecreation 'Never'.
4. Or replay the check ids in trace_ids.
