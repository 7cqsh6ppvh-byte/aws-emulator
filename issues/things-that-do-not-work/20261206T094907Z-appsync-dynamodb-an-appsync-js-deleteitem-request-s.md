Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: appsync__dynamodb.appsync-mutations-without-condition-apply-whatever-the-item-state
Issue-Key: appsync__dynamodb.appsync-mutations-without-condition-apply-whatever-the-item-state|_refused#49|AssertionError|assert status == 200 and len(errors) == 1, f"{field} was expected to be refused: {status} {body!r}"
Issue-Commit: e9bdb54e29edc7be24872edbe14353da7d005b9c

# appsync__dynamodb: an APPSYNC_JS DeleteItem request's `condition` block is still never evaluated — a conditioned delete of an absent key answers a clean success (regression of a fixed issue)

> _Note: this issue was identified against the code base at commit `e9bdb54e29edc7be24872edbe14353da7d005b9c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateResolver

## Description
Cause 1 of 1: an AMAZON_DYNAMODB resolver whose request object is `{operation: 'DeleteItem', key, condition: {expression: 'attribute_exists(<keyAttribute>)'}}` does not evaluate the `condition` section at all, so a conditioned delete aimed at a key that does not exist is reported to the field as an ordinary successful (null-result) delete instead of being refused.

This is the SAME divergence, with the same assertion and the same emulator answer, that Cause 1 of issues/things-that-now-work/20261129T154851Z-appsync-dynamodb-4-net-new-causes-a-conditional.md claimed to fix (that issue is now marked fixed, and the check it names is this check). The check is not marked ALREADY FILED or OWNED in this replay, and no open issue carries it: 20261205T014011Z-appsync-dynamodb-a-dynamodb-resolver-swallows-two-refusals.md is the PutItem/`attribute_not_exists` and pagination-token pair (there the error envelope is dropped for a VTL PutItem), and 20261129T041500Z-appsync-dynamodb-conflict-handler-event-api-and-js-resolver.md is about invoking a configured conflict handler — none is configured on this resolver. So the condition section of the DeleteItem request remains unimplemented today.

AWS: not modeled in Smithy — smithy_query(query="shape", shape="SyncConfig,ConflictHandlerType,DataSourceType") on services/service-com-amazonaws-appsync-awsdeepdishcontrolplaneservice/smithy-model/com-amazonaws-appsync-awsdeepdishcontrolplaneservice.json models only the resolver-level sync/conflict members (conflictHandler OPTIMISTIC_CONCURRENCY|LAMBDA|AUTOMERGE|NONE, conflictDetection VERSION|NONE) and says nothing about the request object's own `condition` block; that block is documented resolver behavior (AppSync JS resolver reference, DynamoDB condition expressions) plus recorded behavior. The recording shows: a DeleteItem request carrying `condition.expression = 'attribute_exists(code)'` sent for a key the table does not hold is refused — HTTP 200 carrying EXACTLY ONE GraphQL error whose `errorType` is the fixed string `DynamoDB:ConditionalCheckFailedException` and whose `message` is the fixed sentence `The conditional request failed` followed by AWS's SDK suffix ` (Service: DynamoDb, Status Code: 400, Request ID: <per-request id>) (SDK Attempt Count: <n>)` — the fixed phrase, the service name `DynamoDb` and the 400 are the requirement; the request id and attempt count are per-run values and are not part of the template — and the field's data is null (`data.<field>` is null). The same resolver with the condition section REMOVED must still succeed on the absent key (an unconditional DeleteItem of a missing key is a no-op success returning null), and the same conditioned resolver aimed at a STORED key must delete it and return the old item.

Emulator: the conditioned DeleteItem on the absent key answers HTTP 200 with `{'data': {'releaseIfPresent': None}}` and NO `errors` member at all — indistinguishable from the unconditional no-op delete. In the very same check the conditioned UpdateItem on an absent key (`attribute_exists(code)`) and the conditioned PutItem on a stored key (`attribute_not_exists(code)`) were both refused correctly with the ConditionalCheckFailedException envelope, so the gap is specific to the DeleteItem request's condition section, not to condition evaluation in general. Hypothesis: the post-failure absorb/compare step introduced for the fixed issue issues/things-that-now-work/20261204T183724Z-appsync-dynamodb-a-vtl-deleteitem-whose-condition-fails.md (where a conditional delete of an ALREADY-ABSENT row must be absorbed into a 200/no-errors answer) is being applied to every DeleteItem condition failure, including the `attribute_exists(<keyAttribute>)` form that AWS's recording refuses; whichever of the two paths is responsible, both recorded outcomes must hold at once, so a fix must distinguish them rather than absorb unconditionally.

Why: presence-conditioned deletes are how a client makes a delete idempotent-but-detectable — lease release, tombstone guards, compare-and-delete, claim/unclaim of a unique key. Against AWS the loser gets a typed `DynamoDB:ConditionalCheckFailedException` it can branch on; against the emulator it gets the same clean null a real delete produces, so it takes the success branch and silently loses the conflict, and `ctx.error` branches in the response function (which re-raise via `util.error(ctx.error.message, ctx.error.type)`) never fire.

Fix: the AMAZON_DYNAMODB data-source resolver's DeleteItem request handler — the component that translates the request object onto the DeleteItem call must carry the `condition` section's expression/expressionNames/expressionValues onto the write (as the UpdateItem and PutItem paths already do) and surface the table's refusal as the single-error envelope (`errorType` DynamoDB:ConditionalCheckFailedException, message `The conditional request failed` plus the SDK suffix) with a null field, without regressing the recorded absorb case for a condition that the stored state already satisfies.

Traces: appsync__dynamodb.appsync-mutations-without-condition-apply-whatever-the-item-state.

## Evidence
Failing check (verdict: mismatch): appsync__dynamodb.appsync-mutations-without-condition-apply-whatever-the-item-state.

Assertion that fired (check helper `_refused`, check line 168, reached from run line 287):
  assert status == 200 and len(errors) == 1, f"{field} was expected to be refused: {status} {body!r}"
  AssertionError: releaseIfPresent was expected to be refused: 200 {'data': {'releaseIfPresent': None}}

Setup replayed by the check: a PAY_PER_REQUEST DynamoDB table keyed by `code` (S); an IAM role trusted by appsync.amazonaws.com with an inline policy allowing dynamodb:UpdateItem, dynamodb:PutItem and dynamodb:DeleteItem on that table ARN; an API_KEY GraphQL API with schema
  type Seat { code: ID! holder: String fare: Int }
  type Mutation { assign/assignIfPresent(code,holder), replace/replaceIfAbsent(code,fare), release/releaseIfPresent(code) }
and six UNIT APPSYNC_JS (runtimeVersion 1.0.0) resolvers over an AMAZON_DYNAMODB data source. The *IfPresent/*IfAbsent variants are identical to their plain siblings except for one added line, `req.condition = { expression: 'attribute_exists(code)' }` (or `attribute_not_exists(code)`); every response function re-raises with `if (ctx.error) { util.error(ctx.error.message, ctx.error.type); }`.

Legs that PASS (emulator agrees with AWS) before the divergence:
  - assignIfPresent (UpdateItem + attribute_exists(code)) on an ABSENT key -> one error ('DynamoDB:ConditionalCheckFailedException', 'The conditional request failed'), nothing created.
  - assign (UpdateItem, no condition) on an absent key -> creates the item; data {code, holder:'ana', fare:null}.
  - replaceIfAbsent (PutItem + attribute_not_exists(code)) on a STORED key -> one error ('DynamoDB:ConditionalCheckFailedException', 'The conditional request failed'), stored item unchanged.
  - replace (PutItem, no condition) on the stored key -> replaces the item whole.
  - release (DeleteItem, NO condition) on a stored key, and again on the now-absent key -> both succeed, second returns null.

Leg that DIVERGES — releaseIfPresent (DeleteItem + condition attribute_exists(code)) for a key that was just deleted:
  EXPECTED (AWS): HTTP 200, exactly one GraphQL error, errorType 'DynamoDB:ConditionalCheckFailedException', message text before ' (Service: ' equal to 'The conditional request failed', and data.releaseIfPresent null; the key stays absent.
  ACTUAL (emulator): HTTP 200, {'data': {'releaseIfPresent': None}} with no 'errors' member at all.

Not reached: the assertion that the refused delete left nothing behind, and the final leg where the SAME conditioned delete aimed at the stored key must delete it and return {code, holder:null, fare:99}.

Message anatomy: fixed text = 'The conditional request failed'; 'DynamoDb' and status 400 are fixed for this error class; Request ID and SDK Attempt Count are per-run values which the check strips (message.partition(' (Service: ')[0]) and are not requirements. The table name, role name, API id and seat codes above are per-run generated names, not requirements.

Prior filing: this exact check and assertion are Cause 1 of issues/things-that-now-work/20261129T154851Z-appsync-dynamodb-4-net-new-causes-a-conditional.md, which is marked fixed; the emulator's answer is byte-for-byte what that issue recorded, so the condition section of the DeleteItem request is still not evaluated.

## Steps to Reproduce
1. CreateTable BillingMode=PAY_PER_REQUEST, AttributeDefinitions [{code,S}], KeySchema [{code,HASH}]; wait table_exists; note the ARN.
2. CreateRole trusted by appsync.amazonaws.com (sts:AssumeRole); PutRolePolicy allowing dynamodb:UpdateItem, dynamodb:PutItem, dynamodb:DeleteItem on that ARN.
3. CreateGraphqlApi authenticationType=API_KEY; CreateApiKey; StartSchemaCreation with
     type Seat { code: ID! holder: String fare: Int }
     type Query { seat(code: ID!): Seat }
     type Mutation { assign(code: ID!, holder: String!): Seat  assignIfPresent(code: ID!, holder: String!): Seat  replace(code: ID!, fare: Int!): Seat  replaceIfAbsent(code: ID!, fare: Int!): Seat  release(code: ID!): Seat  releaseIfPresent(code: ID!): Seat }
     schema { query: Query mutation: Mutation }
   and poll GetSchemaCreationStatus to SUCCESS.
4. CreateDataSource name="seats", type=AMAZON_DYNAMODB, serviceRoleArn=<role>, dynamodbConfig={tableName, awsRegion}.
5. CreateResolver for each field, kind=UNIT, dataSourceName="seats", runtime={name: APPSYNC_JS, runtimeVersion: 1.0.0}:
   - release:          request returns { operation: 'DeleteItem', key: util.dynamodb.toMapValues({ code: ctx.args.code }) }
   - releaseIfPresent: the same, plus req.condition = { expression: 'attribute_exists(code)' }
   (assign/assignIfPresent are the UpdateItem pair with expression 'SET holder = :h'; replace/replaceIfAbsent the PutItem pair; every response function does `if (ctx.error) { util.error(ctx.error.message, ctx.error.type); }` then returns ctx.result.)
6. PutItem a row for code=<stored>; pick a second code=<fresh>.
7. POST (header x-api-key) `mutation { release(code: <fresh>) { code holder fare } }` twice — both must succeed, the second returning null (passes today).
8. POST `mutation { releaseIfPresent(code: <fresh>) { code holder fare } }` while <fresh> is ABSENT.
   EXPECTED: HTTP 200 with exactly one error, errorType 'DynamoDB:ConditionalCheckFailedException', message beginning 'The conditional request failed', data.releaseIfPresent null; GetItem(<fresh>) still absent.
   ACTUAL: HTTP 200, {'data': {'releaseIfPresent': null}}, no errors member.
9. Confirm the fix does not over-reject: POST `releaseIfPresent(code: <stored>)` — it must succeed, return the old item ({code: <stored>, holder: null, fare: 99} for the check's state) and remove it; and the conditioned UpdateItem/PutItem legs of step 5 must still be refused exactly as they are today.
10. Confirm the recorded absorb case of the fixed issue 20261204T183724Z (a VTL DeleteItem conditioned on `#r = :rev` replayed against an already-deleted key answering 200 with NO errors) still holds, so the two DeleteItem condition outcomes are distinguished rather than one absorbing the other.
