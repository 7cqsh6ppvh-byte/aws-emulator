Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: dynamodb.batch-request-shape-defects-rejected dynamodb.batch-write-item-one-table-keyed-by-name-and-arn-over-25-rejected dynamodb.import-table-conflict-rejected dynamodb.update-delete-from-binary-scalar-attribute-rejected dynamodb.update-item-delete-action-subtracts-members-from-binary-set dynamodb.update-item-list-index-set-target-charge-below-plain-set
Issue-Shape-Id: com.amazonaws.dynamodb#DynamoDB_20120810
Issue-Key: dynamodb.batch-request-shape-defects-rejected|run#6|AssertionError|assert (code, msg) == ("ValidationException", want), (
Issue-Key: dynamodb|BatchWriteItem|ValidationException
Issue-Key: dynamodb.import-table-conflict-rejected|run#18|AssertionError|raise AssertionError(
Issue-Key: dynamodb.update-delete-from-binary-scalar-attribute-rejected|run#12|AssertionError|assert got == ("ValidationException", _SCALAR_OPERAND), (
Issue-Key: dynamodb.update-item-delete-action-subtracts-members-from-binary-set|run#15|AssertionError|assert got == want, f'DELETE with a scalar binary operand answered {got!r}, expected {want!r}'
Issue-Key: dynamodb.update-item-list-index-set-target-charge-below-plain-set|run#9|AssertionError|assert plain_lo - idx_lo == _DELTA_FROM_PLAIN_SET, (
Issue-Commit: a956235875f634adf1b66155e3c213eb49ed12f9

# dynamodb: 5 net-new causes — BatchWriteItem's empty-RequestItems refusal uses the generic constraint sentence, a table keyed by both name and ARN is over-rejected, a conflicting ImportTable is accepted, the DELETE operand-type token is upper-cased, and the list-index SET size ceiling is one byte off

> _Note: this issue was identified against the code base at commit `a956235875f634adf1b66155e3c213eb49ed12f9`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
BatchWriteItem

## Description
FIVE net-new root causes, all in the dynamodb service. ALL FIVE must be closed before this issue is submitted. None of the six grounding checks is reported owned by an open issue or blocked by an unimplemented scaffold stub.

=== Cause 1 of 5: BatchWriteItem with an empty RequestItems map is refused with the generic Smithy constraint sentence instead of DynamoDB's own required-parameter sentence ===
Failing check: dynamodb.batch-request-shape-defects-rejected (1 check).
AWS: Smithy (dynamodb, awsJson1_0) BatchWriteItem.RequestItems is required with @length min 1 max 25, and the refusal class is ValidationException at HTTP 400. The message is recorded behavior only, and for BatchWriteItem AWS does NOT use the generic aggregated-constraint sentence: it answers ValidationException with the fixed text `The requestItems parameter is required for BatchWriteItem` — a constant with no variable part. BatchGetItem, by contrast, answers the generic form `1 validation error detected: Value at 'RequestItems' failed to satisfy constraint: Member must have length greater than or equal to 1` with the member path capitalised as `RequestItems` (fixed text, with the member path and the bound as its template slots). The same replay shows the BatchGetItem half of this check passing, so the divergence is BatchWriteItem's alone.
Emulator: BatchWriteItem(RequestItems={}) answers ValidationException with `1 validation error detected: Value at 'requestItems' failed to satisfy constraint: Member must have length greater than or equal to 1` — the generic sentence, and with a lower-cased `requestItems` member path that matches neither AWS form.
Why: a client that branches on the refusal text (or a test asserting it) treats an empty batch as a generic constraint violation on a member named `requestItems`, a path AWS never emits; error-message assertions and log-based triage on this refusal all break.
Fix: BatchWriteItem's input validation in the dynamodb handler — the empty/absent RequestItems case must emit DynamoDB's bespoke sentence rather than falling through to the shared @length-constraint message builder, and the shared builder must render the member path with the model's casing.

=== Cause 2 of 5: BatchWriteItem refuses a request that keys one table by both its name and its ARN, where AWS accepts it and applies exactly one entry ===
Failing check: dynamodb.batch-write-item-one-table-keyed-by-name-and-arn-over-25-rejected (1 check).
AWS: recorded behavior only (Smithy models RequestItems as a map keyed by TableArn with @length max 25, so both key forms are legal map keys). When one table appears under both its name and its ARN, the request is ACCEPTED: exactly one of the two entries is applied in full, UnprocessedItems is {}, and ConsumedCapacity carries a single entry under the applied entry's key form charging only its writes. Both entries still count toward the 25-request cap, so 12 under the name plus 13 under the ARN is accepted while 13 plus 13 is refused ValidationException with the fixed text `Too many items requested for the BatchWriteItem call` (a constant, no variable part), writing nothing.
Emulator: the 25-request call is refused outright with ValidationException `Each table name or ARN can be used only once per request`, so the check errors on an unexpected ClientError before any cap behaviour is reached. The emulator treats the two key forms as a duplicate-key error rather than as two entries that resolve to one table.
Why: a client that addresses a table by ARN in one entry and by name in another (common when request items are assembled from heterogeneous sources) has its whole batch refused where AWS would write it, and it never learns which entry would have won; the write is silently lost behind a 400.
Fix: BatchWriteItem's RequestItems key resolution in the dynamodb handler — name and ARN forms must both resolve to the same table without raising, one entry must be applied in full, ConsumedCapacity must be reported under the applied entry's key form, and the 25-request cap must be counted across all entries with the `Too many items requested for the BatchWriteItem call` refusal.

=== Cause 3 of 5: ImportTable naming an already-existing destination table is accepted and starts a second import, instead of being refused ResourceInUseException ===
Failing check: dynamodb.import-table-conflict-rejected (1 check).
AWS: Smithy ImportTable declares ResourceInUseException (client, HTTP 400) and ImportConflictException among its errors; TableCreationParameters.TableName is required. Once an in-progress import's destination table exists, a second ImportTable naming that table fails SYNCHRONOUSLY with ResourceInUseException whose message is `Table already exists: <TableName>` — fixed text `Table already exists: ` plus the TableCreationParameters.TableName from the request. ListImports for that table ARN then still reports only the FIRST import, which stays IN_PROGRESS or COMPLETED.
Emulator: the second ImportTable is ACCEPTED with HTTP 200 and an ImportTableDescription carrying a second, distinct ImportArn with ImportStatus IN_PROGRESS against the same TableArn. No refusal is emitted.
Why: a client relying on AWS's behavior uses the conflict refusal as its idempotency guard — a retried or concurrent import is supposed to be rejected, not duplicated. Here two imports race into one existing table, so items can be written twice, ErrorCount/ImportedItemCount become meaningless, and ListImports reports an import history AWS would never produce.
Fix: the ImportTable control-plane handler — before starting an import it must look up the destination table named by TableCreationParameters.TableName and refuse with ResourceInUseException `Table already exists: <TableName>` when it exists, registering no new import.

=== Cause 4 of 5: the UpdateItem DELETE-operand validation message upper-cases the operand-type token (`BINARY`) where AWS names the attribute type (`Binary`) ===
Failing checks: dynamodb.update-delete-from-binary-scalar-attribute-rejected, dynamodb.update-item-delete-action-subtracts-members-from-binary-set (2 checks).
AWS: recorded behavior only (the message text is not modelled; UpdateItem's refusal class is ValidationException at HTTP 400). A DELETE action whose operand is a Binary SCALAR rather than a set is refused ValidationException with `1 validation error detected: Invalid UpdateExpression: Incorrect operand type for operator or function; operator: DELETE, operand type: Binary, typeSet: ALLOWED_FOR_DELETE_OPERAND`. Fixed text: `1 validation error detected: Invalid UpdateExpression: Incorrect operand type for operator or function; operator: `, `, operand type: `, `, typeSet: `. Variable parts: the operator from the expression (DELETE), the operand's DynamoDB attribute type spelled as the type name — `Binary`, `String`, `Number`, mixed case, exactly as the data model spells it — and the allowed type-set name. Both failing checks assert this same sentence, one on the refusal path and one as the negative half of a DELETE-from-binary-set check.
Emulator: the status and the error code are right, but the operand-type slot is rendered as the upper-cased wire tag: `... operator: DELETE, operand type: BINARY, typeSet: ALLOWED_FOR_DELETE_OPERAND`. Every other word matches, so the only divergence is the casing of that one template slot.
Why: the operand type is the one part of this message that tells a client WHICH value it mis-typed; a client (or a test, or a log-matching rule) comparing against AWS's text sees a message AWS never emits, and any code that maps the token back to an attribute type gets an unknown token.
Fix: the UpdateExpression operand-type validator's message rendering in the UpdateItem handler — it must render the operand type with the attribute-type spelling used in the data model (Binary/String/Number/…), not the upper-cased internal tag, for every operator that reports an operand type.

=== Cause 5 of 5: the item-size ceiling for a list-index SET target sits 4 bytes below the plain-SET ceiling where AWS puts it 5 bytes below ===
Failing check: dynamodb.update-item-list-index-set-target-charge-below-plain-set (1 check).
AWS: recorded behavior only, against the documented 400 KB item-size quota (ServiceQuotas, limits-items). On the same pre-existing item holding a one-element list `d`, the largest string value an UpdateItem `SET d[0] = :v` accepts is exactly FIVE bytes below the largest value a plain `SET v = :v` accepts; one byte past either boundary is refused ValidationException `Item size to update has exceeded the maximum allowed size`. The requirement is that fixed 5-byte differential between the two boundaries — the absolute boundaries themselves are a function of the seeded item and are not the requirement.
Emulator: the differential is FOUR bytes — the list-index boundary sits only 4 bytes below the plain-SET boundary (measured by bisection in the same run, e.g. 409573 vs 409577). The emulator under-charges a list-element SET target by one byte relative to a whole-attribute SET.
Why: a client sizing writes against the item-size quota accepts an UpdateItem one byte over what AWS allows and is refused in production by a 400 it did not model; conversely capacity/size pre-flight computed from the emulator is systematically off for every list-element update.
Fix: UpdateItem's item-size accounting for an update whose target is a list index — the per-element overhead charged for `SET <attr>[<i>] = :v` must match the whole-attribute SET accounting plus AWS's element overhead, so the two ceilings differ by exactly 5 bytes.

Traces: the six check ids listed per cause above; all are listed in trace_ids.

Related open issues, none of which carries any of these six replay keys (the suite reports none of these checks owned, so none of them covers these causes; naming them only so a fixer can keep the message work together): 20261129T190000Z-dynamodb-a-table-with-a-gsi-does-not-settle-inside-the-suites-wait-and-one-batchwriteitem-shape.md (a different BatchWriteItem shape), 20261129T110836Z-dynamodb-8-net-new-causes-in-validationexception-wording.md and 20261129T071641Z-dynamodb-refusal-messages-diverge-missing-detail-clauses-wrong.md (other ValidationException wording defects), 20261127T132819Z-dynamodb-logs-s3-importtable-publishes-nothing-to-the.md (ImportTable logging, not the conflict refusal).

## Evidence
From one replay of simparity-behavioral-aws-v1 against the emulator built from this checkout: 2264/2506 passed (90.3%), 230 mismatched, 12 errored, 0 skipped, bootstrap_signal false. dynamodb answers: 1555/1609 of its checks pass, so these are fidelity defects, not a service that is down.

CAUSE 1 — [mismatch] dynamodb.batch-request-shape-defects-rejected
  check_dynamodb_batch_request_shape_defects_rejected.py:106
    assert (code, msg) == ("ValidationException", want)
  AssertionError: BatchWriteItem with an empty RequestItems map gave 'ValidationException': "1 validation error detected: Value at 'requestItems' failed to satisfy constraint: Member must have length greater than or equal to 1"
  Expected (AWS): ValidationException, message 'The requestItems parameter is required for BatchWriteItem'.
  Actual (emulator): ValidationException, message "1 validation error detected: Value at 'requestItems' failed to satisfy constraint: Member must have length greater than or equal to 1".
  The BatchGetItem leg of the same loop, which DOES expect the generic sentence with the member path 'RequestItems', passed — so the generic builder is being applied to the one operation AWS exempts, and with the wrong member-path casing.

CAUSE 2 — [error] dynamodb.batch-write-item-one-table-keyed-by-name-and-arn-over-25-rejected
  botocore.exceptions.ClientError: An error occurred (ValidationException) when calling the BatchWriteItem operation: Each table name or ARN can be used only once per request
  Raised on the FIRST call: RequestItems={<name>: [12 PutRequests], <table ARN>: [13 PutRequests]}, ReturnConsumedCapacity='TOTAL'.
  Expected (AWS): HTTP 200, UnprocessedItems {}, the table holding exactly one entry's keys (either the 12 name-keyed or the 13 ARN-keyed ones, never a mix), ConsumedCapacity == [{TableName: <the applied entry's key form>, CapacityUnits: <count of applied puts>}]; then 13+13 = 26 requests refused ValidationException 'Too many items requested for the BatchWriteItem call' with the table unchanged.
  Actual (emulator): HTTP 400 ValidationException 'Each table name or ARN can be used only once per request' on the 25-request call; the cap behaviour is never reached.

CAUSE 3 — [mismatch] dynamodb.import-table-conflict-rejected
  check_dynamodb_import_table_conflict_rejected.py:89
  AssertionError: expected the conflicting second ImportTable to raise ResourceInUseException, but it was accepted: {'ImportArn': '<arn>/import/<id>', 'ImportStatus': 'IN_PROGRESS', 'TableArn': 'arn:aws:dynamodb:<region>:<account>:table/<dest-table>', 'ClientToken': '<uuid>', 'S3BucketSource': {...}, 'InputFormat': 'DYNAMODB_JSON', 'TableCreationParameters': {'TableName': '<dest-table>', ...}, 'ProcessedItemCount': 0, 'ImportedItemCount': 0}
  Sequence: ImportTable #1 accepted IN_PROGRESS -> wait for the destination table to exist -> ImportTable #2 with the SAME TableCreationParameters.
  Expected (AWS): #2 refused HTTP 400 ResourceInUseException, message 'Table already exists: <dest-table>'; ListImports(TableArn=<dest>) returns only import #1.
  Actual (emulator): #2 accepted HTTP 200 with a second distinct ImportArn, ImportStatus IN_PROGRESS, against the same TableArn. The ARNs, bucket names, tokens and timestamps above are per-run values; the acceptance is the defect.

CAUSE 4 — two [mismatch] checks, identical single-token divergence
  dynamodb.update-delete-from-binary-scalar-attribute-rejected (check_...py:94)
    AssertionError: DELETE with a Binary scalar operand on a stored binary set gave ('ValidationException', '1 validation error detected: Invalid UpdateExpression: Incorrect operand type for operator or function; operator: DELETE, operand type: BINARY, typeSet: ALLOWED_FOR_DELETE_OPERAND')
    Expected message constant in the check: '... operator: DELETE, operand type: Binary, typeSet: ALLOWED_FOR_DELETE_OPERAND'
  dynamodb.update-item-delete-action-subtracts-members-from-binary-set (check_...py:82)
    AssertionError: DELETE with a scalar binary operand answered ('ValidationException', '... operand type: BINARY ...'), expected ('ValidationException', '... operand type: Binary ...')
  Expected (AWS): ValidationException '1 validation error detected: Invalid UpdateExpression: Incorrect operand type for operator or function; operator: DELETE, operand type: Binary, typeSet: ALLOWED_FOR_DELETE_OPERAND'.
  Actual (emulator): the same sentence with 'BINARY' in the operand-type slot. Status 400 and code ValidationException are correct.

CAUSE 5 — [mismatch] dynamodb.update-item-list-index-set-target-charge-below-plain-set
  check_dynamodb_update_item_list_index_set_target_charge_below_plain_set.py:85
    assert plain_lo - idx_lo == _DELTA_FROM_PLAIN_SET  (_DELTA_FROM_PLAIN_SET = 5)
  AssertionError: list-index SET ceiling 409573 was 4 byte(s) below the plain SET ceiling 409577, expected 5
  Both boundaries are found by bisection in the same run on the same seeded item {pk, d: {L: [{S: 'z'}]}}; one byte past either is refused ValidationException 'Item size to update has exceeded the maximum allowed size'. The two absolute numbers are measurements of this run; the required invariant is the 5-byte differential between 'SET v = :v' and 'SET d[0] = :v', and the emulator yields 4.

## Steps to Reproduce
Boot the emulator from this checkout and point a dynamodb client at it.

Cause 1: create an on-demand table keyed pk(S)+sk(N); call BatchWriteItem(RequestItems={}).
  Expected: 400 ValidationException 'The requestItems parameter is required for BatchWriteItem'.
  Observed: 400 ValidationException "1 validation error detected: Value at 'requestItems' failed to satisfy constraint: Member must have length greater than or equal to 1".
  Contrast: BatchGetItem(RequestItems={}) must answer "1 validation error detected: Value at 'RequestItems' failed to satisfy constraint: Member must have length greater than or equal to 1" (capital R) — it already does.

Cause 2: CreateTable(name=<T>, pk(S) HASH, PAY_PER_REQUEST), wait ACTIVE, read TableArn from the CreateTable response. Then BatchWriteItem(RequestItems={<T>: [12 PutRequests], <TableArn>: [13 PutRequests]}, ReturnConsumedCapacity='TOTAL').
  Expected: 200, UnprocessedItems {}, a consistent Scan returning exactly one entry's 12 or 13 keys, ConsumedCapacity one entry keyed by the applied form.
  Observed: 400 ValidationException 'Each table name or ARN can be used only once per request'.
  Then BatchWriteItem with 13 under <T> and 13 under <TableArn>: expected 400 ValidationException 'Too many items requested for the BatchWriteItem call' with the table unchanged.

Cause 3: create a bucket, put one DYNAMODB_JSON object under 'import-data/'. Call ImportTable(S3BucketSource={S3Bucket:<b>,S3KeyPrefix:'import-data/'}, InputFormat='DYNAMODB_JSON', TableCreationParameters={TableName:<D>, KeySchema:[pk HASH], AttributeDefinitions:[pk S], BillingMode:'PAY_PER_REQUEST'}) — accepted IN_PROGRESS. Poll DescribeTable(<D>) until the table exists, then repeat the SAME ImportTable call.
  Expected: 400 ResourceInUseException 'Table already exists: <D>'; ListImports(TableArn=<D> arn) lists only the first ImportArn.
  Observed: 200 with a second ImportArn IN_PROGRESS on the same TableArn.

Cause 4: on a table keyed pk(S), PutItem {pk:'x', bs:{BS:[<b64 a>,<b64 b>]}}. Call UpdateItem(Key={pk:'x'}, UpdateExpression='DELETE bs :v', ExpressionAttributeValues={':v':{'B': <raw bytes>}}).
  Expected: 400 ValidationException '1 validation error detected: Invalid UpdateExpression: Incorrect operand type for operator or function; operator: DELETE, operand type: Binary, typeSet: ALLOWED_FOR_DELETE_OPERAND'.
  Observed: the same sentence with 'operand type: BINARY'.

Cause 5: on a table keyed pk(S), for each candidate n seed {pk:<new>, d:{L:[{S:'z'}]}} and bisect the largest n accepted by (a) UpdateExpression='SET v = :v' and (b) UpdateExpression='SET d[0] = :v' with :v={'S':'x'*n}, treating ValidationException 'Item size to update has exceeded the maximum allowed size' as the refusal.
  Expected: (a) - (b) == 5.
  Observed: (a) - (b) == 4.

Finally re-replay the six check ids in trace_ids and confirm all pass.
