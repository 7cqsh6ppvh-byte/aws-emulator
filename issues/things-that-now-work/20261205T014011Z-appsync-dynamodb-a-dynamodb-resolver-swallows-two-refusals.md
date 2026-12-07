Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: appsync__dynamodb.appsync-ddb-query-resolver-malformed-next-token-rejected appsync__dynamodb.appsync-vtl-put-item-attribute-not-exists-on-taken-key-rejected
Issue-Key: appsync__dynamodb.appsync-ddb-query-resolver-malformed-next-token-rejected|run#15|AssertionError|assert bad_token_resp.get("errors"), f"a nextToken AppSync never minted was accepted: {bad_token_resp}"
Issue-Key: appsync__dynamodb.appsync-vtl-put-item-attribute-not-exists-on-taken-key-rejected|run#36|AssertionError|assert len(errors) == 1, f"expected one GraphQL error, got {clash!r}"
Issue-Commit: d0dff04b7791c67f6cc5f830ec3f8e01ed697a51

# appsync__dynamodb: a DynamoDB resolver swallows two refusals — a nextToken AppSync never minted is accepted, and a PutItem whose attribute_not_exists condition fails answers a bare null with no GraphQL error (2 causes)

> _Note: this issue was identified against the code base at commit `d0dff04b7791c67f6cc5f830ec3f8e01ed697a51`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutItem

## Description
Two independent net-new causes in the AMAZON_DYNAMODB resolver path. In both, a call AWS REFUSES is served by the emulator as a clean HTTP 200 whose field is null and whose response document carries no `errors` member at all, so a client cannot tell a refusal from an empty result.

Cause 1 of 2: a Query resolver accepts a pagination token AppSync never minted.
AWS: not modeled in Smithy — the AppSync model (services/service-com-amazonaws-appsync-awsdeepdishcontrolplaneservice/smithy-model/com-amazonaws-appsync-awsdeepdishcontrolplaneservice.json) describes only the control plane; the request object's `nextToken` is resolver mapping-template behavior, so this is documented-resolver + recorded behavior. AppSync mints an opaque, signed pagination token for a DynamoDB `Query`; a token it did not mint is rejected before the table is touched. The recording shows HTTP 200 carrying exactly one GraphQL error whose `errorType` is the fixed string `IllegalArgument` and whose `message` is the fixed string `Invalid pagination token given.` (no variable parts — the bogus token is not echoed), with the queried field set to null (`data.<field>` is null, not an object holding null members). The SAME query with no token still serves the page it would otherwise have skipped to, proving the rejection is the token's and not a blanket failure.
Emulator: serves HTTP 200 with NO `errors` member and `data.listItems` = {'items': None, 'nextToken': None} — the unminted token was accepted, the field was not nulled, and `items` came back null instead of the items the table holds.
Why: a forged, truncated or cross-API token is silently treated as "end of data". A paginating client that corrupts or replays a token sees an empty page and stops, losing rows with no error; code that validates tokens by round-tripping them cannot detect tampering, and a null `items` where the schema promises a list breaks clients that iterate the result.
Fix: the AMAZON_DYNAMODB resolver's Query pagination component — the step that decodes the request object's `nextToken` must verify the token is one this service minted for this request shape and, when it is not, fail the field with the `IllegalArgument` / `Invalid pagination token given.` GraphQL error and a null field, instead of falling back to "no page".
Traces: appsync__dynamodb.appsync-ddb-query-resolver-malformed-next-token-rejected.

Cause 2 of 2: a VTL PutItem refused by its `attribute_not_exists` condition produces no GraphQL error.
AWS: not modeled in Smithy (the condition block is resolver mapping-template behavior; documented at AppSync's DynamoDB condition-expressions reference) — recorded behavior: a `{"version":"2017-02-28","operation":"PutItem", ... "condition":{"expression":"attribute_not_exists(id)"}}` template aimed at a key that is already taken is refused by the table, and AppSync surfaces that to the field as HTTP 200 with `data` = {"<field>": null} AND exactly one GraphQL error whose `errorType` is the fixed string `DynamoDB:ConditionalCheckFailedException` and whose `message` begins with the fixed text `The conditional request failed`, followed by the SDK's suffix ` (Service: DynamoDb, Status Code: 400, Request ID: <per-request id>) (SDK Attempt Count: <n>)` — the service name and the 400 are fixed for this error class, the request id and attempt count are per-run values and not part of the template. The stored item is left exactly as it was. Re-sending the identical item for the same key, and putting a free key, both still succeed.
Emulator: the refusal is detected far enough to withhold the write result — it answers `{'data': {'reserve': None}}` — but emits NO `errors` member, so the `DynamoDB:ConditionalCheckFailedException` / `The conditional request failed` error never reaches the client. (This is NOT the absorb/compare defect of issues/things-that-do-not-work/20261204T183724Z-appsync-dynamodb-a-vtl-deleteitem-whose-condition-fails.md, which is about an error being raised where AWS raises none; here AWS raises an error and the emulator raises none. Nor is it issues/things-that-do-not-work/20261202T195024Z-appsync-dynamodb-a-custom-conditionalcheckfailedhandler-retrymapping-that-changes.md or 20261129T041500Z-appsync-dynamodb-conflict-handler-event-api-and-js-resolver.md: no conflict handler is configured on this resolver.)
Why: create-if-absent is the standard way to claim a unique key (seat, username, idempotency key). Against AWS the losing writer gets a typed conflict error it can branch on; against the emulator it gets an indistinguishable null, so a client cannot tell "someone else holds this key" from "the field returned nothing" and will happily report success or retry forever. `$ctx.error` branches in response templates also never fire.
Fix: the AMAZON_DYNAMODB resolver's condition-failure path for PutItem — when the table refuses the write on the request object's `condition`, it must populate the field error (`errorType` DynamoDB:ConditionalCheckFailedException, message `The conditional request failed` plus the service/status suffix) alongside the null field, rather than returning a null result with an empty error list.
Traces: appsync__dynamodb.appsync-vtl-put-item-attribute-not-exists-on-taken-key-rejected.

## Evidence
Failing checks (verdict: mismatch, both): appsync__dynamodb.appsync-ddb-query-resolver-malformed-next-token-rejected, appsync__dynamodb.appsync-vtl-put-item-attribute-not-exists-on-taken-key-rejected.

Cause 1 — appsync__dynamodb.appsync-ddb-query-resolver-malformed-next-token-rejected, assertion at check line 92:
  assert bad_token_resp.get("errors"), f"a nextToken AppSync never minted was accepted: {bad_token_resp}"
  AssertionError: a nextToken AppSync never minted was accepted: {'data': {'listItems': {'items': None, 'nextToken': None}}}
  Setup: PAY_PER_REQUEST table keyed (pk HASH, sk RANGE) holding one row {pk, sk: "item-0001"}; an IAM role trusted by appsync.amazonaws.com granting dynamodb:Query on it; an API_KEY GraphQL API with `type Query { listItems(pk: String!, limit: Int, nextToken: String): ItemPage }` and a UNIT resolver over an AMAZON_DYNAMODB data source whose request template is {"version":"2017-02-28","operation":"Query","query":{"expression":"pk = :pk","expressionValues":{":pk": toDynamoDBJson($ctx.args.pk)}},"limit": defaultIfNull($ctx.args.limit, 20),"nextToken": toJson(defaultIfNullOrBlank($ctx.args.nextToken, null))} and response template {"items": toJson($ctx.result.items), "nextToken": toJson($ctx.result.nextToken)}.
  A warm-up query with NO token succeeded first (so this is not IAM propagation lag — the check retries only on "is not authorized to perform" / "Unable to assume role" / invalid-security-token messages).
  Then nextToken="not-a-real-token":
    EXPECTED (AWS): one error, errorType 'IllegalArgument', message 'Invalid pagination token given.', and data.listItems is null.
    ACTUAL (emulator): no errors member; data.listItems = {'items': None, 'nextToken': None}.
  The following assertions (errorType, message, null field, and the no-token query still returning [{'pk': pk, 'sk': 'item-0001'}]) were not reached.

Cause 2 — appsync__dynamodb.appsync-vtl-put-item-attribute-not-exists-on-taken-key-rejected, assertion at check line 240:
  assert len(errors) == 1, f"expected one GraphQL error, got {clash!r}"
  AssertionError: expected one GraphQL error, got {'data': {'reserve': None}}
  Setup: PAY_PER_REQUEST table keyed by id (S); IAM role trusted by appsync.amazonaws.com granting dynamodb:PutItem and dynamodb:GetItem on it; API_KEY GraphQL API with `type Mutation { reserve(id: ID!, holder: String!): Seat }`; UNIT resolver over AMAZON_DYNAMODB whose request template is {"version":"2017-02-28","operation":"PutItem","key":{"id": toDynamoDBJson($ctx.args.id)},"attributeValues":{"holder": toDynamoDBJson($ctx.args.holder)},"condition":{"expression":"attribute_not_exists(id)"}} and response template $util.toJson($ctx.result).
  Leg that PASSES: reserve(id:"row4-seat12", holder:"mira") on the free key -> no errors, data.reserve = {id, holder}, item stored as sent.
  Leg that DIVERGES: reserve(id:"row4-seat12", holder:"omar") on the now-taken key.
    EXPECTED (AWS): HTTP 200, data = {"reserve": null} AND exactly one error with errorType 'DynamoDB:ConditionalCheckFailedException' and message whose text before ' (Service: ' is 'The conditional request failed'; the stored item stays {id: row4-seat12, holder: mira}.
    ACTUAL (emulator): {'data': {'reserve': None}} with no errors member at all. (data == {"reserve": None} asserted one line earlier did pass.)
  Not reached: stored-item-unchanged check, the "re-sending the identical stored item succeeds" leg, and the "a different free key still succeeds" leg.

Neither message carries a variable part except the SDK suffix's per-request id/attempt count, which are explicitly stripped by the checks (message.split(' (Service: ')[0]) and are not requirements.

## Steps to Reproduce
Cause 1 (unminted pagination token):
1. CreateTable BillingMode=PAY_PER_REQUEST, AttributeDefinitions [{pk,S},{sk,S}], KeySchema [{pk,HASH},{sk,RANGE}]; wait table_exists; PutItem {pk:<pk>, sk:"item-0001"}.
2. CreateRole trusted by appsync.amazonaws.com with an inline policy allowing dynamodb:Query on the table ARN.
3. CreateGraphqlApi authenticationType=API_KEY; CreateApiKey; StartSchemaCreation with
     type Item { pk: String! sk: String! }
     type ItemPage { items: [Item] nextToken: String }
     type Query { listItems(pk: String!, limit: Int, nextToken: String): ItemPage }
     schema { query: Query }
   and poll GetSchemaCreationStatus to SUCCESS.
4. CreateDataSource type=AMAZON_DYNAMODB with serviceRoleArn and dynamodbConfig {tableName, awsRegion}; CreateResolver on Query.listItems with the Query request template (expression "pk = :pk", limit from args, nextToken from args) and response template {"items": $util.toJson($ctx.result.items), "nextToken": $util.toJson($ctx.result.nextToken)}.
5. POST {query: ListItems, variables: {pk}} with header x-api-key to uris.GRAPHQL -> succeeds, items = [{pk, sk:"item-0001"}] (warm-up past role propagation).
6. POST the same query with variables {pk, nextToken: "not-a-real-token"}.
   EXPECTED: HTTP 200 with exactly one error: errorType 'IllegalArgument', message 'Invalid pagination token given.', and data.listItems = null.
   ACTUAL: no errors; data.listItems = {'items': null, 'nextToken': null}.
7. Re-send step 5's query to confirm the rejection was the token's, not a blanket failure — it must still serve the row.

Cause 2 (PutItem attribute_not_exists on a taken key):
1. CreateTable PAY_PER_REQUEST keyed by id (S); wait table_exists; note the table ARN.
2. CreateRole trusted by appsync.amazonaws.com; inline policy allowing dynamodb:PutItem and dynamodb:GetItem on that ARN.
3. CreateGraphqlApi authenticationType=API_KEY; StartSchemaCreation with
     type Seat { id: ID! holder: String }
     type Query { ping: String }
     type Mutation { reserve(id: ID!, holder: String!): Seat }
     schema { query: Query mutation: Mutation }
   poll to SUCCESS/ACTIVE; CreateDataSource type=AMAZON_DYNAMODB over the table; CreateResolver Mutation.reserve with requestMappingTemplate {"version":"2017-02-28","operation":"PutItem","key":{"id":$util.dynamodb.toDynamoDBJson($ctx.args.id)},"attributeValues":{"holder":$util.dynamodb.toDynamoDBJson($ctx.args.holder)},"condition":{"expression":"attribute_not_exists(id)"}} and responseMappingTemplate $util.toJson($ctx.result); CreateApiKey.
4. POST mutation reserve(id:"row4-seat12", holder:"mira") with x-api-key -> succeeds; GetItem shows {id: row4-seat12, holder: mira}.
5. POST mutation reserve(id:"row4-seat12", holder:"omar") — the key is taken, so attribute_not_exists(id) cannot hold.
   EXPECTED: HTTP 200, data = {"reserve": null} AND exactly one error with errorType 'DynamoDB:ConditionalCheckFailedException' and message starting 'The conditional request failed'; GetItem still returns {id: row4-seat12, holder: mira}.
   ACTUAL: {'data': {'reserve': null}} with no errors member.
6. Confirm the fix does not over-reject: reserve(id:"row4-seat12", holder:"mira") (identical item) and reserve(id:"row4-seat13", holder:"omar") (free key) must both still succeed and store as sent.
