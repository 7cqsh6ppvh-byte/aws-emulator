Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: appsync__dynamodb.appsync-js-put-maps-nested-values-to-dynamodb-types
Issue-Key: appsync__dynamodb.appsync-js-put-maps-nested-values-to-dynamodb-types|_graphql#3|Timeout|resp = requests.post(url, json={"query": query, "variables": variables},
Issue-Commit: 1e02b32a3b82104f31a203094409263b128a8e87

# APPSYNC_JS ddb.put resolver never serves a clean mutation, so nested JS values are never marshalled to DynamoDB attribute types

> _Note: this issue was identified against the code base at commit `1e02b32a3b82104f31a203094409263b128a8e87`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutItem

## Description
Cause 1 of 1: an APPSYNC_JS resolver that calls `put()` from `@aws-appsync/utils/dynamodb` never completes a successful GraphQL mutation against the emulator, so the DynamoDB item it should write (and the JavaScript-value-to-AttributeValue mapping that write is defined by) is never produced. Failing check: appsync__dynamodb.appsync-js-put-maps-nested-values-to-dynamodb-types.

AWS: Smithy (appsync, com-amazonaws-appsync-awsdeepdishcontrolplaneservice): CreateResolver POST /v1/apis/{apiId}/types/{typeName}/resolvers accepts `runtime` (AppSyncRuntime, name APPSYNC_JS / runtimeVersion 1.0.0) together with `code` (@length 1..32768) in place of VTL mapping templates; errors BadRequestException/400, NotFoundException/404, UnauthorizedException/401, InternalFailureException/500. The behaviour of the `@aws-appsync/utils/dynamodb` `put()` helper itself is not modelled — recorded behavior and AWS's "Built-in modules for JavaScript resolvers" documentation only. What the recording shows: the mutation POST to the API's GRAPHQL URI returns HTTP 200 with no `errors` member and `data.saveRecord` equal to `{"id": <the id argument>}`, and the resolver's `put({key, item})` turns into a DynamoDB PutItem whose stored item carries each JavaScript value as its DynamoDB type — a string as S, a number as N (decimal string), a boolean as BOOL, `null` as `{"NULL": true}`, a plain object as M with each member recursively typed, and an array as L with each element recursively typed. Reading that item back with GetItem(ConsistentRead=true) returns exactly those typed attributes, one per key of `item` plus the `key` attributes.

Emulator: the check never reaches its assertions. Its warm-up loop polls the mutation until it sees three consecutive answers that are HTTP 200, carry no `errors` and carry the expected `data.saveRecord.id`, and that condition is never met; the check is killed by the harness with `Check timed out after 60.0s`. So the emulator either does not serve this APPSYNC_JS/ddb.put resolver at all or keeps answering with an `errors` envelope (or a non-matching `data`) indefinitely. Nothing is written to the table, so the typed-attribute marshalling cannot be observed.

Why: a client that stores records through a JavaScript resolver built on `@aws-appsync/utils/dynamodb` gets no write at all against the emulator — the mutation never succeeds, so every downstream read sees a missing item. Even once the call answers, a client that relies on AWS's value mapping (reading `{"N": "7"}`, `{"BOOL": true}`, `{"NULL": true}`, `{"M": ...}`, `{"L": ...}` back out of DynamoDB, or scanning/filtering on those typed attributes) will mis-type every nested value if the helper flattens objects and arrays or stringifies numbers and booleans.

Why this is not covered by an existing issue: the open issue 20261127T132819Z-appsync-dynamodb-the-amazon-dynamodb-resolver-surface-is.md covers the AMAZON_DYNAMODB resolver surface broadly, but this check id is not in its Issue-Trace-Ids and the replay report does not mark this failure as owned by it, so it is net-new and needs its own closure.

Fix: the APPSYNC_JS resolver runtime's built-in `@aws-appsync/utils/dynamodb` module — specifically the `put()` request builder that constructs the AMAZON_DYNAMODB data source's PutItem request, and the JavaScript-value-to-AttributeValue marshaller it uses for nested maps and lists — together with the GraphQL data-plane path that executes an APPSYNC_JS resolver against an AMAZON_DYNAMODB data source and returns `ctx.result` from the response handler.

## Evidence
Check: appsync__dynamodb.appsync-js-put-maps-nested-values-to-dynamodb-types (verdict: mismatch).
Emulator result: `Error: Check timed out after 60.0s` — the check's warm-up (`_warm`, which waits for three consecutive answers that are HTTP 200, have no `errors` member and whose `data.saveRecord.id` equals the id sent) never succeeds, so the body never reaches its assertions.

Expected (AWS):
- POST of `mutation S($id: ID!, $title: String!, $count: Int!, $active: Boolean!) { saveRecord(id: $id, title: $title, count: $count, active: $active) { id } }` to the API's GRAPHQL URI with the API key header -> HTTP 200, no `errors` member, `data.saveRecord == {"id": <$id>}`.
- GetItem(TableName=<table>, Key={"id": {"S": <$id>}}, ConsistentRead=true) -> an item whose attributes are typed per JavaScript value kind: `id` and `title` as `{"S": <string>}`, `count` as `{"N": "<number>"}`, `active` as `{"BOOL": <bool>}`, `note` as `{"NULL": true}`, `meta` as `{"M": {"color": {"S": <title>}, "size": {"N": "<count>"}}}`, `steps` as `{"L": [{"N": "<count>"}, {"S": <title>}]}`. (The concrete id/title strings and the number 7 in the recording are request values filling that template, not requirements; the requirement is the type tag chosen for each JavaScript value and the recursive typing of map members and list elements.)

Actual (emulator): no successful mutation within the check's budget and no item in the table; the resolver code is
```
import * as ddb from '@aws-appsync/utils/dynamodb';
export function request(ctx) {
  const { id, title, count, active } = ctx.args;
  return ddb.put({ key: { id }, item: { title, count, active, note: null, meta: { color: title, size: count }, steps: [count, title] } });
}
export function response(ctx) { return ctx.result; }
```
registered via CreateResolver with runtime {name: APPSYNC_JS, runtimeVersion: 1.0.0}.

## Steps to Reproduce
1. DynamoDB: CreateTable with BillingMode=PAY_PER_REQUEST and KeySchema [{id, HASH}] / AttributeDefinitions [{id, S}]; wait for ACTIVE.
2. IAM: CreateRole trusting appsync.amazonaws.com for sts:AssumeRole and PutRolePolicy allowing dynamodb:PutItem on the table ARN.
3. AppSync: CreateGraphqlApi(authenticationType=API_KEY); StartSchemaCreation with
   `schema { query: Query mutation: Mutation } type Saved { id: ID! } type Query { ping: String } type Mutation { saveRecord(id: ID!, title: String!, count: Int!, active: Boolean!): Saved }`
   and poll GetSchemaCreationStatus until SUCCESS.
4. CreateDataSource(type=AMAZON_DYNAMODB, serviceRoleArn=<role>, dynamodbConfig={tableName, awsRegion}).
5. CreateResolver(typeName=Mutation, fieldName=saveRecord, dataSourceName=<source>, runtime={name: APPSYNC_JS, runtimeVersion: '1.0.0'}, code=<the ddb.put resolver above>); CreateApiKey.
6. POST the saveRecord mutation to the API's uris.GRAPHQL with header x-api-key, variables {id, title, count: 7, active: true}.
   Observed: the call never settles into a clean HTTP 200 with no `errors` and `data.saveRecord.id == id`; the check is killed at 60s.
   Expected: HTTP 200, no `errors`, `data.saveRecord == {"id": id}`.
7. DynamoDB GetItem(Key={"id": {"S": id}}, ConsistentRead=true).
   Observed: no item.
   Expected: the typed item listed under Evidence (S / N / BOOL / NULL / M / L per JavaScript value).
