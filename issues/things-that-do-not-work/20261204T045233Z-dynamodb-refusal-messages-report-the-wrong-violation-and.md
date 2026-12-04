Issue-Source: trace-sweep-divergence
Issue-Trace: dynamodb-batch-request-structural-limits
Issue-Step: task#8
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: dynamodb-batch-request-structural-limits dynamodb-batch-write-delete-requests-over-limit dynamodb-batch-write-item-delete-request-key-number-value-validation dynamodb-batch-write-item-empty-per-table-list-suppresses-other-errors dynamodb-batch-write-item-malformed-key-beside-bad-return-consumed-capacity dynamodb-batch-write-item-number-key-value-limits dynamodb-batch-write-item-rejects-nested-malformed-number-and-extreme-exponent dynamodb-batch-write-item-request-items-key-pattern-violation-rejected dynamodb-getitem-batchgetitem-key-and-query-filter-n-value-boundaries dynamodb-getitem-number-partition-key-magnitude-limits dynamodb-getitem-projection-alias-overlap-and-syntax-error-token dynamodb-getitem-projection-expression-syntax-and-overlap-forms dynamodb-null-member-and-table-name-aggregation-on-item-ops dynamodb-projection-expression-placeholder-refusals-by-operation dynamodb-legacy-expected-comparison-operator-arity-write-ops dynamodb-put-item-duplicate-set-member-rendering-rejected dynamodb-put-item-ns-member-and-nested-map-list-n-boundary-rejected dynamodb-put-item-number-partition-key-magnitude-and-precision-limits dynamodb-putitem-empty-and-non-numeric-n-value-rejected dynamodb-putitem-malformed-number-sort-key-rejected dynamodb-return-options-enum-errors-aggregate-in-fixed-order dynamodb-set-empty-and-duplicate-members-rejected dynamodb-table-name-missing-or-pattern-invalid-across-admin-operations dynamodb-update-table-gsi-create-projection-type-outside-enum-rejected dynamodb-update-table-multi-region-consistency-outside-enum-rejected dynamodb-update-table-vector-index-create-projection-type-outside-enum-rejected dynamodb-transact-get-items-rejects-empty-and-magnitude-overflow-key tgi-projection-validation-messages
Issue-Shape-Id: com.amazonaws.dynamodb#DynamoDB_20120810
Issue-Key: dynamodb|BatchWriteItem|4xx->4xx|$.message
Issue-Key: dynamodb|GetItem|4xx->4xx|$.message
Issue-Key: dynamodb|PutItem|4xx->4xx|$.message
Issue-Key: dynamodb|UpdateTable|4xx->4xx|$.message
Issue-Key: dynamodb|TransactGetItems|4xx->4xx|$.message
Issue-Commit: 1e77e301d4d5f99fc6a7057c24e189cf895c6fcf

# DynamoDB refusal messages report the wrong violation and drop AWS's validation prefix and value clauses (5 causes)

> _Note: this issue was identified against the code base at commit `1e77e301d4d5f99fc6a7057c24e189cf895c6fcf`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
BatchWriteItem

## Description
Five net-new clusters share one fault: the emulator refuses the request with the right HTTP status (400) and the right error class (ValidationException) but composes the message itself instead of reproducing AWS's wording for that error class — it names a different violation than the one AWS reports, drops AWS's '1 validation error detected: ' envelope, or drops the trailing clause that carries the rejected value. The error message is part of the contract, so each of these is a defect in the refusal's text (or in which check is allowed to report first), not a cosmetic difference.

THIS BUNDLE CONTAINS 5 CAUSES.

Cause 1 of 5 (BatchWriteItem): the refusal names the WriteRequest union-cardinality constraint instead of the AttributeValue datatype violation AWS reports.
AWS: Smithy (dynamodb-20120810): BatchWriteItem.RequestItems -> BatchWriteItemRequestMap @required @length(1..25); error ValidationException, HTTP 400. For a request whose AttributeValue carries more than one type member, AWS refuses with the fixed sentence 'Supplied AttributeValue has more than one datatypes set, must contain exactly one of the supported datatypes' — the whole message is fixed text with no variable part.
Emulator: 400 ValidationException with "1 validation error detected: Value at 'requestItems' failed to satisfy constraint: Member must contain exactly one of PutRequest or DeleteRequest" — a different violation entirely (the WriteRequest union check), reported on the 'requestItems' member path.
Why: the client is told its PutRequest/DeleteRequest structure is wrong when in fact an item's AttributeValue is malformed. Error-handling code that branches on the message, and any human reading it, is pointed at the wrong part of the request, so the real defect in the payload is never found. Hypothesis: the emulator runs the union-cardinality check before (or in place of) per-AttributeValue datatype validation, so the first failing check wins and the datatype check never reports.
Fix: BatchWriteItem's request validation — the AttributeValue datatype check must run and report with AWS's precedence, and must emit AWS's fixed sentence verbatim.
Traces: dynamodb-batch-request-structural-limits#task#8 (cluster also covers 9 further steps across dynamodb-batch-write-delete-requests-over-limit, dynamodb-batch-write-item-delete-request-key-number-value-validation, dynamodb-batch-write-item-empty-per-table-list-suppresses-other-errors, dynamodb-batch-write-item-malformed-key-beside-bad-return-consumed-capacity, dynamodb-batch-write-item-number-key-value-limits, dynamodb-batch-write-item-rejects-nested-malformed-number-and-extreme-exponent, dynamodb-batch-write-item-request-items-key-pattern-violation-rejected).

Cause 2 of 5 (GetItem): the numeric-conversion refusal drops the trailing ': <value>' clause that echoes the rejected N string.
AWS: Smithy: GetItem.Key -> Key (map of AttributeValue) @required; error ValidationException, HTTP 400. AWS's message for an N value it cannot parse is the fixed text 'The parameter cannot be converted to a numeric value: ' followed by the rejected value taken verbatim from the request. The fixed part is the sentence through the colon and space; the variable part is the offending N string (empty in this recording, because the rejected value is the empty string — which is exactly why the trailing clause is visible as structure rather than as data).
Emulator: 400 ValidationException with 'The parameter cannot be converted to a numeric value' — the ': ' separator and the value clause are absent, so the message never carries which value was rejected.
Why: a request carrying several numeric attributes is refused without naming the one at fault, so a client cannot tell from the response which value to correct; and a client that parses the value out of the message after the colon gets nothing.
Fix: GetItem's key/AttributeValue validation (the shared numeric-parse refusal path) — append ': ' plus the rejected value as taken from the request.
Traces: dynamodb-getitem-batchgetitem-key-and-query-filter-n-value-boundaries#task#4 (cluster also covers 5 further steps across dynamodb-getitem-number-partition-key-magnitude-limits, dynamodb-getitem-projection-alias-overlap-and-syntax-error-token, dynamodb-getitem-projection-expression-syntax-and-overlap-forms, dynamodb-null-member-and-table-name-aggregation-on-item-ops, dynamodb-projection-expression-placeholder-refusals-by-operation).

Cause 3 of 5 (PutItem): the legacy Expected/ComparisonOperator arity refusal omits AWS's '1 validation error detected: ' envelope.
AWS: Smithy: PutItem.Expected -> ExpectedAttributeMap (legacy conditions, each with ComparisonOperator and AttributeValueList); error ValidationException, HTTP 400. AWS refuses a comparison operator given the wrong number of operands with '1 validation error detected: One or more parameter values were invalid: Invalid number of argument(s) for the <OPERATOR> ComparisonOperator' — the count-prefixed envelope and both sentences are fixed text; the only variable part is the operator name taken from the request (BETWEEN in this recording).
Emulator: 400 ValidationException with 'One or more parameter values were invalid: Invalid number of argument(s) for the BETWEEN ComparisonOperator' — correct inner sentence, but the '1 validation error detected: ' envelope (and with it the count of aggregated violations) is missing.
Why: AWS's envelope is how a client learns how many violations were aggregated into one refusal; code that splits on that prefix to enumerate violations finds none, and a message-equality assertion against AWS fails.
Fix: PutItem's validation-error serializer — emit the '<n> validation error(s) detected: ' envelope around aggregated parameter-value violations, consistently with the other operations that already do.
Traces: dynamodb-legacy-expected-comparison-operator-arity-write-ops#task#4 (cluster also covers 12 further steps across dynamodb-null-member-and-table-name-aggregation-on-item-ops, dynamodb-put-item-duplicate-set-member-rendering-rejected, dynamodb-put-item-ns-member-and-nested-map-list-n-boundary-rejected, dynamodb-put-item-number-partition-key-magnitude-and-precision-limits, dynamodb-putitem-empty-and-non-numeric-n-value-rejected, dynamodb-putitem-malformed-number-sort-key-rejected, dynamodb-return-options-enum-errors-aggregate-in-fixed-order, dynamodb-set-empty-and-duplicate-members-rejected, dynamodb-table-name-missing-or-pattern-invalid-across-admin-operations).

Cause 4 of 5 (UpdateTable): a missing required TableName is refused with an invented sentence instead of AWS's null-constraint violation.
AWS: Smithy: UpdateTable.TableName -> TableArn @required @length(1..1024); error ValidationException, HTTP 400. AWS reports an absent required member as a constraint violation on the lower-camel member path: "1 validation error detected: Value null at 'tableName' failed to satisfy constraint: Member must not be null". Fixed text: the envelope, 'Value null at', "failed to satisfy constraint: Member must not be null"; variable part: the member path, taken from the request's shape ('tableName').
Emulator: 400 ValidationException with "The parameter 'TableName' is required but was not present in the request" — an entirely different sentence, and it uses the wire-cased member name rather than AWS's lower-camel path.
Why: this is the generic shape every AWS service uses for a missing required member, so SDK and tooling that recognise or parse the 'Value null at '<path>' failed to satisfy constraint' form (to map the violation back to a member) get nothing; and the refusal is indistinguishable from an emulator-specific error.
Fix: the request-validation layer feeding UpdateTable (the required-member check and its message template), which must emit the same constraint-violation sentence and lower-camel member path the length/pattern violations already use.
Traces: dynamodb-table-name-missing-or-pattern-invalid-across-admin-operations#task#1 (cluster also covers dynamodb-update-table-gsi-create-projection-type-outside-enum-rejected#task#3, dynamodb-update-table-multi-region-consistency-outside-enum-rejected#task#4, dynamodb-update-table-vector-index-create-projection-type-outside-enum-rejected#task#3).

Cause 5 of 5 (TransactGetItems): the same dropped ': <value>' clause as Cause 2, on the transactional read path.
AWS: Smithy: TransactGetItems.TransactItems -> TransactGetItemList @required @length(1..100); error ValidationException, HTTP 400. Same message contract as Cause 2: 'The parameter cannot be converted to a numeric value: ' plus the rejected N string from the request.
Emulator: 400 ValidationException with 'The parameter cannot be converted to a numeric value' — no separator, no value clause.
Why: as Cause 2, and worse for a transaction: the refusal does not identify which of up to 100 TransactItems carried the bad value.
Fix: as Cause 2 — the shared numeric-parse refusal must be reached from TransactGetItems' key validation with the value clause intact (fixing one code path should close both causes, but both must be re-replayed).
Traces: dynamodb-transact-get-items-rejects-empty-and-magnitude-overflow-key#task#5 (cluster also covers tgi-projection-validation-messages#task#4).

Related open issues: 20261129T071641Z-dynamodb-refusal-messages-diverge-missing-detail-clauses-wrong.md, 20261201T152322Z-dynamodb-validationexception-detail-text-diverges-wrong-reason-wording.md, 20261129T110836Z-dynamodb-8-net-new-causes-in-validationexception-wording.md and 20261203T234133Z-dynamodb-4-net-new-causes-in-validationexception-text.md cover this family and DO own other clusters in this same replay, but the replay report binds none of these five clusters to any of them (owned_by is empty for all five), so none of them gates these steps.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout (816 fixtures, 8595 steps, 8372 passed, score 97.4%). All five clusters: verdict=mismatch, status 400 -> 400 (error class matches; only $.message diverges), stub_path empty, owned_by empty.

Cause 1 — dynamodb-batch-request-structural-limits#task#8, BatchWriteItem (affected_count 10):
  $.message: value_mismatch
    expected: 'Supplied AttributeValue has more than one datatypes set, must contain exactly one of the supported datatypes'
    got:      "1 validation error detected: Value at 'requestItems' failed to satisfy constraint: Member must contain exactly one of PutRequest or DeleteRequest"

Cause 2 — dynamodb-getitem-batchgetitem-key-and-query-filter-n-value-boundaries#task#4, GetItem (affected_count 6):
  $.message: value_mismatch
    expected: 'The parameter cannot be converted to a numeric value: '
    got:      'The parameter cannot be converted to a numeric value'

Cause 3 — dynamodb-legacy-expected-comparison-operator-arity-write-ops#task#4, PutItem (affected_count 13):
  $.message: value_mismatch
    expected: '1 validation error detected: One or more parameter values were invalid: Invalid number of argument(s) for the BETWEEN ComparisonOperator'
    got:      'One or more parameter values were invalid: Invalid number of argument(s) for the BETWEEN ComparisonOperator'
  (BETWEEN is this recording's operator, taken from the request; the envelope is the requirement.)

Cause 4 — dynamodb-table-name-missing-or-pattern-invalid-across-admin-operations#task#1, UpdateTable (affected_count 4):
  $.message: value_mismatch
    expected: "1 validation error detected: Value null at 'tableName' failed to satisfy constraint: Member must not be null"
    got:      "The parameter 'TableName' is required but was not present in the request"

Cause 5 — dynamodb-transact-get-items-rejects-empty-and-magnitude-overflow-key#task#5, TransactGetItems (affected_count 2):
  $.message: value_mismatch
    expected: 'The parameter cannot be converted to a numeric value: '
    got:      'The parameter cannot be converted to a numeric value'

Model citations (dynamodb-20120810): BatchWriteItem.RequestItems -> BatchWriteItemRequestMap @required @length(1..25); GetItem.Key -> Key @required; PutItem errors include ValidationException (client, HTTP 400); UpdateTable.TableName -> TableArn @required @length(1..1024); TransactGetItems.TransactItems -> TransactGetItemList @required @length(1..100). The model fixes the status and the error class (both already correct); the message wording for each error class is the recorded behavior.

## Steps to Reproduce
1. Boot the emulator built from this checkout and replay the wire corpus (replay_wire_corpus).
2. Cause 1: fixture dynamodb-batch-request-structural-limits, step task#8 — BatchWriteItem whose item carries an AttributeValue with more than one type member; assert 400 ValidationException with message exactly 'Supplied AttributeValue has more than one datatypes set, must contain exactly one of the supported datatypes'.
3. Cause 2: fixture dynamodb-getitem-batchgetitem-key-and-query-filter-n-value-boundaries, step task#4 — GetItem with an unparseable N key value; assert the message is 'The parameter cannot be converted to a numeric value: ' followed by the rejected value from the request.
4. Cause 3: fixture dynamodb-legacy-expected-comparison-operator-arity-write-ops, step task#4 — PutItem with a legacy Expected BETWEEN condition given the wrong operand count; assert the message carries the leading '1 validation error detected: ' envelope.
5. Cause 4: fixture dynamodb-table-name-missing-or-pattern-invalid-across-admin-operations, step task#1 — UpdateTable with TableName absent; assert "1 validation error detected: Value null at 'tableName' failed to satisfy constraint: Member must not be null".
6. Cause 5: fixture dynamodb-transact-get-items-rejects-empty-and-magnitude-overflow-key, step task#5 — TransactGetItems with an unparseable N key value; assert the trailing ': <value>' clause is present.
7. Re-replay each cluster's other members too (the fixtures named under each cause's Traces) — the same message path is reached from many operations.
8. All five causes must pass before closing.
