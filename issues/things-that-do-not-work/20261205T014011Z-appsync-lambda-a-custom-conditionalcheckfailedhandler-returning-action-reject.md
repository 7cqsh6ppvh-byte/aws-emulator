Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: appsync__lambda.vtl-update-custom-condition-handler-reject-rejected-item-kept
Issue-Key: appsync__lambda.vtl-update-custom-condition-handler-reject-rejected-item-kept|run#41|AssertionError|assert len(errors) == 1 and errors[0].get("errorType") == (
Issue-Commit: d0dff04b7791c67f6cc5f830ec3f8e01ed697a51

# appsync__lambda: a Custom conditionalCheckFailedHandler returning {"action":"reject"} is served as a clean null field — the DynamoDB:ConditionalCheckFailedException error and its current-item data never reach the client

> _Note: this issue was identified against the code base at commit `d0dff04b7791c67f6cc5f830ec3f8e01ed697a51`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
UpdateItem

## Description
Cause 1 of 1: when a VTL UpdateItem's `condition` fails and the resolver's `conditionalCheckFailedHandler` is {"strategy": "Custom", "lambdaArn": <fn>}, the handler's `reject` verdict must surface a GraphQL error; the emulator answers a bare null field with no `errors` member.

AWS: not modeled in Smithy — the AppSync model (services/service-com-amazonaws-appsync-awsdeepdishcontrolplaneservice/smithy-model/com-amazonaws-appsync-awsdeepdishcontrolplaneservice.json) models only resolver-level SyncConfig/ConflictHandlerType/ConflictDetectionType and says nothing about the request object's `condition.conditionalCheckFailedHandler`; this is documented resolver mapping-template behavior plus recorded behavior. When the table refuses the conditional UpdateItem, AppSync invokes the named Lambda with the failed condition's context and honours its verdict. For `{"action": "reject"}` the recording shows HTTP 200 whose `data` is {"<field>": null} together with exactly ONE GraphQL error: `errorType` is the fixed string `DynamoDB:ConditionalCheckFailedException`; `message` begins with the fixed text `The conditional request failed`, followed by the SDK suffix ` (Service: DynamoDb, Status Code: 400, Request ID: <per-request id>) (SDK Attempt Count: <n>)` — the service name and the 400 are fixed for this error class, the request id and attempt count are per-run values and not part of the template; and the error carries a `data` member holding the item's CURRENT stored value as the schema's field shape (in the recording {"id": <the card id>, "label": "final", "rev": 2} — the member names are the requirement, the values come from the stored row). The stored item is left untouched. For `{"action": "discard"}` the same failed condition answers normally instead: no `errors`, `data.<field>` = the item's current value, item still untouched.
Emulator: the same stale-revision mutation (relabel at rev 1 against a stored rev 2) answers `{'data': {'relabel': None}}` — the write is withheld, but there is no `errors` member at all, so neither the `DynamoDB:ConditionalCheckFailedException` errorType, nor the `The conditional request failed` message, nor the error's current-item `data` payload is served. The handler's `reject` verdict is indistinguishable on the wire from its `discard` verdict (and from a field that simply resolved to null).
Why: this is the optimistic-concurrency path. A client issuing a compare-and-set relabel gets no signal that its revision was stale: it cannot branch on the conflict, cannot read the current value out of the error's `data` to rebase and retry, and will treat a lost update as a successful no-op. Code that distinguishes a rejected conflict from a deliberately discarded one (the whole point of configuring a Custom handler) cannot do so at all, and `$ctx.error` branches in the response template never fire.
Why it is not already covered: the open issue issues/things-that-do-not-work/20261129T041500Z-appsync-dynamodb-conflict-handler-event-api-and-js-resolver.md concerns reaching a conflict handler in the appsync__dynamodb checks, and issues/things-that-do-not-work/20261202T195024Z-appsync-dynamodb-a-custom-conditionalcheckfailedhandler-retrymapping-that-changes.md concerns a Custom handler's retryMapping being honoured when it should be refused; neither carries this check's replay key, and this is the `reject` verdict's own response document (error envelope + current-item data) in the appsync__lambda group.
Fix: the AMAZON_DYNAMODB resolver's condition-failure path where the Custom conditionalCheckFailedHandler's verdict is applied — a `reject` verdict must emit the field error (errorType DynamoDB:ConditionalCheckFailedException, message `The conditional request failed` plus the service/status suffix, and an error `data` member carrying the current stored item projected onto the field's type) alongside the null field, instead of returning a null result with an empty error list; a `discard` verdict must keep answering with no error and the current item.
Traces: appsync__lambda.vtl-update-custom-condition-handler-reject-rejected-item-kept.

## Evidence
Failing check (verdict: mismatch): appsync__lambda.vtl-update-custom-condition-handler-reject-rejected-item-kept.

Assertion that fired, check line 252:
  assert len(errors) == 1 and errors[0].get("errorType") == (
      "DynamoDB:ConditionalCheckFailedException"), f"a rejected stale relabel answered {body!r}"
  AssertionError: a rejected stale relabel answered {'data': {'relabel': None}}

Setup replayed by the check: a DynamoDB table keyed by id (S) seeded with {id: <card>, label: "draft", rev: 1}; a python3.13 Lambda decider returning {"action": "discard"} when the requested label starts with "quiet-" and {"action": "reject"} otherwise; an IAM role trusted by appsync.amazonaws.com granting dynamodb:GetItem + dynamodb:UpdateItem on the table and lambda:InvokeFunction on the decider; an API_KEY GraphQL API with
  type Card { id: ID! label: String rev: Int }
  type Query { card(id: ID!): Card }
  type Mutation { relabel(id: ID!, label: String!, rev: Int!): Card }
and a UNIT resolver on Mutation.relabel over an AMAZON_DYNAMODB data source whose request template is
  {"version":"2017-02-28","operation":"UpdateItem",
   "key":{"id": $util.dynamodb.toDynamoDBJson($ctx.args.id)},
   "update":{"expression":"SET #l = :l, #r = #r + :one","expressionNames":{"#l":"label","#r":"rev"},
             "expressionValues":{":l": $util.dynamodb.toDynamoDBJson($ctx.args.label), ":one":{"N":"1"}}},
   "condition":{"expression":"#r = :want","expressionValues":{":want": $util.dynamodb.toDynamoDBJson($ctx.args.rev)},
                "conditionalCheckFailedHandler":{"strategy":"Custom","lambdaArn":"<decider arn>"}}}
and response template $util.toJson($ctx.result).

Leg that PASSES: relabel(label:"final", rev:1) at the current revision -> {'data': {'relabel': {'id': <card>, 'label': 'final', 'rev': 2}}}.

Leg that DIVERGES: relabel(label:"stale", rev:1) against the stored rev 2 (the decider returns {"action": "reject"}).
  EXPECTED (AWS): HTTP 200 with data = {"relabel": null} and exactly one error:
    errorType = 'DynamoDB:ConditionalCheckFailedException'
    message before ' (Service:' = 'The conditional request failed'
    data = {'id': <card>, 'label': 'final', 'rev': 2}   (the item's current value)
  ACTUAL (emulator): {'data': {'relabel': None}} — no errors member.

Not reached by the check: the error's `data` payload assertion (line ~262), the "card still reads label final / rev 2 after the rejection" read-back, and the `discard` leg (relabel(label:"quiet-stale", rev:1) must answer {'data': {'relabel': {'id', 'label': 'final', 'rev': 2}}} with no errors and leave the item untouched) — that leg must keep working after the fix.

Message anatomy: fixed text 'The conditional request failed'; 'DynamoDb' and 400 are fixed for this error class; Request ID and SDK Attempt Count are per-run values the check strips (message.split(' (Service:')[0]) and are not requirements. The error `data` member's VALUES come from the stored row, its member names from the schema's field type.

## Steps to Reproduce
1. CreateTable keyed by id (S), PAY_PER_REQUEST; wait table_exists; note the table ARN.
2. Create a Lambda (python3.13, handler main.handler, Timeout 10) whose code is:
     def handler(event, context):
         label = (event.get("arguments") or {}).get("label", "")
         return {"action": "discard"} if label.startswith("quiet-") else {"action": "reject"}
   with an execution role trusted by lambda.amazonaws.com; wait function_active_v2.
3. CreateRole trusted by appsync.amazonaws.com with an inline policy allowing dynamodb:GetItem + dynamodb:UpdateItem on the table ARN and lambda:InvokeFunction on the decider ARN.
4. CreateGraphqlApi authenticationType=API_KEY; CreateApiKey; StartSchemaCreation with
     type Card { id: ID! label: String rev: Int }
     type Query { card(id: ID!): Card }
     type Mutation { relabel(id: ID!, label: String!, rev: Int!): Card }
     schema { query: Query mutation: Mutation }
   and poll GetSchemaCreationStatus to SUCCESS/ACTIVE.
5. CreateDataSource name="cards", type=AMAZON_DYNAMODB, serviceRoleArn=<step 3>, dynamodbConfig={tableName, awsRegion}. CreateResolver Query.card with a consistent-read GetItem template, and CreateResolver Mutation.relabel with the UpdateItem template above — including condition.conditionalCheckFailedHandler = {"strategy": "Custom", "lambdaArn": <decider arn>}. Response templates: $util.toJson($ctx.result).
6. PutItem {id: <card>, label: "draft", rev: 1}; POST `query { card(id: "<card>") { id label rev } }` with x-api-key until it reads the seeded row.
7. POST `mutation { relabel(id: "<card>", label: "final", rev: 1) { id label rev } }` -> {'data': {'relabel': {'id': ..., 'label': 'final', 'rev': 2}}} (passes today).
8. POST `mutation { relabel(id: "<card>", label: "stale", rev: 1) { id label rev } }` — the stored rev is now 2, so the condition fails and the decider returns {"action": "reject"}.
   EXPECTED: HTTP 200, data = {"relabel": null}, exactly one error with errorType 'DynamoDB:ConditionalCheckFailedException', message beginning 'The conditional request failed', and error data = {"id": "<card>", "label": "final", "rev": 2}; re-reading the card still gives label "final", rev 2.
   ACTUAL: {'data': {'relabel': null}} with no errors member.
9. Regression leg: POST `mutation { relabel(id: "<card>", label: "quiet-stale", rev: 1) { id label rev } }` — the decider returns {"action": "discard"}; this must answer {'data': {'relabel': {'id': ..., 'label': 'final', 'rev': 2}}} with NO errors and leave the stored item unchanged.
