Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: dynamodb.batchwriteitem-request-over-16mib-rejected-413-before-auth dynamodb.gsi-creating-blocks-other-index-but-accepts-self-delete dynamodb.import-target-in-use dynamodb.update-delete-from-binary-scalar-attribute-rejected dynamodb.update-item-delete-action-subtracts-members-from-binary-set
Issue-Shape-Id: com.amazonaws.dynamodb#DynamoDB_20120810
Issue-Key: dynamodb.batchwriteitem-request-over-16mib-rejected-413-before-auth|run#27|AssertionError|assert reason == "Request Entity Too Large", (
Issue-Key: dynamodb.gsi-creating-blocks-other-index-but-accepts-self-delete|_error#13|AssertionError|raise AssertionError(f"{what}: the call was ACCEPTED; real AWS rejects it: {result!r}")
Issue-Key: dynamodb|ImportTable|ResourceInUseException
Issue-Key: dynamodb.update-delete-from-binary-scalar-attribute-rejected|run#12|AssertionError|assert got == ("ValidationException", _SCALAR_OPERAND), (
Issue-Key: dynamodb.update-item-delete-action-subtracts-members-from-binary-set|run#15|AssertionError|assert got == want, f'DELETE with a scalar binary operand answered {got!r}, expected {want!r}'
Issue-Commit: c40a4c08d281528f5647c12fa3f7e5ef1aae1a1f

# dynamodb: 4 net-new causes — 413 reason phrase, concurrent online-index UpdateTable accepted, ImportTable race refused synchronously, and uppercased operand type in UpdateExpression ValidationException

> _Note: this issue was identified against the code base at commit `c40a4c08d281528f5647c12fa3f7e5ef1aae1a1f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
BatchWriteItem, UpdateTable, ImportTable, UpdateItem

## Description
Four independent, net-new root causes in the DynamoDB emulator, each grounded in failing behavioral checks. None is marked ALREADY FILED or OWNED in the replay report.

=== Cause 1 of 4: the over-16MiB HTTP 413 carries the wrong reason phrase ===
AWS: a raw POST to the DynamoDB endpoint (content-type application/x-amz-json-1.0, x-amz-target DynamoDB_20120810.BatchWriteItem) whose body is one byte over 16 MiB (16777216) is refused by the front end BEFORE authentication with HTTP 413 whose reason phrase is the literal fixed text 'Request Entity Too Large', an empty body, Content-Length: 0, Connection: close and NO Content-Type. The Smithy model says nothing about this gate (BatchWriteItem models no 413 error; the 16 MiB cap is an HTTP front-end limit), so: recorded behavior only — the recording shows status 413 with reason phrase 'Request Entity Too Large'. The same body at 1 KiB passes the gate and is judged on authentication (400 com.amazon.coral.service#MissingAuthenticationTokenException / 'Request is missing Authentication Token') or, when signed, on validation (400 com.amazon.coral.validate#ValidationException / 'The requestItems parameter is required for BatchWriteItem') — both of those legs pass against the emulator, so only the reason phrase diverges.
Emulator: returns the correct 413 status but writes the reason phrase 'Payload Too Large' (the modern RFC 7231 name) instead of 'Request Entity Too Large'. The phrase is fixed text, not a per-run value.
Why: a client or proxy that classifies the refusal by the status line's reason phrase (urllib3/http.client expose it as resp.reason; many SDK wrappers and gateways log or branch on it) sees a phrase real AWS never sends, so a size-gate refusal is reported under a name the caller's handling does not match.
Fix: the HTTP front-end body-size gate's response writer — the component that emits the pre-auth 413 must emit the literal status line reason phrase AWS uses, not the framework default.
Traces: dynamodb.batchwriteitem-request-over-16mib-rejected-413-before-auth

=== Cause 2 of 4: UpdateTable accepts a second online index operation while a GSI is still building ===
AWS: while one global secondary index is still CREATING/backfilling, an UpdateTable that creates a DIFFERENT global secondary index is refused with LimitExceededException (Smithy: UpdateTable errors include LimitExceededException, client error, HTTP 400; its doc is 'Too many operations for a given subscriber' and notes concurrency caps on index-bearing table operations). The message is entirely fixed text with no variable parts: 'Subscriber limit exceeded: Only 1 online index can be created or deleted simultaneously per table'. A refused add leaves the index set unchanged. By contrast an UpdateTable that DELETES the very index still being built IS accepted and reports that index with IndexStatus DELETING, after which the index disappears and the attribute definition only it needed is dropped.
Emulator: the second UpdateTable is ACCEPTED. It answers 200 with a TableDescription whose TableStatus is UPDATING and whose GlobalSecondaryIndexes now carry BOTH indexes — the first already flipped to ACTIVE and the newly requested one with IndexStatus CREATING and Backfilling true — so two online index operations coexist and the index set changed on a call AWS refuses.
Why: a client that relies on DynamoDB serialising online index builds (retrying on LimitExceededException, or treating acceptance as proof the previous build finished) gets no refusal, builds a second index concurrently, and its backoff/queueing logic is never exercised; code that infers 'the earlier index is done' from a successful UpdateTable draws the wrong conclusion.
Fix: the UpdateTable handler's GlobalSecondaryIndexUpdates validation / table-and-index state guard — it must reject a create or delete of a different index while any index is in CREATING/UPDATING/DELETING, while still allowing the self-delete of the index being built.
Traces: dynamodb.gsi-creating-blocks-other-index-but-accepts-self-delete

=== Cause 3 of 4: two ImportTable calls for the same new table name are refused synchronously instead of racing ===
AWS: ImportTable is asynchronous. Two ImportTable calls naming the same, not-yet-existing TableName in TableCreationParameters are BOTH accepted, each returning an ImportTableDescription with its own ImportArn and ImportStatus IN_PROGRESS (Smithy: ImportTableOutput.ImportTableDescription required; ImportStatus enum = IN_PROGRESS|COMPLETED|CANCELLING|CANCELLED|FAILED; ImportTableDescription carries FailureCode/FailureMessage, documented as 'The error code corresponding to the failure that the import job ran into during execution'). Exactly one of the two later settles to ImportStatus FAILED with FailureCode equal to the bare string 'TableAlreadyExists' (not an '...Exception' name), while the other completes and leaves one live table. ImportTable does model ResourceInUseException, but the race over a table name that does not exist yet is resolved asynchronously on the losing JOB, not by refusing the second request.
Emulator: the second ImportTable call is refused synchronously with ResourceInUseException, message 'Table already exists: <TableName>' — fixed text 'Table already exists: ' followed by the TableName taken from the request. No second import job is created, so there is no job to settle to FAILED and no FailureCode to read.
Why: a client that submits competing imports (retry, parallel pipeline, idempotent re-drive) expects an ImportArn back and expects to learn the outcome from DescribeImport's ImportStatus/FailureCode. Against the emulator the call raises instead, so the caller's import-job bookkeeping never gets an ARN, and code that distinguishes 'request rejected' from 'job failed with TableAlreadyExists' takes the wrong branch.
Fix: the ImportTable handler and import-job state machine — accept a conflicting import, create its job, and record the conflict on the losing job as ImportStatus FAILED with FailureCode 'TableAlreadyExists' plus a FailureMessage, instead of raising ResourceInUseException at request time.
Traces: dynamodb.import-target-in-use

=== Cause 4 of 4: the Incorrect-operand-type ValidationException upper-cases the operand type name ===
AWS: an UpdateItem whose DELETE action is given a scalar operand (a B value) for a set attribute is refused with ValidationException (Smithy: UpdateItem's expression validation is reported as ValidationException, client error, HTTP 400) and the message ' 1 validation error detected: Invalid UpdateExpression: Incorrect operand type for operator or function; operator: DELETE, operand type: Binary, typeSet: ALLOWED_FOR_DELETE_OPERAND' (leading space not included). Fixed text: '<n> validation error(s) detected: Invalid UpdateExpression: Incorrect operand type for operator or function; operator: ', then the operator token, ', operand type: ', then the operand type, ', typeSet: ', then the typeSet token. Variable parts come from the request: the operator (DELETE here) and the operand's type. AWS spells the attribute-value TYPE in mixed case — 'Binary' (likewise 'String', 'Number') — while the typeSet token stays upper snake case (ALLOWED_FOR_DELETE_OPERAND).
Emulator: same status, same error code, same structure, but renders the operand type in upper case: '... operator: DELETE, operand type: BINARY, typeSet: ALLOWED_FOR_DELETE_OPERAND'. The sibling runtime-type refusal ('An operand in the update expression has an incorrect data type', for a BS operand against a stored B scalar) and the effect-absence after the refusal both match, so the only divergence is this token's casing.
Why: the error message is a requirement; clients and test suites that assert on, parse or display the DynamoDB validation message see text AWS never emits, and any matcher keyed on the mixed-case type name fails.
Fix: the UpdateExpression validation's message formatter for Incorrect-operand-type (the component that renders an attribute-value type into the ValidationException text) — emit the AWS mixed-case type name, not the wire type letter upper-cased.
Traces: dynamodb.update-delete-from-binary-scalar-attribute-rejected, dynamodb.update-item-delete-action-subtracts-members-from-binary-set

## Evidence
Cause 1 — expected: HTTP 413 with reason phrase 'Request Entity Too Large', empty body, Content-Length: 0, Connection: close, no Content-Type. Actual (replay): status 413 but "the 413's reason phrase was 'Payload Too Large', not 'Request Entity Too Large'".

Cause 2 — expected: UpdateTable creating idx-b while idx-a is CREATING is refused with Code LimitExceededException and Message 'Subscriber limit exceeded: Only 1 online index can be created or deleted simultaneously per table', index set unchanged. Actual (replay): "UpdateTable adding idx-b while idx-a is building: the call was ACCEPTED; real AWS rejects it: {'TableDescription': {... 'TableStatus': 'UPDATING', ... 'GlobalSecondaryIndexes': [{'IndexName': 'idx-a', ... 'IndexStatus': 'ACTIVE' ...}, {'IndexName': 'idx-b', ... 'IndexStatus': 'CREATING', 'Backfilling': True ...}]}}" (table/ARN/ids are per-run values).

Cause 3 — expected: both ImportTable calls accepted with ImportStatus IN_PROGRESS; exactly one settles to ImportStatus FAILED with FailureCode 'TableAlreadyExists'. Actual (replay): the second call raises "botocore.errorfactory.ResourceInUseException: An error occurred (ResourceInUseException) when calling the ImportTable operation: Table already exists: <target table name>" (the name is the per-run request value).

Cause 4 — expected ('ValidationException', '1 validation error detected: Invalid UpdateExpression: Incorrect operand type for operator or function; operator: DELETE, operand type: Binary, typeSet: ALLOWED_FOR_DELETE_OPERAND'). Actual (replay, both checks): ('ValidationException', '1 validation error detected: Invalid UpdateExpression: Incorrect operand type for operator or function; operator: DELETE, operand type: BINARY, typeSet: ALLOWED_FOR_DELETE_OPERAND').

## Steps to Reproduce
Cause 1: create an on-demand table, then POST a raw, UNSIGNED body of exactly 16*1024*1024+1 bytes ({"RequestItems": {}, "pad": "a..."}) to the DynamoDB endpoint with content-type application/x-amz-json-1.0 and x-amz-target DynamoDB_20120810.BatchWriteItem; read the HTTP status LINE and inspect the reason phrase (urllib3: resp.reason).

Cause 2: create a PAY_PER_REQUEST table keyed on pk, put ~40 items, UpdateTable with GlobalSecondaryIndexUpdates=[{Create: idx-a on g1, Projection ALL}] (it reports IndexStatus CREATING), then immediately UpdateTable with GlobalSecondaryIndexUpdates=[{Create: idx-b on g2, Projection ALL}]. Expect LimitExceededException; the emulator returns 200. Then UpdateTable with GlobalSecondaryIndexUpdates=[{Delete: idx-a}] — that self-delete must be accepted and report DELETING.

Cause 3: create an S3 bucket with one CSV object under data/, then call ImportTable twice with the same TableCreationParameters (same new TableName) and the same S3BucketSource/InputFormat=CSV. Both must return ImportTableDescription with ImportStatus IN_PROGRESS; poll DescribeImport on both ARNs until terminal and read the loser's FailureCode.

Cause 4: create a table keyed on a string hash key, PutItem an item with a binary set attribute (e.g. payloads {BS: [...]}), then UpdateItem with UpdateExpression 'DELETE payloads :gone' and ExpressionAttributeValues {':gone': {'B': <bytes>}}; compare the ValidationException Message byte-for-byte.

Re-replay: dynamodb.batchwriteitem-request-over-16mib-rejected-413-before-auth, dynamodb.gsi-creating-blocks-other-index-but-accepts-self-delete, dynamodb.import-target-in-use, dynamodb.update-delete-from-binary-scalar-attribute-rejected, dynamodb.update-item-delete-action-subtracts-members-from-binary-set
