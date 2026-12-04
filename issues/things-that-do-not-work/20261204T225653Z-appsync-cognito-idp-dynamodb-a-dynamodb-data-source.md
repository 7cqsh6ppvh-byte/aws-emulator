Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: appsync__cognito-idp__dynamodb.appsync-ddb-wrong-table-arn-negative appsync__cognito-idp__dynamodb.appsync-ddb-datasource-missing-role-permission-negative
Issue-Key: appsync__cognito-idp__dynamodb.appsync-ddb-wrong-table-arn-negative|_poll_until#12|AssertionError|raise AssertionError(f"{description} not met within {timeout_s}s. Last result: {result!r}")
Issue-Key: appsync__cognito-idp__dynamodb.appsync-ddb-datasource-missing-role-permission-negative|_poll_until#13|Timeout|time.sleep(interval_s)
Issue-Commit: 4db851374eeba2bfd66eb4ebf34f349f77921dd0

# appsync__cognito-idp__dynamodb: a DynamoDB data source whose table is absent or whose service role lacks the action answers a clean null instead of a DynamoDB:/AccessDenied GraphQL error (2 causes)

> _Note: this issue was identified against the code base at commit `4db851374eeba2bfd66eb4ebf34f349f77921dd0`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateDataSource

## Description
Two net-new root causes, both in the AppSync→DynamoDB resolver execution path: a resolver invocation that must fail at the data source instead returns a successful GraphQL document with a null field and no `errors` member at all.

Cause 1 of 2: a unit resolver on an AMAZON_DYNAMODB data source whose dynamodbConfig.tableName names a table that does not exist is executed as if it had succeeded.
AWS: Smithy (appsync model) CreateDataSource/UpdateDataSource{type: AMAZON_DYNAMODB, dynamodbConfig: DynamodbDataSourceConfig{tableName, awsRegion}, serviceRoleArn}; the GraphQL response document itself is not a modelled shape, so this is recorded behavior only. The recording shows that a VTL PutItem against a non-existent table makes the field resolution fail: the response carries an `errors` array whose first entry has errorType `DynamoDB:ResourceNotFoundException` (AppSync prefixes the downstream service exception name with `DynamoDB:`), `data.putItem` is null, and nothing is written anywhere. The errorType is fixed text for this class (`DynamoDB:` + the DynamoDB exception name); the message's variable part is the table name taken from the data source configuration.
Emulator: the same mutation answers HTTP 200 with `{"data": {"putItem": null}}` and NO `errors` member, repeatedly for the full 45s poll window, so the rejection never appears. The check's own positive control (repointing the data source at the real table) is never reached.
Why: a client cannot tell a misconfigured data source from a resolver that legitimately resolved to null. Error-handling code keyed on `errors[0].errorType` starting with `DynamoDB:` never runs, retry/alarm paths never fire, and a broken deployment looks healthy — the emulator is strictly more permissive than AWS.
Fix: the AppSync data-plane resolver execution for AMAZON_DYNAMODB data sources — the component that performs the mapped DynamoDB call and maps a downstream failure onto the GraphQL `errors` array (errorType `DynamoDB:<ExceptionName>`), in the appsync crate's resolver/data-source invocation path.
Traces: appsync__cognito-idp__dynamodb.appsync-ddb-wrong-table-arn-negative.

Cause 2 of 2: the data source's serviceRoleArn is never enforced — a role whose inline policy grants only dynamodb:GetItem performs a PutItem.
AWS: Smithy (appsync model) DataSource$serviceRoleArn is the role AppSync assumes to call the data source; recorded behavior only for the response document. The recording shows the resolver call failing authorization: the response carries an `errors` entry whose errorType/message is of the access-denied class (errorType containing `AccessDenied`, or a message of the form `User: <assumed-role principal> is not authorized to perform: dynamodb:PutItem on resource: <table arn> ...`), `data.putItem` is null, and GetItem on the table afterwards returns no Item. The fixed text is the `is not authorized to perform:` sentence; the principal, action and resource are values from the assumed role, the mapped operation and the data source's table.
Emulator: no error of any class is ever produced — the check polls for 60s for any non-"unable to assume role" rejection and times out (`Check timed out after 60.0s`), i.e. the mutation keeps answering without an `errors` member while the role lacks dynamodb:PutItem. The write is performed with the data source's permissions unchecked.
Why: the IAM boundary between an AppSync API and its data source is invisible against the emulator. A least-privilege policy mistake that AWS rejects is silently honoured, so an over-permissive deployment passes testing, and the documented access-denied surface (which clients log and alarm on) cannot be reproduced.
Fix: data-source authorization in the appsync resolver execution path — the assumed-role identity for the data source's serviceRoleArn must be evaluated against the mapped DynamoDB action/resource before the call, and a denial surfaced as a GraphQL `errors` entry of the access-denied class with no data effect.
Traces: appsync__cognito-idp__dynamodb.appsync-ddb-datasource-missing-role-permission-negative.

No open AppSync issue covers either cause: 20261204T183724Z-appsync-dynamodb-a-vtl-deleteitem-whose-condition-fails.md concerns the class of a ConditionalCheckFailed surface, 20261027T222245Z-appsync-tagging-operations-are-not-gated-by-identity.md concerns control-plane tagging IAM, and 20261127T155934Z-appsync-4-net-new-causes-calls-that-never.md concerns control-plane calls that never settle — none carries these two checks' keys.

## Evidence
Cause 1 — appsync__cognito-idp__dynamodb.appsync-ddb-wrong-table-arn-negative [mismatch]:
```
File "check_appsync__cognito_idp__dynamodb_appsync_ddb_wrong_table_arn_negative.py", line 77, in run
  resp = _poll_until(
AssertionError: putItem rejected with a DynamoDB: error against the ghost table not met within 45.0s. Last result: {'data': {'putItem': None}}
```
Expected: `{"data": {"putItem": null}, "errors": [{"errorType": "DynamoDB:ResourceNotFoundException", ...}]}` — HTTP 200 GraphQL document carrying the error entry; no item written to any table.
Actual: `{"data": {"putItem": null}}` with no `errors` member, for every poll in the 45s window.

Cause 2 — appsync__cognito-idp__dynamodb.appsync-ddb-datasource-missing-role-permission-negative [mismatch]:
```
Error: Check timed out after 60.0s
```
(the check polls the mutation every 4s for up to 60s waiting for the first definitive — non "unable to assume role" — rejection and never sees any `errors` member).
Expected: an `errors` entry whose errorType contains `AccessDenied` or whose message says the assumed role `is not authorized to perform: dynamodb:PutItem on resource: <table arn>`, `data.putItem` null, and GetItem on the table returning no Item.
Actual: the mutation never produces an `errors` member while the data-source role grants only dynamodb:GetItem.
The table names, role names, item ids and the per-run poll timings are per-run values; the requirement violated is that a failed/denied data-source call must appear as a GraphQL `errors` entry of the stated class with no data effect.

## Steps to Reproduce
1. dynamodb: CreateTable(<real table>, key id:S, PAY_PER_REQUEST) and wait for ACTIVE.
2. iam: CreateRole trusted by appsync.amazonaws.com; PutRolePolicy granting only dynamodb:GetItem on that table's ARN (Cause 2) or dynamodb:PutItem on "*" (Cause 1).
3. appsync: CreateGraphqlApi(authenticationType=API_KEY), CreateApiKey, StartSchemaCreation with a schema exposing `Mutation.putItem(id,value): Item`.
4. CreateDataSource(type=AMAZON_DYNAMODB, serviceRoleArn=<role>, dynamodbConfig={tableName: <a name never created in DynamoDB> (Cause 1) | <the real table> (Cause 2), awsRegion}).
5. CreateResolver on Mutation/putItem with a VTL request template performing operation PutItem and response template `$util.toJson($ctx.result)`.
6. POST the mutation to the API's GRAPHQL uri with header x-api-key.
   Expected: HTTP 200 with an `errors` entry — errorType `DynamoDB:ResourceNotFoundException` (step 4 Cause 1) or an access-denied error naming dynamodb:PutItem (Cause 2) — and `data.putItem` null with nothing written.
   Actual: `{"data":{"putItem":null}}` with no `errors` member in both cases.
