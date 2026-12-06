Issue-Source: trace-sweep-divergence
Issue-Trace: ddbdepth-scan-pagination-boundary
Issue-Step: task#11
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: ddbdepth-scan-pagination-boundary dynamodb-filter-expression-list-index-non-numeric-and-empty-bracket-rejected dynamodb-frctraj-legacy-scan-filter-mixing-and-casing dynamodb-query-scan-index-name-length-and-pattern-rejected dynamodb-query-scan-table-name-validation-boundaries-rejected dynamodb-scan-filter-expression-syntax-error-catalog dynamodb-scan-query-filter-expression-document-path-and-token-syntax-errors dynamodb-trajwf-scan-limit-equals-item-count-pages-once-more scan-filter-function-operand-count-and-type-rejected dynamodb-batch-caps-and-unprocessed dynamodb-transact-write-items-mixed-update-delete-member-rejected dynamodb-legacy-attribute-updates-action-type-validation dynamodb-legacy-attribute-updates-binary-set-and-scalar-type-mismatches dynamodb-legacy-expected-comparison-operator-arity-write-ops dynamodb-null-member-and-table-name-aggregation-on-item-ops dynamodb-update-item-duplicate-set-members-key-attributeupdates-condition-rejected dynamodb-update-item-table-name-and-enum-violations-aggregate-with-null-key dynamodb-update-item-table-name-pattern-violation-reported dynamodb-update-item-validation-error-aggregation-forms update-expression-list-index-syntax-errors-rejected dynamodb-legacy-query-keyconditions-comparisonoperator-extended dynamodb-query-conditionaloperator-enum-outranks-select-and-table-existence dynamodb-query-expression-attribute-map-and-filter-validation dynamodb-query-filter-expression-list-index-syntax-errors dynamodb-query-key-condition-value-first-function-and-value-only-rejected dynamodb-query-keyconditions-structure-validation dynamodb-query-projection-expression-alphabetic-list-index-syntax dynamodb-query-select-joined-defects gsi-query-exclusive-start-key-outside-boundary-rejected lsi-query-exclusive-start-key-outside-boundary-rejected query-base-table-range-predicate-exclusive-start-key-foreign-partition-rejected query-gsi-composite-index-exclusive-start-key-foreign-hash-and-range-rejected query-gsi-full-key-equality-foreign-hash-exclusive-start-key-rejected query-key-condition-expression-grammar-rejected dynamodb-partiql-parameter-nesting-depth-and-numeric-conversion-precedence
Issue-Shape-Id: com.amazonaws.dynamodb#DynamoDB_20120810
Issue-Key: dynamodb|Scan|4xx->4xx|$.message
Issue-Key: dynamodb|TransactWriteItems|4xx->4xx|$.message
Issue-Key: dynamodb|UpdateItem|4xx->4xx|$.message
Issue-Key: dynamodb|Query|4xx->4xx|$.message
Issue-Key: dynamodb|BatchExecuteStatement|2xx->2xx|$
Issue-Commit: eb0e57278aff1e9d4d65bb616d1670c4dcbffccf

# DynamoDB refusal messages diverge: missing detail clauses, wrong reason text and unrendered rejected values (5 causes)

> _Note: this issue was identified against the code base at commit `eb0e57278aff1e9d4d65bb616d1670c4dcbffccf`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
Scan

## Description
Five independent DynamoDB refusal paths answer with the right HTTP status and error code but an emulator-authored message: the trailing detail clause AWS appends is dropped, the reason sentence names a different cause, or the rejected value is not rendered into the message template. The error message is part of the contract, so each of these is its own defect. All five must be closed before this issue is submitted.

Cause 1 of 5 - Scan/Query ExclusiveStartKey that does not match the table (or index) key schema.
AWS: Smithy: Scan.ExclusiveStartKey targets Key (map), Scan errors include ValidationException via the service-common set; the model does not fix the message, so recorded behavior only. The recording shows HTTP 400 with the ValidationException message 'The provided starting key is invalid: The provided key element does not match the schema'. Fixed text: 'The provided starting key is invalid: ' followed by the specific reason clause ('The provided key element does not match the schema' when the supplied key's members/types are not the scanned key schema). No part of this message is request- or run-specific.
Emulator: answers 400 with the truncated message 'The provided starting key is invalid' - the ': <reason>' clause is never appended.
Why: a client (or an SDK retry/diagnostic layer) that distinguishes 'starting key is invalid' reasons - stale pagination token versus a key that does not match the schema - cannot tell them apart, and user-facing error text differs from AWS.
Fix: the Scan/Query handler's ExclusiveStartKey validation, where the ValidationException message is composed - the reason clause must be appended to the prefix.
Traces: ddbdepth-scan-pagination-boundary#task#11 (representative, 15 steps in cluster, incl. dynamodb-query-scan-table-name-validation-boundaries-rejected#task#6, dynamodb-trajwf-scan-limit-equals-item-count-pages-once-more#task#5).

Cause 2 of 5 - TransactWriteItems whose TransactItems list exceeds the modeled maximum.
AWS: Smithy: TransactWriteItems.TransactItems is @required with @length min 1 max 100 (TransactGetItems is the same). A list-length violation is reported as ValidationException, HTTP 400, with the Smithy constraint template '1 validation error detected: Value '<rendered value>' at '<memberPath>' failed to satisfy constraint: Member must have length less than or equal to 100'. Fixed text: the envelope '1 validation error detected: Value ... at ... failed to satisfy constraint: Member must have length less than or equal to ', the limit (100, from the model) and the member path 'transactItems' (lowerCamel wire path). Variable part: the rendered rejected list itself, which AWS reproduces as the service's Java toString of every TransactWriteItem element (TransactWriteItem(conditionCheck=null, put=Put(item={<attr>=AttributeValue(s=..., n=null, ...)}, tableName=<the request's table>, conditionExpression=null, ...), delete=null, update=null), ...), taken from the request - the element count, table names and attribute values come from the request, never from a recording.
Emulator: answers 400 but with a message that is not that rendering (the replay report's diff truncates at the expected half; the cluster is keyed service=dynamodb|TransactWriteItems|status=400->400|keys=$.message, i.e. status and code agree and only $.message differs).
Why: SDK/CLI users and log scrapers see a refusal whose message does not identify the offending member path or the rejected value, so the over-size element list cannot be identified from the error alone.
Fix: TransactWriteItems' input validation plus the shared ValidationException constraint-message formatter, which must render the rejected collection value and the lowerCamel member path. Related open issue 20261120T225636Z-dynamodb-validationexception-envelope-diverges-member-paths-value-rendering.md covers the TransactGetItems twin of this rendering; it does not carry this cluster's replay key, so this cause is filed here.
Traces: dynamodb-batch-caps-and-unprocessed#task#12 (2 steps; also dynamodb-transact-write-items-mixed-update-delete-member-rejected#task#5).

Cause 3 of 5 - UpdateItem legacy AttributeUpdates entry with an action that requires a value but carries none.
AWS: Smithy: UpdateItem.AttributeUpdates targets AttributeUpdates (map of AttributeValueUpdate{Value, Action}); the legacy action rule is not expressible in the model, so recorded behavior only. The recording shows HTTP 400 ValidationException with '1 validation error detected: One or more parameter values were invalid: Only DELETE action is allowed when no attribute value is specified'. The whole string is fixed text - it names no attribute.
Emulator: answers 400 with 'One or more parameter values were invalid: Only DELETE action is allowed when no attribute value is specified: data' - it omits the '1 validation error detected: ' envelope AWS uses here and appends ': <attribute name>' (the request's attribute name) that AWS does not include.
Why: clients matching on the exact refusal text fail to match, and the message leaks a per-request attribute name into a sentence AWS keeps attribute-agnostic. Note the opposite-direction open issue 20261111T170613Z-dynamodb-non-constraint-validationexception-messages-are-wrapped-in.md: for THIS error AWS does use the envelope and the emulator drops it, so that issue does not cover this cause.
Fix: UpdateItem's legacy AttributeUpdates validation and the message it emits.
Traces: dynamodb-legacy-attribute-updates-action-type-validation#task#4 (representative, 16 steps in cluster, incl. dynamodb-legacy-expected-comparison-operator-arity-write-ops#task#5, dynamodb-update-item-table-name-pattern-violation-reported#task#1).

Cause 4 of 5 - Query legacy KeyConditions whose AttributeValueList mixes attribute types.
AWS: Smithy: Query.KeyConditions targets KeyConditions (map of Condition{AttributeValueList, ComparisonOperator}); the type-homogeneity rule is prose/recorded only. The recording shows HTTP 400 ValidationException with 'One or more parameter values were invalid: AttributeValues inside AttributeValueList must be of same type' - entirely fixed text, naming the member AttributeValueList.
Emulator: answers 400 with a different reason entirely - 'One or more parameter values were invalid: Attempted conditional constraint is not an indexable operation', i.e. it reports the operator as non-indexable instead of diagnosing the heterogeneous AttributeValueList.
Why: the refusal misdiagnoses the request: a caller is told to change the comparison operator when the actual fault is the mixed-type value list, so the obvious remediation does not fix the call. Precedence between the two checks is also wrong - AWS validates value-list type homogeneity before the operator's indexability.
Fix: Query's legacy KeyConditions validation - add the AttributeValueList type-homogeneity check and order it ahead of the indexable-operator check.
Traces: dynamodb-legacy-query-keyconditions-comparisonoperator-extended#task#7 (representative, 31 steps in cluster, incl. dynamodb-query-key-condition-value-first-function-and-value-only-rejected#task#4, gsi-query-exclusive-start-key-outside-boundary-rejected#task#12).

Cause 5 of 5 - BatchExecuteStatement per-statement error for an item exceeding the nesting-depth limit.
AWS: Smithy: BatchExecuteStatement.Responses targets PartiQLBatchResponse, whose BatchStatementResponse.Error carries Code (BatchStatementErrorCodeEnum) and Message; the message text is recorded behavior only. The recording shows HTTP 200 with Responses[i].Error = {Code: 'ValidationError', Message: 'Nesting Levels have exceeded supported limits: Attributes in the item have nested levels beyond supported limit'}. Fixed text: the prefix 'Nesting Levels have exceeded supported limits: ' plus the detail clause 'Attributes in the item have nested levels beyond supported limit'.
Emulator: answers 200 with the same Code but the truncated Message 'Nesting Levels have exceeded supported limits' - the detail clause after the colon is missing, exactly as in Cause 1.
Why: a partial-failure batch reports an error whose message does not state what in the statement was too deeply nested, and text-matching clients miss it. Because the enclosing status is 200, this error is only visible in the per-statement element, so its message is the only signal.
Fix: the PartiQL batch error serializer / the nesting-depth check that composes this Message.
Traces: dynamodb-partiql-parameter-nesting-depth-and-numeric-conversion-precedence#task#9 (1 step).

## Evidence
Replay of trace set simparity-wire-aws-v1 (emulator up, 8595 steps, 271 mismatched). All five clusters agree on HTTP status and error code and differ only in $.message (or the per-statement Error.Message).

Cause 1 - fixture ddbdepth-scan-pagination-boundary step task#11, Scan, expected 400 / actual 400:
  $.message: expected 'The provided starting key is invalid: The provided key element does not match the schema'
                 actual 'The provided starting key is invalid'
  cluster key service=dynamodb|Scan|status=400->400|keys=$.message, 15 affected steps.

Cause 2 - fixture dynamodb-batch-caps-and-unprocessed step task#12, TransactWriteItems, expected 400 / actual 400:
  $.message: expected "1 validation error detected: Value '[TransactWriteItem(conditionCheck=null, put=Put(item={pk=AttributeValue(s=k0, n=null, b=null, ...)}, tableName=<request table>, conditionExpression=null, expressionAttributeNames=null, expressionAttributeValues=null, returnValuesOnConditionCheckFailure=null, workloadProfileName=null), delete=null, update=null), ... ]' at 'transactItems' failed to satisfy constraint: Member must have length less than or equal to 100" (the report's diff is cut off mid-rendering); actual differs on $.message only.
  cluster key service=dynamodb|TransactWriteItems|status=400->400|keys=$.message, 2 affected steps.

Cause 3 - fixture dynamodb-legacy-attribute-updates-action-type-validation step task#4, UpdateItem, expected 400 / actual 400:
  $.message: expected '1 validation error detected: One or more parameter values were invalid: Only DELETE action is allowed when no attribute value is specified'
                 actual 'One or more parameter values were invalid: Only DELETE action is allowed when no attribute value is specified: data'
  cluster key service=dynamodb|UpdateItem|status=400->400|keys=$.message, 16 affected steps.

Cause 4 - fixture dynamodb-legacy-query-keyconditions-comparisonoperator-extended step task#7, Query, expected 400 / actual 400:
  $.message: expected 'One or more parameter values were invalid: AttributeValues inside AttributeValueList must be of same type'
                 actual 'One or more parameter values were invalid: Attempted conditional constraint is not an indexable operation'
  cluster key service=dynamodb|Query|status=400->400|keys=$.message, 31 affected steps.

Cause 5 - fixture dynamodb-partiql-parameter-nesting-depth-and-numeric-conversion-precedence step task#9, BatchExecuteStatement, expected 200 / actual 200:
  $: expected {'Responses': [{'Error': {'Code': 'ValidationError', 'Message': 'Nesting Levels have exceeded supported limits: Attributes in the item have nested levels beyond supported limit'}}, {'TableName': '<table>'}]}
         actual {'Responses': [{'Error': {'Code': 'ValidationError', 'Message': 'Nesting Levels have exceeded supported limits'}}, {'TableName': '<table>'}]}
  cluster key service=dynamodb|BatchExecuteStatement|status=200->200|keys=$, 1 affected step.

## Steps to Reproduce
1. Clone the repo and boot the emulator built from it, then replay the wire corpus (replay_wire_corpus) - no arguments; the five clusters below reproduce deterministically.
2. Cause 1: replay fixture ddbdepth-scan-pagination-boundary step task#11 - Scan a table with an ExclusiveStartKey whose members do not match the table key schema; compare $.message against 'The provided starting key is invalid: The provided key element does not match the schema'.
3. Cause 2: replay fixture dynamodb-batch-caps-and-unprocessed step task#12 - TransactWriteItems with more than 100 TransactItems; compare $.message against the '1 validation error detected: Value '<rendered list>' at 'transactItems' failed to satisfy constraint: Member must have length less than or equal to 100' template.
4. Cause 3: replay fixture dynamodb-legacy-attribute-updates-action-type-validation step task#4 - UpdateItem with an AttributeUpdates entry whose Action requires a Value but supplies none; compare $.message against '1 validation error detected: One or more parameter values were invalid: Only DELETE action is allowed when no attribute value is specified' (no trailing attribute name).
5. Cause 4: replay fixture dynamodb-legacy-query-keyconditions-comparisonoperator-extended step task#7 - Query with legacy KeyConditions whose AttributeValueList mixes attribute types; compare $.message against 'One or more parameter values were invalid: AttributeValues inside AttributeValueList must be of same type'.
6. Cause 5: replay fixture dynamodb-partiql-parameter-nesting-depth-and-numeric-conversion-precedence step task#9 - BatchExecuteStatement with a statement whose item exceeds the nesting-depth limit; compare Responses[0].Error.Message against 'Nesting Levels have exceeded supported limits: Attributes in the item have nested levels beyond supported limit'.
7. Re-replay all five fixtures/steps (and the other steps listed in trace_ids) after the fix; every one must pass.
