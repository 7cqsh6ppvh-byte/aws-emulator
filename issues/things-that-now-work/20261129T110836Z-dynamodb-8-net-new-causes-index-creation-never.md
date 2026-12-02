Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: dynamodb.batch-write-item-capacity-per-table-entries-include-delete-requests dynamodb.batch-write-item-index-capacity-arms-mixed-sparse-lsi-item dynamodb.batch-write-item-oversized-gsi-partition-key-value-rejected-whole dynamodb.update-item-creates-and-grows-items-across-the-1kb-write-capacity-boundary dynamodb.update-item-gsi-key-move-recharges-an-all-projected-lsi dynamodb.update-item-gsi-partition-key-value-over-2048-bytes-rejected dynamodb.update-table-vector-index-search-schema-range-type-rejected dynamodb.update-table-vector-index-zero-dimensions-rejected dynamodb.execute-transaction-on-large-item-throttled-at-one-wcu-rejected dynamodb.update-item-increment-on-large-item-throttled-at-one-wcu-rejected dynamodb.batch-get-item-with-no-read-capacity-for-any-key-rejected dynamodb.put-item-nested-map-key-byte-limit-rejected dynamodb.update-item-attribute-updates-name-length-rejected dynamodb.scan-filter-map-key-over-65535-characters-rejected dynamodb.execute-statement-parameter-map-key-length-bounds-rejected dynamodb.execute-transaction-parameter-map-key-over-65535-chars-rejected dynamodb.write-capacity-counts-list-and-map-element-overhead dynamodb.item-size-limit-counts-list-element-overhead dynamodb.update-item-request-shape-byte-charges-by-clause-kind dynamodb.create-table-vector-index-twenty-include-names-rejected dynamodb.update-table-vector-index-include-attribute-count-out-of-bounds-rejected dynamodb.transact-get-items-top-level-vs-cancellation-error-class dynamodb.batch-execute-statement-or-sort-key-overlap-rejected-per-slot
Issue-Shape-Id: com.amazonaws.dynamodb#DynamoDB_20120810
Issue-Key: dynamodb.batch-write-item-capacity-per-table-entries-include-delete-requests|_wait_active#9|AssertionError|raise AssertionError(f"table {table} did not reach ACTIVE before the deadline")
Issue-Key: dynamodb.batch-write-item-index-capacity-arms-mixed-sparse-lsi-item|_wait_active#6|AssertionError|raise AssertionError(f"table {table} did not reach ACTIVE with its GSI before the deadline")
Issue-Key: dynamodb.batch-write-item-oversized-gsi-partition-key-value-rejected-whole|_wait_active#6|AssertionError|raise AssertionError(f"table {table} did not reach ACTIVE with its GSI before the deadline")
Issue-Key: dynamodb.update-item-creates-and-grows-items-across-the-1kb-write-capacity-boundary|_wait_active#6|AssertionError|raise AssertionError(f"table {table} not ACTIVE with its GSI before the deadline: {desc!r}")
Issue-Key: dynamodb.update-item-gsi-key-move-recharges-an-all-projected-lsi|_wait_active#6|AssertionError|raise AssertionError(f"table {table} did not reach ACTIVE with its GSI before the deadline: {desc!r}")
Issue-Key: dynamodb.update-item-gsi-partition-key-value-over-2048-bytes-rejected|_wait_active#6|AssertionError|raise AssertionError(f"table {table} not ACTIVE with its GSI before the deadline: {desc!r}")
Issue-Key: dynamodb|UpdateTable|ResourceInUseException
Issue-Key: dynamodb.execute-transaction-on-large-item-throttled-at-one-wcu-rejected|run#16|AssertionError|assert committed >= 1, (
Issue-Key: dynamodb.update-item-increment-on-large-item-throttled-at-one-wcu-rejected|run#15|AssertionError|assert accepted >= 1, (
Issue-Key: dynamodb|PutItem|ProvisionedThroughputExceededException
Issue-Key: dynamodb.put-item-nested-map-key-byte-limit-rejected|_refusal#14|AssertionError|raise AssertionError(f"the write was expected to be refused but succeeded: {answer!r}")
Issue-Key: dynamodb.update-item-attribute-updates-name-length-rejected|_refused_with#16|AssertionError|raise AssertionError(f"UpdateItem was accepted where a refusal was expected: {resp!r}")
Issue-Key: dynamodb.scan-filter-map-key-over-65535-characters-rejected|_refusal#13|AssertionError|raise AssertionError(f"expected the request to be refused, but it answered {result!r}")
Issue-Key: dynamodb.execute-statement-parameter-map-key-length-bounds-rejected|_refusal#19|AssertionError|raise AssertionError(f"the statement was accepted but must be refused; it returned {sorted(out)!r}")
Issue-Key: dynamodb.execute-transaction-parameter-map-key-over-65535-chars-rejected|_refusal#15|AssertionError|raise AssertionError(f"ExecuteTransaction was expected to be refused but returned {answer!r}")
Issue-Key: dynamodb.write-capacity-counts-list-and-map-element-overhead|run#7|AssertionError|assert cu == want, f"PutItem of {pk!r} consumed {cu!r} CapacityUnits, expected {want!r}"
Issue-Key: dynamodb|PutItem|ValidationException
Issue-Key: dynamodb.update-item-request-shape-byte-charges-by-clause-kind|run#7|AssertionError|assert delta == expected_delta, (
Issue-Key: dynamodb.create-table-vector-index-twenty-include-names-rejected|_refusal#5|AssertionError|raise AssertionError(f"the call was accepted where a refusal was expected: {result!r}")
Issue-Key: dynamodb.update-table-vector-index-include-attribute-count-out-of-bounds-rejected|_refusal#18|AssertionError|raise AssertionError(f"the call was accepted where a refusal was expected: {result!r}")
Issue-Key: dynamodb.transact-get-items-top-level-vs-cancellation-error-class|run#32|AssertionError|assert 'Item' not in responses[0], (
Issue-Key: dynamodb.batch-execute-statement-or-sort-key-overlap-rejected-per-slot|run#15|AssertionError|assert error.get("Message") == (
Issue-Commit: 2be4f5ca0893d88ecbca6ce7a9100715afe86670

# DynamoDB: 8 net-new causes — index creation never completes, first write on a low-capacity table always throttled, attribute-name limits unenforced, list/map size over-counted

> _Note: this issue was identified against the code base at commit `2be4f5ca0893d88ecbca6ce7a9100715afe86670`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateTable/UpdateTable/PutItem/UpdateItem/TransactGetItems/BatchExecuteStatement

## Description
Eight net-new root causes in the DynamoDB emulator, all grounded in failing behavioral checks listed under `### dynamodb`. None of these checks is marked ALREADY FILED or OWNED in the replay report.

=== Cause 1 of 8: a table's secondary or vector indexes never finish being created ===
AWS: CreateTable with GlobalSecondaryIndexes/LocalSecondaryIndexes answers TableStatus CREATING and then, without further client action, DescribeTable reports TableStatus ACTIVE with every GlobalSecondaryIndexDescription.IndexStatus = ACTIVE (Smithy: DescribeTable -> TableDescription.TableStatus of enum TableStatus, GlobalSecondaryIndexDescription.IndexStatus of enum IndexStatus [CREATING, UPDATING, DELETING, ACTIVE]); a vector index created through UpdateTable.VectorIndexUpdates progresses CREATING -> Backfilling=true -> IndexStatus ACTIVE, after which a further UpdateTable on that index is accepted. ResourceInUseException is modeled only for a resource that really is mid-change.
Emulator: six checks create a table with a GSI/LSI and poll DescribeTable until the table is ACTIVE with all indexes ACTIVE; none ever observes that state and each fails with 'table <name> did not reach ACTIVE with its GSI before the deadline' (two of them with the last DescribeTable result being None, i.e. the budget was already gone when the poll began). Two more checks that create a vector index and then call UpdateTable again are refused HTTP 400 ResourceInUseException 'Attempt to change a resource which is still in use: Index creation is in resource allocation phase. Retry deletion during backfilling phase or when the index is active. Table: <table> Index: <index>' — the index never leaves the resource-allocation phase, so no later UpdateTable can ever be accepted. The fixed text is 'Attempt to change a resource which is still in use: Index creation is in resource allocation phase. ...'; <table>/<index> are request values.
Why: any client that waits on the table_exists waiter or on IndexStatus==ACTIVE before writing (the CDK, Terraform, the SDK waiters, every seeding script) blocks forever, and no vector index can be altered or deleted after it is created.
Fix: the table/index lifecycle state machine in the DynamoDB control-plane state — the status progression applied after CreateTable and after UpdateTable's index-create path.
Traces: dynamodb.batch-write-item-capacity-per-table-entries-include-delete-requests, dynamodb.batch-write-item-index-capacity-arms-mixed-sparse-lsi-item, dynamodb.batch-write-item-oversized-gsi-partition-key-value-rejected-whole, dynamodb.update-item-creates-and-grows-items-across-the-1kb-write-capacity-boundary, dynamodb.update-item-gsi-key-move-recharges-an-all-projected-lsi, dynamodb.update-item-gsi-partition-key-value-over-2048-bytes-rejected, dynamodb.update-table-vector-index-search-schema-range-type-rejected, dynamodb.update-table-vector-index-zero-dimensions-rejected.

=== Cause 2 of 8: the first write to a freshly created low-capacity table is refused as throttled ===
AWS: a provisioned table accumulates burst capacity, so a single write that costs many more WCUs than the table's steady rate (a ~372 KB item on a 1-WCU table) is accepted when the table has been idle, and ProvisionedThroughputExceededException is returned only once that burst is spent. The modeled error (Smithy: ProvisionedThroughputExceededException on PutItem/UpdateItem/ExecuteTransaction/BatchGetItem) carries 'The level of configured provisioned throughput for the table was exceeded. Consider increasing your provisioning level with the UpdateTable API.'
Emulator: the very first UpdateItem/ExecuteTransaction against a fresh 1-WCU table is refused HTTP 400 ProvisionedThroughputExceededException with that message plus ThrottlingReasons [{reason: TableWriteProvisionedThroughputExceeded, resource: <table ARN>}], so the billed size is never returned; a setup PutItem in a third check is throttled on every one of the SDK's retries ('reached max retries: 3').
Why: a client cannot write a large item to a newly created provisioned table at all, and any workload that relies on burst capacity sees refusals AWS never sends; the retry budget is exhausted on a request that should have succeeded on the first attempt.
Fix: the token-bucket/burst accounting in the DynamoDB throughput-metering state consulted by the write handlers (PutItem, UpdateItem, ExecuteTransaction) — a fresh table must start with its burst allowance available.
Traces: dynamodb.execute-transaction-on-large-item-throttled-at-one-wcu-rejected, dynamodb.update-item-increment-on-large-item-throttled-at-one-wcu-rejected, dynamodb.batch-get-item-with-no-read-capacity-for-any-key-rejected.

=== Cause 3 of 8: the 65535-byte attribute-name limit and the empty-attribute-name rule are not enforced ===
AWS: an attribute name — including a key inside an M attribute, a PartiQL parameter map key, a legacy ScanFilter map key and a legacy AttributeUpdates name — may be at most 65535 bytes and may not be empty. A name of 65536 bytes is refused with ValidationException 'Attribute name is too large, must be less than 65536 bytes' and an empty one with ValidationException 'Empty attribute name'; on the item-write paths (PutItem, UpdateItem/AttributeUpdates) AWS prefixes the same text with '1 validation error detected: '. Both messages are fixed text with no variable part. Nothing is written.
Emulator: every one of those requests is accepted with HTTP 200 — PutItem of an item whose nested map key is 65536 bytes (ASCII or two-byte UTF-8) stores the item, UpdateItem with a 65536-byte AttributeUpdates name stores the attribute, a PartiQL INSERT through ExecuteStatement/ExecuteTransaction with such a parameter map key succeeds (ExecuteTransaction answers {'Responses': []}), and a Scan whose legacy ScanFilter carries such a map key answers [] instead of refusing. The empty-name variants are accepted too.
Why: a client gets items into its table that real DynamoDB would never have accepted; the data later fails to export/import or round-trip through the real service, and the negative-path contract (nothing written on refusal) is inverted.
Fix: shared attribute-name validation in the DynamoDB item/expression validation layer, applied by the PutItem, UpdateItem (AttributeUpdates), Scan (ScanFilter), ExecuteStatement and ExecuteTransaction handlers.
Traces: dynamodb.put-item-nested-map-key-byte-limit-rejected, dynamodb.update-item-attribute-updates-name-length-rejected, dynamodb.scan-filter-map-key-over-65535-characters-rejected, dynamodb.execute-statement-parameter-map-key-length-bounds-rejected, dynamodb.execute-transaction-parameter-map-key-over-65535-chars-rejected.

=== Cause 4 of 8: per-element overhead of lists and maps is over-counted, inflating capacity and tripping the 400 KB item limit ===
AWS: item size counts each list element / map entry with a small fixed overhead on top of the stored value (documented under CapacityUnitCalculations). A PutItem of a 1500-element list of 2-byte strings bills exactly 5.0 CapacityUnits, and a 130,000-element one is ACCEPTED and bills exactly 381.0 CapacityUnits; only at 150,000 elements does the item cross 400 KB and get ValidationException 'Item size has exceeded the maximum allowed size' (fixed text, no variable part).
Emulator: the same 1500-element PutItem bills 6.0 CapacityUnits, and the 130,000-element PutItem is refused HTTP 400 ValidationException 'Item size has exceeded the maximum allowed size'. Both are consistent with roughly one extra byte charged per list element.
Why: consumed-capacity figures a client asserts on or meters against are wrong, and writes that AWS accepts are refused outright, so list-heavy items cannot be stored at all.
Fix: the item-size/capacity sizing function in the DynamoDB item-size accounting used by both ReturnConsumedCapacity and the 400 KB limit check.
Traces: dynamodb.write-capacity-counts-list-and-map-element-overhead, dynamodb.item-size-limit-counts-list-element-overhead.

=== Cause 5 of 8: UpdateItem's 400 KB accounting under-charges an arithmetic SET clause's request shape ===
AWS: UpdateItem charges each clause's own request shape against the 400 KB item limit, so the accepted-size boundary of an arithmetic SET (SET a = a + :v) sits a fixed number of bytes below the boundary of a plain SET; the check measures that shortfall as 71 bytes, identical in us-west-2 and us-east-1. Crossing it gives ValidationException with the over-limit message.
Emulator: the measured shortfall for the arithmetic family is 59 bytes instead of 71, i.e. 12 bytes of the clause's request shape are not charged (the other clause families converge).
Why: a client sizing updates against the documented limit gets a different accept/refuse boundary than on AWS, so an update that AWS refuses lands here (and vice versa for callers that pad).
Fix: the per-clause request-shape byte accounting in the UpdateItem size validation.
Traces: dynamodb.update-item-request-shape-byte-charges-by-clause-kind.

=== Cause 6 of 8: the vector index's 20-projected-attribute limit is not enforced ===
AWS: a vector index's INCLUDE projection admits at most 20 projected attributes counting the vector attribute itself, so 20 NonKeyAttributes is one too many and is refused with ValidationException 'One or more parameter values were invalid: Number of projected attributes for a vector index exceeds limit of 20, number of projected attributes:21' — fixed text apart from the trailing count, which is derived from the request. No table and no index is created; 19 names are accepted.
Emulator: CreateTable with 20 NonKeyAttributes answers HTTP 200 and reports the table CREATING with the 20-name INCLUDE vector index; the same 20-name Create through UpdateTable.VectorIndexUpdates is likewise accepted (HTTP 200, TableStatus UPDATING, index CREATING/Backfilling). The modeled list-length bounds (empty, 21 names) are refused correctly, so only the projected-attribute rule is missing.
Why: a client builds a vector index AWS would have rejected, then sees different behavior on the real service, and the refused-create invariant (no index left behind) cannot be tested at all.
Fix: vector-index projection validation shared by the CreateTable and UpdateTable handlers.
Traces: dynamodb.create-table-vector-index-twenty-include-names-rejected, dynamodb.update-table-vector-index-include-attribute-count-out-of-bounds-rejected.

=== Cause 7 of 8: TransactGetItems returns an empty Item map where AWS omits Item ===
AWS: a Get whose ProjectionExpression matches no attribute of an existing item still succeeds, and that slot of Responses carries NO Item member at all (Smithy: ItemResponse.Item is optional).
Emulator: the slot comes back as {'Item': {}} — Item present and empty.
Why: the idiomatic client test ('Item' in response) reports the item as found with no attributes instead of as unprojected, so callers mis-read a projection that matched nothing as an existing-but-empty item.
Fix: the TransactGetItems response serializer — omit Item when the projection selects nothing.
Traces: dynamodb.transact-get-items-top-level-vs-cancellation-error-class.

=== Cause 8 of 8: BatchExecuteStatement's per-slot error for an overlapping range-key condition carries the wrong message ===
AWS: a SELECT whose WHERE clause ORs a non-key equality beside a sort-key branch is reported per slot as Error.Code 'ValidationError' with Error.Message 'Overlapping conditions with range keys are not supported in where clause' (fixed text, no variable part), while the sibling statement in the same call still returns its item.
Emulator: the per-slot error message is 'Select statements within BatchExecuteStatement must specify the primary key in the where clause.' — a different diagnosis for a statement that does specify the primary key.
Why: a client branching on the per-slot message (or surfacing it to users) is told its statement omitted the key, which sends the fix in the wrong direction.
Fix: the PartiQL WHERE-clause validation behind the BatchExecuteStatement handler's per-statement error mapping.
Traces: dynamodb.batch-execute-statement-or-sort-key-overlap-rejected-per-slot.

## Evidence
Cause 1: expected DescribeTable to reach TableStatus ACTIVE with IndexStatus ACTIVE; got 'AssertionError: table sim2real-behav-ddbbw-a-e24c602e4f2f did not reach ACTIVE before the deadline' (and 5 siblings), plus 'botocore.errorfactory.ResourceInUseException: ... (ResourceInUseException) when calling the UpdateTable operation: Attempt to change a resource which is still in use: Index creation is in resource allocation phase. Retry deletion during backfilling phase or when the index is active. Table: sim2real-behav-vssr-5f018fa7c14c Index: filtered-ix'.
Cause 2: expected the first ~372 KB write on a fresh 1-WCU table to be served from burst capacity; got HTTP 400 {'Code': 'ProvisionedThroughputExceededException', 'Message': 'The level of configured provisioned throughput for the table was exceeded. Consider increasing your provisioning level with the UpdateTable API.', 'ThrottlingReasons': [{'reason': 'TableWriteProvisionedThroughputExceeded', ...}]}; and 'ProvisionedThroughputExceededException ... when calling the PutItem operation (reached max retries: 3)'.
Cause 3: expected ('ValidationException', '1 validation error detected: Attribute name is too large, must be less than 65536 bytes') / ('ValidationException', 'Attribute name is too large, must be less than 65536 bytes') / ('ValidationException', 'Empty attribute name'); got HTTP 200 — 'the write was expected to be refused but succeeded: {...HTTPStatusCode: 200...}', 'UpdateItem was accepted where a refusal was expected: {...200...}', 'the statement was accepted but must be refused; it returned [Items, ResponseMetadata]', "ExecuteTransaction was expected to be refused but returned {'Responses': [], ...200...}", 'expected the request to be refused, but it answered []'.
Cause 4: expected PutItem of a 1500-element list to bill 5.0 CapacityUnits, got 6.0; expected a 130,000-element list PutItem to be accepted and bill 381.0, got '(ValidationException) when calling the PutItem operation: Item size has exceeded the maximum allowed size'.
Cause 5: 'arithmetic: measured 59 byte(s) of request-shape charge relative to a plain SET, expected 71'.
Cause 6: expected ('ValidationException', 'One or more parameter values were invalid: Number of projected attributes for a vector index exceeds limit of 20, number of projected attributes:21'); got 'the call was accepted where a refusal was expected: {TableDescription: {... VectorIndexes: [{IndexName: wide-ix, Projection: {ProjectionType: INCLUDE, NonKeyAttributes: [col00..col19]}, ...}]}}' for CreateTable and the same acceptance (TableStatus UPDATING, include-ix CREATING/Backfilling) for UpdateTable.
Cause 7: "a projection matching nothing must omit Item entirely, got {'Item': {}}".
Cause 8: expected Error.Message 'Overlapping conditions with range keys are not supported in where clause'; got 'Select statements within BatchExecuteStatement must specify the primary key in the where clause.'

## Steps to Reproduce
Boot the emulator and replay the dynamodb behavioral checks listed in trace_ids. Per cause:
1. CreateTable with a GSI (or an LSI), then poll DescribeTable for TableStatus ACTIVE with every IndexStatus ACTIVE; then UpdateTable with VectorIndexUpdates=[{Create: ...}] and call UpdateTable again on that index.
2. CreateTable with ProvisionedThroughput 1 RCU/1 WCU, wait for ACTIVE, then issue one UpdateItem (or ExecuteTransaction) that writes a ~372 KB item.
3. PutItem with Item={'pk':{'S':'x'},'doc':{'M':{'m'*65536:{'S':'x'}}}}; UpdateItem with AttributeUpdates={'a'*65536: {'Action':'PUT','Value':{'S':'no'}}}; ExecuteStatement/ExecuteTransaction INSERT with a map parameter key of 65536 characters; Scan with ScanFilter EQ on a map carrying a 65536-character key; repeat each with an empty name.
4. PutItem Item={'pk':{'S':'l1500'},'data':{'L':[{'S':'aa'}]*1500}} with ReturnConsumedCapacity=TOTAL; then PutItem a 130,000-element list of the same elements.
5. Bisect the largest accepted operand size for UpdateExpression 'SET a = a + :v' and for a plain 'SET v = :v' on the same table and compare the two boundaries.
6. CreateTable with VectorIndexes=[{Projection:{ProjectionType:'INCLUDE', NonKeyAttributes:[20 names]}, ...}]; and UpdateTable with VectorIndexUpdates=[{Create: {... NonKeyAttributes: [20 names]}}].
7. TransactGetItems with one Get on an existing item and ProjectionExpression naming an attribute the item does not have; inspect Responses[0] for the Item member.
8. BatchExecuteStatement with Statements=[SELECT * FROM "t" WHERE pk='p' AND hue='red' OR pk='p' AND sk='2', SELECT * FROM "t" WHERE pk='p' AND sk='2'] and read Responses[0].Error.Message.
