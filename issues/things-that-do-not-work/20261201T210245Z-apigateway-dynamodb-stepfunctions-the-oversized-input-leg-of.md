Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: apigateway__dynamodb__stepfunctions.apigw-sfn-jsonata-execution-input-size-limit-rejected
Issue-Key: apigateway__dynamodb__stepfunctions.apigw-sfn-jsonata-execution-input-size-limit-rejected|_poll_http#21|Timeout|time.sleep(interval_s)
Issue-Commit: 64e29f63efe77e90f5808f5ce8143be137a54544

# apigateway__dynamodb__stepfunctions: the oversized-input leg of a REST stage AWS integration to StartSyncExecution never answers — the check is killed at the 60 s cap with no status, so the 262144-byte input refusal is never observed

> _Note: this issue was identified against the code base at commit `64e29f63efe77e90f5808f5ce8143be137a54544`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StartSyncExecution

## Description
Cause 1 of 1: a deployed REST API stage whose POST/PUT methods are AWS integrations to `arn:aws:apigateway:<region>:states:action/StartSyncExecution` (credentials = a role allowing states:StartSyncExecution, passthroughBehavior=NEVER, a request template building {stateMachineArn, input}, and an integration response of `$input.json('$')`) produces no graded answer for this scenario: the check is killed at the 60 s harness cap with no HTTP status, body or error code recorded. Both legs it can consume the budget in are served by the emulator — the positive-control POST /items that must answer 200 with a SUCCEEDED StartSyncExecution document, and the oversized PUT /items/{id} whose mapped execution input exceeds the Step Functions limit — and each is polled with an accept predicate of `status == 200`, so an answer that is never 200 (or never arrives) exhausts the budget. A previously filed issue for the same integration shape, 20261127T214652Z-apigateway-stepfunctions-a-rest-stage-with-an-aws.md (StartExecution/StartSyncExecution through a REST stage never answers), is marked FIXED and its five checks now pass; it does not carry this check's replay key, and this check still reaches no verdict, so the JSONata-mode EXPRESS/oversized-input path of that same relay is reported here.

AWS: StartSyncExecution answers promptly. Smithy: StartSyncExecutionInput member `input` is @length(min 0, max 262144), so a mapped execution input of ~300,000 bytes violates the modelled constraint and the call is refused before any execution starts, with a ValidationException whose message cites the 262144-byte limit (the recording asserts the error document's `__type` ends with `ValidationException` and its `message` contains `262144`). Relayed through this method's integration response the refusal is handed to the client as HTTP 200 with the backend's own `{"__type": ..., "message": ...}` document as the body (StartSyncExecution's own HTTP status on this AWS-integration relay is 200, and the integration response template passes the backend document through verbatim). Because the call is refused before an execution starts, the DynamoDB item written by the positive control must be left UNCHANGED (name="Widget", value="blue"). Fixed text of the requirement: the error code `ValidationException` and a message citing the limit `262144`; the variable parts are the member name and the actual input size taken from the request. Values such as the item id and table name are per-run and are not part of the requirement.

Emulator: `Error: Check timed out after 60.0s` — no status, no body, no error code is produced for either the positive-control create or the oversized update, so neither the 200/SUCCEEDED document nor the ValidationException refusal can be observed.

Why: a client that fronts Step Functions with an API Gateway AWS integration gets a hang instead of either the synchronous execution result or the input-size refusal, so no timeout, retry or error-handling path on that client can work; and because nothing answers, a caller cannot tell whether an oversized request was rejected or silently applied to the underlying DynamoDB item.

Fix: the execute-api AWS-integration relay for the Step Functions `states:action/StartSyncExecution` target (request-template rendering of the execution input, role assumption, and the integration-response relay of the backend's refusal document), together with StartSyncExecution's own input-length validation in the Step Functions data plane, which must refuse an input over 262144 bytes with ValidationException rather than leaving the call unanswered.

Traces: apigateway__dynamodb__stepfunctions.apigw-sfn-jsonata-execution-input-size-limit-rejected.

## Evidence
Expected: the PUT through the stage returns HTTP 200 whose body is the backend's refusal document — `__type` ending in `ValidationException` and a `message` citing the 262144-byte StartSyncExecution input limit (Smithy: StartSyncExecutionInput.input @length max 262144) — and the DynamoDB item created by the positive control is still name="Widget", value="blue" because no execution was started.
Actual: `Error: Check timed out after 60.0s`. No HTTP status, no response body and no error code were recorded for the positive-control POST /items or for the oversized PUT /items/{id}; both are polled with an accept predicate of status == 200 and neither reached it inside the harness budget.

## Steps to Reproduce
1. CreateTable (PAY_PER_REQUEST, hash key `id` S) and wait for ACTIVE.
2. CreateStateMachine type=EXPRESS with QueryLanguage=JSONata and Task states using `arn:aws:states:::aws-sdk:dynamodb:putItem` / `:updateItem` against that table, with a role trusting states.amazonaws.com.
3. CreateRole trusting apigateway.amazonaws.com with an inline policy allowing states:StartSyncExecution on the state machine.
4. CreateRestApi (REGIONAL); add /items and /items/{id}; PutMethod POST and PUT (authorizationType NONE); PutIntegration type=AWS, integrationHttpMethod=POST, uri=arn:aws:apigateway:<region>:states:action/StartSyncExecution, credentials=<role ARN>, passthroughBehavior=NEVER, requestTemplates mapping the body/path into {"stateMachineArn": ..., "input": "..."}; PutMethodResponse 200 and PutIntegrationResponse 200 with responseTemplates {"application/json": "$input.json('$')"}; CreateDeployment + stage `live`.
5. POST /items with {id, name: "Widget", value: "blue"} — expect 200 and status SUCCEEDED.
6. PUT /items/{id} with {"name": "Widget Pro", "value": "x"*300000} — expect 200 whose body is a ValidationException citing 262144, and GetItem to still show name="Widget", value="blue".
7. Observe that no response is returned for either leg and the check is killed at 60 s.
