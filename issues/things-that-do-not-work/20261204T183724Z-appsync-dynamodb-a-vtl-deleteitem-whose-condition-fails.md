Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: appsync__dynamodb.appsync-vtl-conditional-delete-stale-version-rejected-absent-item-succeeds
Issue-Key: appsync__dynamodb.appsync-vtl-conditional-delete-stale-version-rejected-absent-item-succeeds|run#17|AssertionError|assert not gone.get("errors"), f"the conditional delete of an absent item answered errors: {gone!r}"
Issue-Commit: beb22eb63c1aa896cdf5f56c361bddfb428a27e5

# appsync__dynamodb: a VTL DeleteItem whose condition fails because the item is already absent is surfaced as ConditionalCheckFailedException instead of succeeding

> _Note: this issue was identified against the code base at commit `beb22eb63c1aa896cdf5f56c361bddfb428a27e5`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DeleteItem

## Description
Cause 1 of 1: after a conditional write is refused by DynamoDB, AppSync does not compare the stored row with the resolver's desired result, so a conditional DeleteItem of an item that is ALREADY GONE is reported to the field as a condition failure instead of as success.

AWS: not modeled in Smithy — `smithy_query(query="shape", shape="SyncConfig,ConflictHandlerType,ConflictDetectionType")` on services/service-com-amazonaws-appsync-awsdeepdishcontrolplaneservice/smithy-model/com-amazonaws-appsync-awsdeepdishcontrolplaneservice.json models only the resolver-level sync/conflict members (OPTIMISTIC_CONCURRENCY | LAMBDA | AUTOMERGE | NONE and VERSION | NONE) and says nothing about the request object's own `condition` block. This is documented resolver mapping-template behavior (AppSync DynamoDB condition expressions: aws-appsync-resolver-mapping-template-reference-dynamodb-condition-expressions) plus recorded behavior: when a `DeleteItem` whose `condition.expression` is not satisfied is refused by the table, AppSync issues a follow-up `GetItem` on the same key and compares what it reads with the mutation's desired result. For a delete, the desired result is "this key holds no item"; so when the read comes back empty the condition failure is ABSORBED and the field answers normally — HTTP 200, `data` = `{"<field>": null}` for the deleted-and-absent row, and NO `errors` member at all. The condition failure is surfaced only when the stored row is a genuine difference from the desired result: there, and only there, the recording shows the single GraphQL error `errorType` = `DynamoDB:ConditionalCheckFailedException` with `message` whose fixed text is `The conditional request failed` followed by AWS's SDK suffix ` (Service: DynamoDb, Status Code: 400, Request ID: <per-request id>) (SDK Attempt Count: <n>)` — the service name, the 400 and the fixed phrase are the requirement; the request id and attempt count are per-run values, not part of the template. (This is why the resolver's role needs `dynamodb:GetItem` alongside `dynamodb:DeleteItem`: the read is AppSync's, not the client's.)

Emulator: the stale-revision leg is handled correctly (a delete naming rev 1 against a stored rev 2 is refused with exactly one `DynamoDB:ConditionalCheckFailedException` / `The conditional request failed` error, `data` = `{"retire": null}`, and the stored item is left untouched). But replaying the SAME conditional delete against a key that was already deleted — where the desired result plainly holds — also answers an error envelope: `{'data': {'retire': None}, 'errors': [{'path': ['retire'], 'message': 'The conditional request failed (Service: DynamoDb, Status Code: 400, Request ID: ..., (SDK Attempt Count: 1)', 'errorType': 'DynamoDB:ConditionalCheckFailedException', 'locations': [...]}]}`. The emulator is passing the table's raw `ConditionalCheckFailedException` straight through to the field without ever performing the post-failure `GetItem` comparison, so it cannot distinguish "refused and the row really differs" from "refused but the outcome the caller asked for is already true".

Why: a client gets a hard GraphQL error for an idempotent delete that AWS reports as success. Delete-if-version-matches is the standard optimistic-concurrency retire pattern, and retries/at-least-once delivery make a second delete of the same key routine; against AWS the repeat is a no-op success, against the emulator it fails. Error-handling code that only treats a `ConditionalCheckFailedException` as a real conflict will loop, roll back, or report a bogus conflict to the user, and `$ctx.error` branches in response templates fire when AWS would never have populated `$ctx.error`.

Fix: the AMAZON_DYNAMODB data-source resolver's condition-failure path — the component that maps a table-level `ConditionalCheckFailedException` onto the field result. It must, before emitting `$ctx.error`, re-read the key with `GetItem` and compare the stored row against the mutation's desired result, absorbing the failure into a normal 200/no-`errors` answer when they agree (for `DeleteItem`, when the read is empty) and surfacing the error only when they differ. This is the same comparison step that cause 1 of the open issue issues/things-that-do-not-work/20261129T041500Z-appsync-dynamodb-conflict-handler-event-api-and-js-resolver.md needs in order to reach a configured conflict handler at all, but that issue is about INVOKING the handler and honouring its verdict; this is the no-handler default outcome, which must hold even when no conflict handler is configured, so neither it nor 20261202T195024Z-appsync-dynamodb-a-custom-conditionalcheckfailedhandler-retrymapping-that-changes.md covers it.

Traces: appsync__dynamodb.appsync-vtl-conditional-delete-stale-version-rejected-absent-item-succeeds (assertion "the conditional delete of an absent item answered errors").

## Evidence
Failing check: appsync__dynamodb.appsync-vtl-conditional-delete-stale-version-rejected-absent-item-succeeds (verdict: mismatch).

Setup replayed by the check: a PAY_PER_REQUEST table keyed by `slug` (S); an IAM role trusted by appsync.amazonaws.com granting `dynamodb:DeleteItem` and `dynamodb:GetItem` on it; an AWS_IAM GraphQL API with schema `type Mutation { retire(slug: ID!, rev: Int!): Doc }` and a UNIT resolver on Mutation.retire over an AMAZON_DYNAMODB data source whose request template is
  {"version":"2018-05-29","operation":"DeleteItem",
   "key":{"slug":$util.dynamodb.toDynamoDBJson($ctx.args.slug)},
   "condition":{"expression":"#r = :rev","expressionNames":{"#r":"rev"},
                "expressionValues":{":rev":$util.dynamodb.toDynamoDBJson($ctx.args.rev)}}}
and whose response template re-raises `$ctx.error` via `$util.error($ctx.error.message, $ctx.error.type)`.

Legs that PASS (emulator agrees with AWS):
  - retire(slug:"spare", rev:1) against stored {slug:spare, rev:1} -> no errors, data.retire = {slug:spare, rev:1, body:"only draft"}, item removed.
  - retire(slug:"kept", rev:1) against stored {slug:kept, rev:2} -> exactly one error, errorType `DynamoDB:ConditionalCheckFailedException`, message prefix `The conditional request failed`, data = {"retire": null}, stored item unchanged.

Leg that DIVERGES — re-sending retire(slug:"spare", rev:1) after "spare" has already been deleted:
  Expected (AWS): HTTP 200, no `errors` member, data = {"retire": null}, and the key still absent. AppSync's post-failure GetItem reads nothing, which equals the delete's desired result, so the condition failure is absorbed.
  Actual (emulator):
    {'data': {'retire': None},
     'errors': [{'path': ['retire'],
                 'message': 'The conditional request failed (Service: DynamoDb, Status Code: 400, Request ID: 471477d1-4a2e-4f36-ba74-fc2c76ac6a9d) (SDK Attempt Count: 1)',
                 'errorType': 'DynamoDB:ConditionalCheckFailedException',
                 'locations': [{'line': 1, 'column': 38, 'sourceName': None}]}]}

Assertion that fired (check line 193):
  assert not gone.get("errors"), f"the conditional delete of an absent item answered errors: {gone!r}"
  AssertionError: the conditional delete of an absent item answered errors: {'data': {'retire': None}, 'errors': [{... 'errorType': 'DynamoDB:ConditionalCheckFailedException' ...}]}

Message anatomy for the leg that SHOULD carry the error (the stale-revision leg): fixed text = `The conditional request failed`; service name `DynamoDb` and status `400` are fixed for this error class; `Request ID` and `SDK Attempt Count` are per-run values and are not requirements. The absent-item leg must carry no error message at all.

Model evidence that this is not a modeled constraint: smithy_query shape SyncConfig / ConflictHandlerType (OPTIMISTIC_CONCURRENCY, LAMBDA, AUTOMERGE, NONE) / ConflictDetectionType (VERSION, NONE) — none of these describe the request object's `condition` block, so the behavior is documented-resolver + recorded behavior only.

## Steps to Reproduce
1. Create a DynamoDB table with BillingMode=PAY_PER_REQUEST, AttributeDefinitions [{slug, S}], KeySchema [{slug, HASH}]; wait for table_exists.
2. Create an IAM role trusted by appsync.amazonaws.com and attach an inline policy allowing `dynamodb:DeleteItem` and `dynamodb:GetItem` on that table ARN (the GetItem grant matters: it is the read AppSync makes after a failed condition).
3. CreateGraphqlApi with authenticationType=AWS_IAM; StartSchemaCreation with
     type Doc { slug: ID! rev: Int body: String }
     type Query { noop: String }
     type Mutation { retire(slug: ID!, rev: Int!): Doc }
     schema { query: Query mutation: Mutation }
   and poll GetSchemaCreationStatus until SUCCESS/ACTIVE.
4. CreateDataSource name="docs", type=AMAZON_DYNAMODB, serviceRoleArn=<role>, dynamodbConfig={tableName, awsRegion}.
5. CreateResolver typeName=Mutation, fieldName=retire, dataSourceName=docs, kind=UNIT, with requestMappingTemplate = the DeleteItem template carrying condition {expression "#r = :rev", expressionNames {"#r":"rev"}, expressionValues {":rev": toDynamoDBJson($ctx.args.rev)}} and responseMappingTemplate that calls $util.error($ctx.error.message, $ctx.error.type) when $ctx.error is set.
6. PutItem {slug:"kept", rev:2, body:"second draft"} and {slug:"spare", rev:1, body:"only draft"}.
7. POST a SigV4-signed (service "appsync") GraphQL request to the API's uris.GRAPHQL:
   mutation Retire($s: ID!, $r: Int!) { retire(slug: $s, rev: $r) { slug rev body } } with s="spare", r=1.
   -> succeeds, item removed (passes today).
8. Send the same mutation with s="kept", r=1 (stale revision).
   -> one DynamoDB:ConditionalCheckFailedException error, item unchanged (passes today).
9. Send the mutation from step 7 AGAIN with s="spare", r=1 — the key is now absent, so the condition cannot be satisfied.
   EXPECTED: HTTP 200 with no `errors` member and data = {"retire": null}; the key stays absent.
   ACTUAL: an `errors` array holding errorType `DynamoDB:ConditionalCheckFailedException` / message beginning `The conditional request failed`.
10. Also verify the absorb path does not swallow real conflicts: step 8 must still report the error after the fix.
