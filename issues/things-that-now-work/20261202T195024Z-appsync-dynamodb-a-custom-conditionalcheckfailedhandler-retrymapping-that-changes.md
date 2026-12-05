Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: appsync__dynamodb.appsync-custom-conflict-retry-naming-another-key-or-operation-rejected
Issue-Key: appsync__dynamodb.appsync-custom-conflict-retry-naming-another-key-or-operation-rejected|run#48|AssertionError|assert len(errors) == 1, f"the {redirect} retry gave {body!r}, expected one field error"
Issue-Commit: ca56c14300ba61f3326d62e26a46cfd43dcc8e27

# appsync__dynamodb: a Custom conditionalCheckFailedHandler retryMapping that changes the key or the operation is honoured instead of being refused

> _Note: this issue was identified against the code base at commit `ca56c14300ba61f3326d62e26a46cfd43dcc8e27`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateResolver

## Description
One net-new root cause. This check is not marked ALREADY FILED or OWNED in this replay. Two open issues touch the same handler but describe different causes and do not cover this one: issues/things-that-do-not-work/20261129T154851Z-appsync-dynamodb-lambda-a-custom-conditionalcheckfailedhandler-s-discard.md covers only the `discard` verdict being served as `reject`, and issues/things-that-do-not-work/20261129T041500Z-appsync-dynamodb-conflict-handler-event-api-and-js-resolver.md covers the handler/Event-API/JS-resolver dispatch. Naming them here so a fixer can see the lineage.

Cause 1 of 1: the retry verdict of a Custom `condition.conditionalCheckFailedHandler` is applied without validating that the returned `retryMapping` keeps the same key and the same operation.
AWS: recorded behavior only for the data-plane request object's `condition.conditionalCheckFailedHandler` block (the appsync Smithy model's ConflictHandlerType enum carries only OPTIMISTIC_CONCURRENCY/LAMBDA/AUTOMERGE/NONE, so this handler is not that member); documented under js-aws-appsync-resolver-reference-dynamodb-condition-expressions. A Custom handler returning `{"action": "retry", "retryMapping": {...}}` may retry only the SAME operation against the SAME item. A retryMapping that names a different `key`, or a different `operation` (e.g. DeleteItem in place of the PutItem that failed), is not performed: the mutation is answered HTTP 200 with `data` naming the field as null (`{"<field>": null}`) and exactly ONE entry in `errors`, whose `errorType` is `DynamoDB:ConditionalCheckFailedException`, whose `path` is the field's path (`["<field>"]`), and whose `message` is the fixed sentence `The conditional request failed` followed by AWS's parenthesised service detail ` (Service: DynamoDb, Status Code: 400, Request ID: <per-call request id>)` and ending with the fixed trailer ` An additional exception was encountered handling this exception.` Fixed text: `The conditional request failed`, the ` (Service: DynamoDb, Status Code: 400, Request ID: ` prefix and the trailer sentence; variable: only the request id. No item changes — neither the conditioned item nor the item the rejected retryMapping named.
Emulator: the substituted retryMapping is executed. For the `key` redirect the mutation SUCCEEDS — HTTP 200, no `errors` array, `data.register` carrying the handler's attributeValues under the OTHER item's key (replay: `{'data': {'register': {'parcelId': 'q-0f96f4e6', 'stage': 'rerouted', 'note': 'from-handler'}}}`, where `q-…` is the neighbour id the retryMapping named rather than the id the mutation was called with). So the emulator both answers success where AWS refuses and writes to an item the request never addressed; the `operation` redirect leg is never reached because the check fails on the first.
Why: a client relying on AWS's guarantee that a Custom retry cannot be redirected gets a silent cross-item write: a condition-failure handler (often third-party or least-privileged code) can rewrite or delete an arbitrary row and the caller is told the mutation succeeded. The GraphQL contract also differs — AWS hands back a single ConditionalCheckFailedException field error with a null field, the emulator hands back a populated field and no errors, so error handling never runs.
Fix: the AppSync DynamoDB resolver's condition-failure verdict handling — the branch that consumes the handler's returned `action`/`retryMapping` must validate the mapping before applying it (reject when `operation` differs from the failed request's operation, or when `key` is not identical to the failed request's key) and, on rejection, serialize the ConditionalCheckFailedException field-error envelope described above while leaving all items untouched.
Traces: appsync__dynamodb.appsync-custom-conflict-retry-naming-another-key-or-operation-rejected.

## Evidence
Failing check: appsync__dynamodb.appsync-custom-conflict-retry-naming-another-key-or-operation-rejected [mismatch].
AssertionError (check line 284): `the key retry gave {'data': {'register': {'parcelId': 'q-0f96f4e6', 'stage': 'rerouted', 'note': 'from-handler'}}}, expected one field error`.

Expected (AWS): HTTP 200, body `{"data": {"register": null}, "errors": [{"path": ["register"], "errorType": "DynamoDB:ConditionalCheckFailedException", "message": "The conditional request failed (Service: DynamoDb, Status Code: 400, Request ID: <id>) An additional exception was encountered handling this exception."}]}` — exactly one error entry. The conditioned item keeps its stored value and the item named by the rejected retryMapping keeps its stored value.
Actual (emulator): HTTP 200 with no `errors` key at all and `data.register` populated with the handler's values, keyed by the OTHER parcel id supplied in the retryMapping.
The check's control leg passes first: an existing parcel fails `attribute_not_exists(parcelId)`, the handler is invoked, and a retryMapping changing NEITHER key nor operation is applied and stored — so the handler is reached and plain retries work; only the redirect-rejection rule is missing. Ids such as `q-0f96f4e6` and the request id are that run's values; the envelope shape, status, errorType and message template are the requirement.

## Steps to Reproduce
1. Create a DynamoDB table with hash key `parcelId` (PAY_PER_REQUEST) and put three items: `r-…` (stage `held`), `p-…` (stage `sorted`), `q-…` (stage `loaded`).
2. Create a python3.12 Lambda whose handler always returns `{"action": "retry", "retryMapping": {...}}`, where the mapping sets `attributeValues` `{stage: rerouted, note: from-handler}` and `condition.expression` `attribute_exists(parcelId)`, and additionally sets `key` to `{"parcelId": {"S": "<the q-… id>"}}` when the mutation argument `redirect == "key"`, or `operation: "DeleteItem"` when `redirect == "operation"`.
3. Create an IAM role trusted by appsync.amazonaws.com granting GetItem/PutItem/DeleteItem on the table and lambda:InvokeFunction on the function.
4. Create an API_KEY GraphQL API with mutation `register(parcelId: ID!, stage: String!, redirect: String!, other: ID!): Parcel`, an AMAZON_DYNAMODB data source on the table, and an APPSYNC_JS resolver whose request returns a PutItem with `condition: { expression: 'attribute_not_exists(parcelId)', conditionalCheckFailedHandler: { strategy: 'Custom', lambdaArn: '<fn arn>' } }`.
5. POST `register(parcelId: "<p-… id>", stage: "intake", redirect: "key", other: "<q-… id>")`. AWS answers HTTP 200 with `data.register` null and one `DynamoDB:ConditionalCheckFailedException` field error, and leaves both the `p-…` and `q-…` items unchanged; the emulator answers HTTP 200 with no errors and `data.register` = `{parcelId: "<q-… id>", stage: "rerouted", note: "from-handler"}`.
6. Repeat with `redirect: "operation"` — the retryMapping names DeleteItem; AWS refuses identically and deletes nothing.
7. Finally POST with `redirect: "none"` — the unmodified retry succeeds and stores the handler's values (passes today).
