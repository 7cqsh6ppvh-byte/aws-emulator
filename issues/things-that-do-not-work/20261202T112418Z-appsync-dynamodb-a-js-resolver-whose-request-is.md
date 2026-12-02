Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: appsync__dynamodb.appsync-js-put-maps-nested-values-to-dynamodb-types
Issue-Key: appsync__dynamodb.appsync-js-put-maps-nested-values-to-dynamodb-types|_graphql#3|Timeout|return resp.status_code, (resp.json() if resp.content else {})
Issue-Commit: 95c54b6354dc44666e57d17a681ffaf162a1c6d1

# appsync__dynamodb: a JS resolver whose request is built by the @aws-appsync/utils/dynamodb put() helper with nested values never answers (request hangs)

> _Note: this issue was identified against the code base at commit `95c54b6354dc44666e57d17a681ffaf162a1c6d1`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateResolver

## Description
One net-new root cause.

Related open issue: 20261129T041500Z-appsync-dynamodb-conflict-handler-event-api-and-js-resolver.md. Its cause 5 describes the same component (the APPSYNC_JS compile/run path refusing valid code and hanging on some requests) and even lists this check id, but the replay key it carries for this check no longer matches, so the suite reports this failure as un-owned and it is filed here so it stays tracked. A fixer closing that issue should close this one with it.

Cause 1 of 1: a GraphQL mutation served by an APPSYNC_JS resolver whose request object is built with `put()` from the `@aws-appsync/utils/dynamodb` module, carrying nested JavaScript values, produces no response at all.

AWS: Smithy models only the resolver's deployment surface — `CreateResolver` (POST /v1/apis/{apiId}/types/{typeName}/resolvers) takes `runtime` (`AppSyncRuntime`, here name `APPSYNC_JS`, runtimeVersion `1.0.0`) and `code` (`Code`, @length 1..32768), and refuses genuinely uncompilable code with `BadRequestException` / HTTP 400. The marshalling contract of the `@aws-appsync/utils/dynamodb` helper module is documented prose, not modeled (AWS AppSync built-in modules documentation), so for the runtime behavior this is recorded behavior only: `ddb.put({ key, item })` builds a PutItem whose item carries every JavaScript value as its DynamoDB AttributeValue type — a string as `S`, a number as `N`, a boolean as `BOOL`, `null` as `NULL`, a plain object as `M` and an array as `L`, with the nesting preserved — and the mutation answers HTTP 200 with `data` populated and no `errors` member, within the normal GraphQL request budget (the recording's probe loop converges on its first few attempts).

Emulator: the request never completes. The check's warm-up loop, which polls the GraphQL endpoint for three consecutive clean answers, never sees one and the check is killed by the harness: `Check timed out after 60.0s`. There is no HTTP status, no `errors` envelope and no `data` — the resolver that was accepted at `CreateResolver` time produces nothing when invoked. (By contrast a real refusal would come back inside a 200 envelope with an `errorType`/`message` the client can classify.)

Why: a client gets a hung request with nothing to classify or retry on — no status code, no error code, no message — instead of either the stored item or a classifiable error. Request timeouts and connection budgets are the only thing left to the caller, and the nested-value marshalling contract (S/N/BOOL/NULL/M/L) that every `@aws-appsync/utils/dynamodb` based resolver relies on cannot be exercised at all.

Fix: the APPSYNC_JS resolver execution path for an AMAZON_DYNAMODB data source — the `@aws-appsync/utils/dynamodb` module binding that compiles `put()` into a PutItem request object and marshals nested JavaScript values into typed AttributeValues, and the resolver invocation path that must always answer (a 200 GraphQL envelope with `data` or with `errors`) rather than leaving the request open.

Traces: appsync__dynamodb.appsync-js-put-maps-nested-values-to-dynamodb-types.

## Evidence
Check appsync__dynamodb.appsync-js-put-maps-nested-values-to-dynamodb-types, verdict mismatch.

Expected (recorded AWS): the mutation `saveRecord(id, title, count, active)` answers HTTP 200 with `{"data": {"saveRecord": {"id": <id>}}}` and no `errors`, and a ConsistentRead GetItem on the table holds the item with each value in its DynamoDB type:
  id    -> {"S": <id from the request>}
  title -> {"S": <title from the request>}
  count -> {"N": <count from the request>}
  active-> {"BOOL": <active from the request>}
  note  -> {"NULL": true}
  meta  -> {"M": {"color": {"S": <title>}, "size": {"N": <count>}}}
  steps -> {"L": [{"N": <count>}, {"S": <title>}]}
(the attribute names and the S/N/BOOL/NULL/M/L typing are the fixed part; the id, title and count are values taken from the request.)

Actual (emulator): no response is produced for the mutation. The check's `_wait`/`_warm` loop, which requires three consecutive answers with HTTP 200 and no `errors`, never reaches one and the run ends with `Error: Check timed out after 60.0s`. No HTTP status, no `errorType` and no `message` were ever returned to compare against.

The resolver itself is accepted: `CreateResolver` with runtime `{name: APPSYNC_JS, runtimeVersion: 1.0.0}` and the handler shown in the check source returns successfully; only the invocation hangs.

## Steps to Reproduce
1. CreateTable with KeySchema [{id, HASH}] / AttributeDefinitions [{id, S}], BillingMode PAY_PER_REQUEST; wait for ACTIVE.
2. CreateRole trusting appsync.amazonaws.com and PutRolePolicy allowing dynamodb:PutItem on that table ARN.
3. CreateGraphqlApi (authenticationType API_KEY), StartSchemaCreation with a schema exposing `Mutation { saveRecord(id: ID!, title: String!, count: Int!, active: Boolean!): Saved }`, and wait for schema creation SUCCESS.
4. CreateDataSource type AMAZON_DYNAMODB over that table with the role ARN.
5. CreateResolver for Mutation/saveRecord with runtime {name: APPSYNC_JS, runtimeVersion: 1.0.0} and code whose request handler is:
   import * as ddb from '@aws-appsync/utils/dynamodb';
   export function request(ctx) { const { id, title, count, active } = ctx.args;
     return ddb.put({ key: { id }, item: { title, count, active, note: null, meta: { color: title, size: count }, steps: [count, title] } }); }
   export function response(ctx) { return ctx.result; }
6. CreateApiKey and POST the mutation to the API's GRAPHQL uri with the x-api-key header.
7. Observe: the POST never returns a GraphQL envelope (the emulator produces neither `data` nor `errors`); on AWS it returns HTTP 200 with `data.saveRecord.id` and the table then holds the nested item with S/N/BOOL/NULL/M/L typing.
