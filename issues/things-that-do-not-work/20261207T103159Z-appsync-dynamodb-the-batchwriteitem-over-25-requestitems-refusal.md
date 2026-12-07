Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: appsync__dynamodb.appsync-js-batch-delete-over-25-keys-rejected appsync__dynamodb.appsync-js-batch-put-over-25-items-rejected-and-writes-nothing appsync__dynamodb.vtl-batch-delete-item-of-26-keys-rejected-and-table-unchanged
Issue-Key: appsync__dynamodb.appsync-js-batch-delete-over-25-keys-rejected|run#37|AssertionError|assert got == want, f"the 26-key refusal was {got!r}, expected {want!r}"
Issue-Key: appsync__dynamodb.appsync-js-batch-put-over-25-items-rejected-and-writes-nothing|run#20|AssertionError|assert got == ("DynamoDB:DynamoDbException", f"{VALUE_HEAD}{{{table}=[", LENGTH_CLAUSE, "DynamoDb, Status Code: 400"), (
Issue-Key: appsync__dynamodb.vtl-batch-delete-item-of-26-keys-rejected-and-table-unchanged|run#35|AssertionError|assert got == want, f"the 26-key refusal was {got!r}, expected {want!r}"
Issue-Commit: 8f9ef22d471065ba1c4ccee93246e281180e69ab

# appsync__dynamodb: the BatchWriteItem over-25 RequestItems refusal message drops the echoed value, names the wrong path and uses the single-member constraint clause instead of AWS's map-value aggregate

> _Note: this issue was identified against the code base at commit `8f9ef22d471065ba1c4ccee93246e281180e69ab`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
BatchWriteItem

## Description
ONE net-new root cause in the appsync__dynamodb service group. Three grounding checks; none is reported owned by an open issue nor blocked by an unimplemented scaffold stub.

=== Cause 1 of 1: the ValidationException message DynamoDB emits when a BatchWriteItem RequestItems entry carries more than 25 write requests is built from the wrong constraint template ===
Failing checks: appsync__dynamodb.appsync-js-batch-delete-over-25-keys-rejected, appsync__dynamodb.appsync-js-batch-put-over-25-items-rejected-and-writes-nothing, appsync__dynamodb.vtl-batch-delete-item-of-26-keys-rejected-and-table-unchanged (3 checks).

AWS: Smithy (dynamodb, awsJson1_0) models BatchWriteItem.RequestItems as com.amazonaws.dynamodb#BatchWriteItemRequestMap — a map with @length min 1 max 25, key TableArn, and value target WriteRequests which itself carries @length min 1 max 25. The constraint a 26-request entry violates is therefore the one on the MAP VALUE, not on the map, and AWS reports it that way. The refusal class is ValidationException at HTTP 400. The message text is recorded behavior only; AWS answers the aggregated map-value form:
  1 validation error detected: Value '<echoed RequestItems map>' at 'requestItems' failed to satisfy constraint: Map value must satisfy constraint: [Member must have length less than or equal to 25, Member must have length greater than or equal to 1]
Fixed text (the requirement): "1 validation error detected: Value '", "' at 'requestItems' failed to satisfy constraint: Map value must satisfy constraint: [Member must have length less than or equal to 25, Member must have length greater than or equal to 1]". Variable part: the single slot holding the echoed RequestItems map as the request supplied it, rendered in AWS's Java-map form, i.e. opening with '{' then the table key, '=[' and the request entries — the checks pin only its leading '{<table>=[' because the rest is the request's own payload. The member path 'requestItems' is fixed text, lower-cased, with NO table name and NO '.member' suffix appended to it. Reached through an AppSync DynamoDB data source, this same refusal surfaces in the GraphQL response as a single error with errorType 'DynamoDB:DynamoDbException' whose message is DynamoDB's sentence with the SDK's own suffix ' (Service: DynamoDb, Status Code: 400, Request ID: <id>) (SDK Attempt Count: 1)' — the status token 'DynamoDb, Status Code: 400' is fixed text; the request id and attempt count are per-run values and are not part of the requirement.

Emulator: the status (400) and the error code / errorType ('DynamoDB:DynamoDbException') are correct, but the message is rendered from the single-member @length template rather than the map-value aggregate one, and so diverges in three ways at once:
  1 validation error detected: Value at 'RequestItems.<table-name>.member' failed to satisfy constraint: Member must have length less than or equal to 25 (Service: DynamoDb, Status Code: 400, Request ID: <id>) (SDK Attempt Count: 1)
  (a) the echoed rejected value is omitted entirely — the message jumps straight from "detected: " to "Value at", so AWS's "Value '<map>' at" slot is absent;
  (b) the member path is 'RequestItems.<table-name>.member' — capital-R 'RequestItems', with the request's table name and a '.member' element interpolated into it — where AWS emits the bare lower-cased 'requestItems';
  (c) the constraint clause is the single-member sentence "Member must have length less than or equal to 25" instead of AWS's aggregate "Map value must satisfy constraint: [Member must have length less than or equal to 25, Member must have length greater than or equal to 1]", so the lower bound is never named.
Because the emulator's text contains no "' at 'requestItems'" substring at all, a client splitting the message on AWS's landmarks recovers empty strings for the constraint clause and the service/status origin — that is what two of the three checks report as empty trailing tuple members.

Why: this refusal is the only signal a client gets that its batch exceeded the 25-request cap, and the three diverging parts are exactly the parts a client reads. A client that branches on, logs or asserts the constraint clause never sees the 25-item ceiling stated in AWS's words, and never sees the lower bound; one that parses the member path to learn WHICH input member it mis-sized is handed a path ('RequestItems.<table>.member') that AWS never emits and that embeds a per-request table name, so any path-keyed error mapping mis-keys or fails to match; and one that reads back the echoed value to retry with a trimmed batch gets nothing to read. Through AppSync the wrong text is what reaches the GraphQL caller verbatim, so the divergence is client-visible on the data plane, not just on a direct SDK call.

Fix: the shared @length-constraint message builder used by the dynamodb BatchWriteItem input validation (the same builder the open empty-RequestItems wording issues already touch). When the violated @length sits on a map's VALUE shape, it must emit the aggregate 'Map value must satisfy constraint: [<max clause>, <min clause>]' form at the map member's own modelled path, lower-cased as 'requestItems', rather than descending into a synthetic 'RequestItems.<key>.member' path and reporting only the bound that was breached; and the builder must include the "Value '<echoed input>' at" prefix for this class of refusal. The AppSync DynamoDB data-source error relay already forwards the message unchanged and needs no change.

Related, and NOT covering this cause (the suite reports none of these three checks owned, so no open issue carries their replay keys; named only so a fixer can keep the BatchWriteItem message work together): 20261130T233222Z-dynamodb-5-net-new-causes-batchwriteitem-s-empty.md, which is fixed and addressed the EMPTY-RequestItems refusal (a required-parameter sentence on the map's min bound) — a different template slot from the over-25 map-value clause filed here, and the call here is refused by both AWS and the emulator, so this is not a reopening of it; 20261201T152322Z-dynamodb-validationexception-detail-text-diverges-wrong-reason-wording.md and 20261206T233802Z-dynamodb-5-net-new-causes-validationexception-messages-carry.md, other ValidationException wording defects on other operations.

Traces: the three check ids listed above, all in trace_ids.

## Evidence
From one replay of simparity-behavioral-aws-v1 against the emulator built from this checkout: 774/823 passed (94.0%), 45 mismatched, 4 errored, 0 skipped, bootstrap_signal false. appsync__dynamodb answers 179/188 of its checks, so this is a fidelity defect and not a service that is down. Of its 9 failures, 6 are reported owned by open issues; the 3 below are the net-new ones and all carry the same message divergence.

[mismatch] appsync__dynamodb.appsync-js-batch-delete-over-25-keys-rejected
  check_appsync__dynamodb_appsync_js_batch_delete_over_25_keys_rejected.py:217
    assert got == want, f"the 26-key refusal was {got!r}, expected {want!r}"
  Actual (emulator): ('DynamoDB:DynamoDbException', "1 validation error detected: Value at 'RequestItems.<table>.member' failed to satisfy constraint: Member must have length less than or equal to 25 (Service: DynamoDb, Status Code: 400, Request ID: <id>) (SDK Attempt Count: 1)", '', '')
  Expected (AWS): ('DynamoDB:DynamoDbException', '1 validation error detected: ', "requestItems' failed to satisfy constraint: Map value must satisfy constraint: [Member must have length less than or equal to 25, Member must have length greater than or equal to 1]", 'DynamoDb, Status Code: 400')
  The last two tuple members come back EMPTY because the check splits the message on "' at '" and " (Service: "; the emulator's text contains no "' at '" landmark, so neither the constraint clause nor the service/status origin can be recovered from it. Request path: an APPSYNC_JS resolver calling ddb.batchDelete({tables: {<table>: 26 keys}}) over an IAM-auth GraphQL API.

[mismatch] appsync__dynamodb.appsync-js-batch-put-over-25-items-rejected-and-writes-nothing
  check_appsync__dynamodb_appsync_js_batch_put_over_25_items_rejected_and_writes_nothing.py:97
    assert got == ("DynamoDB:DynamoDbException", f"{VALUE_HEAD}{{{table}=[", LENGTH_CLAUSE, "DynamoDb, Status Code: 400")
  Actual (emulator): ('DynamoDB:DynamoDbException', "1 validation error detected: Value at 'RequestItems.<table>", '', '')
  Expected (AWS): ('DynamoDB:DynamoDbException', "1 validation error detected: Value '{<table>=[", ' failed to satisfy constraint: Map value must satisfy constraint: [Member must have length less than or equal to 25, Member must have length greater than or equal to 1]', 'DynamoDb, Status Code: 400')
  The second tuple member is the message's first len("1 validation error detected: Value '") + len(table) + 3 characters: AWS has "Value '{<table>=[" there (the echoed map), the emulator has "Value at 'RequestItems.<table>" (no echoed value, capitalised dotted path). The 25-row leg of the same check PASSES — batchPut writes all 25 rows and reports 25 — so only the over-limit refusal's text diverges. The check's closing assertion that the refused 26-row batch wrote 0 rows is never reached.

[mismatch] appsync__dynamodb.vtl-batch-delete-item-of-26-keys-rejected-and-table-unchanged
  check_appsync__dynamodb_vtl_batch_delete_item_of_26_keys_rejected_and_table_unchanged.py:227
    assert got == want, f"the 26-key refusal was {got!r}, expected {want!r}"
  Actual (emulator): ('DynamoDB:DynamoDbException', "1 validation error detected: Value at 'RequestItems.<table>.member' failed to satisfy constraint: Member must have length less than or equal to 25 (Service: DynamoDb, Status Code: 400, Request ID: <id>) (SDK Attempt Count: 1)")
  Expected (AWS): ('DynamoDB:DynamoDbException', "1 validation error detected: Value '<keys>' at 'requestItems' failed to satisfy constraint: Map value must satisfy constraint: [Member must have length less than or equal to 25, Member must have length greater than or equal to 1] (Service: DynamoDb, Status Code: 400, Request ID: <id>) (SDK Attempt Count: 1)")
  Request path: a UNIT VTL resolver emitting {"version":"2018-05-29","operation":"BatchDeleteItem","tables":{<table>: 26 typed keys}}. This leg reaches DynamoDB through a different AppSync request-mapping path than the two APPSYNC_JS checks and produces the SAME wrong sentence, which places the defect in DynamoDB's BatchWriteItem validation rather than in either AppSync mapping layer.

In all three the HTTP status (400), the DynamoDB error class (ValidationException, surfaced as errorType 'DynamoDB:DynamoDbException') and the single-error count are correct. Table names, request ids and SDK attempt counts shown above are per-run values; the fixed text and the member path are the requirement.

## Steps to Reproduce
Boot the emulator from this checkout.

Direct reproduction (no AppSync needed — the defect is in DynamoDB's validation):
1. CreateTable(TableName=<T>, KeySchema=[pk HASH], AttributeDefinitions=[pk S], BillingMode='PAY_PER_REQUEST'); wait ACTIVE.
2. Call BatchWriteItem(RequestItems={<T>: [26 DeleteRequests, each Key={'pk':{'S':'k-<i>'}}]}).
   Expected (AWS): HTTP 400 ValidationException, message "1 validation error detected: Value '{<T>=[<echoed write requests>]}' at 'requestItems' failed to satisfy constraint: Map value must satisfy constraint: [Member must have length less than or equal to 25, Member must have length greater than or equal to 1]".
   Observed: HTTP 400 ValidationException, message "1 validation error detected: Value at 'RequestItems.<T>.member' failed to satisfy constraint: Member must have length less than or equal to 25" — no echoed value, capitalised dotted member path, single-member clause, lower bound never named.
3. Repeat with 26 PutRequests instead of DeleteRequests: same divergence.
4. Contrast with 25 requests: accepted, UnprocessedItems {}, all 25 applied (already correct).

Through AppSync (as the three checks do it):
5. Create a GraphQL API with authenticationType AWS_IAM and an IAM service role granting dynamodb:BatchWriteItem on <T>; add a DynamoDB data source for <T>.
6a. APPSYNC_JS path: attach a UNIT resolver whose request() returns ddb.batchDelete({tables: {<T>: ctx.args.ids.map(id => ({pk: id}))}}) (or ddb.batchPut({tables: {<T>: 26 rows}})) and whose response() calls util.error(ctx.error.message, ctx.error.type) when ctx.error is set.
6b. VTL path: attach a UNIT resolver whose request template is {"version":"2018-05-29","operation":"BatchDeleteItem","tables":{"<T>": <26 typed keys>}} and whose response template calls $util.error($ctx.error.message, $ctx.error.type).
7. POST the mutation with 26 ids over SigV4.
   Expected: one error, errorType 'DynamoDB:DynamoDbException', message = AWS's sentence from step 2 followed by ' (Service: DynamoDb, Status Code: 400, Request ID: <id>) (SDK Attempt Count: 1)'; the table unchanged (0 rows written for the batchPut case).
   Observed: the same errorType with the emulator's sentence from step 2 — splitting it on "' at 'requestItems'" yields no match, so the constraint clause and the 'DynamoDb, Status Code: 400' origin are unrecoverable.
8. Confirm the 25-request legs still pass, then re-replay the three check ids in trace_ids.
