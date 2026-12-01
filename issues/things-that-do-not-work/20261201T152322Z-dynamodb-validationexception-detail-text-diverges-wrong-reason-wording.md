Issue-Source: trace-sweep-divergence
Issue-Trace: create-table-21-global-secondary-indexes-rejected
Issue-Step: task#1
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: create-table-21-global-secondary-indexes-rejected create-table-global-secondary-index-projection-enum-and-empty-nonkeyattributes-rejected create-table-lsi-keyschema-structure-precedence-over-empty-projection create-table-projection-null-type-enum-and-minlength-rejected dynamodb-create-table-attribute-definition-and-index-null-member-folds dynamodb-create-table-empty-definitions-and-duplicate-hash-key-name dynamodb-create-table-global-table-source-arn-length-bounds dynamodb-create-table-multi-error-fold dynamodb-create-table-secondary-index-key-schema-structure dynamodb-create-table-secondary-index-name-length-limits dynamodb-create-table-secondary-index-validation-precedence dynamodb-create-table-throughput-bounds-precedence dynamodb-vector-index-projection-type-outside-enum-rejected deleteitem-condition-expression-parser-errors dynamodb-delete-item-request-member-type-mismatches-rejected dynamodb-delete-item-return-values-and-consumed-capacity-enum-errors-aggregate dynamodb-legacy-expected-comparison-operator-arity-write-ops dynamodb-null-member-and-table-name-aggregation-on-item-ops dynamodb-return-options-enum-errors-aggregate-in-fixed-order dynamodb-batch-get-item-empty-attribute-names-validation-precedence dynamodb-batch-get-item-expression-attribute-names-error-precedence dynamodb-batch-get-item-key-schema-mismatch-matrix dynamodb-batchget-requestitems-null-and-key-aggregate-errors dynamodb-getitem-batchgetitem-duplicate-set-key-rendering dynamodb-execute-statement-literal-number-out-of-range-reports-path dynamodb-execute-statement-n-parameter-boundaries-rejected dynamodb-execute-statement-n-parameter-exponent-at-int32-max-reports-underflow dynamodb-execute-statement-n-parameter-exponent-int32-boundary-rejected dynamodb-execute-statement-number-literal-exponent-overflow-rejected dynamodb-execute-statement-reserved-keyword-dotted-path-rejected dynamodb-execute-statement-table-alias-rejected-on-every-statement-kind dynamodb-execute-statement-where-leading-token-and-delete-from-identifier-rejected dynamodb-partiql-index-qualifier dynamodb-partiql-insert-bag-of-items-rejected dynamodb-partiql-parameter-nesting-depth-and-numeric-conversion-precedence dynamodb-partiql-set-add-refusal-messages dynamodb-partiql-set-delete-refusal-messages
Issue-Shape-Id: com.amazonaws.dynamodb#DynamoDB_20120810
Issue-Key: dynamodb|CreateTable|4xx->4xx|$.message
Issue-Key: dynamodb|DeleteItem|4xx->4xx|$.message
Issue-Key: dynamodb|BatchGetItem|4xx->4xx|$.message
Issue-Key: dynamodb|ExecuteStatement|4xx->4xx|$.message
Issue-Commit: 9360eea3d59f81bb4189b8eb4fd8826b32f6067b

# DynamoDB ValidationException detail text diverges: wrong reason wording, truncated token and path clauses (4 causes)

> _Note: this issue was identified against the code base at commit `9360eea3d59f81bb4189b8eb4fd8826b32f6067b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateTable

## Description
Four refusals that take the right HTTP status (400) and the right error class (com.amazon.coral.validate#ValidationException) carry a `message` whose detail clause is not the one AWS words. In each case the emulator authors its own sentence, or drops/truncates the part of the sentence that identifies WHAT was rejected, so the message a client parses or logs is not AWS's. An HTTP status, an error code and the error message are all requirements, so each of these is a defect in its own right.

THIS BUNDLE CONTAINS 4 CAUSES.

Cause 1 of 4: the per-table GlobalSecondaryIndex count limit refusal is worded differently.
AWS: Smithy (dynamodb-20120810): CreateTable.GlobalSecondaryIndexes -> GlobalSecondaryIndexList (no count constraint is modeled), errors LimitExceededException/ResourceInUseException plus the service-common ValidationException; the per-table index count limit itself is recorded behavior only. The recording's 400 ValidationException reads 'One or more parameter values were invalid: GlobalSecondaryIndex count exceeds the per-table limit of 20'. Fixed text: 'One or more parameter values were invalid: GlobalSecondaryIndex count exceeds the per-table limit of '; the only variable part is the limit (20, the per-table GSI limit the emulator enforces).
Emulator: 400 ValidationException with 'One or more parameter values were invalid: Number of GlobalSecondaryIndexes exceeds per-table limit of 20' — the subject is spelled 'Number of GlobalSecondaryIndexes' instead of 'GlobalSecondaryIndex count' and 'the per-table limit' loses its article.
Why: the limit is enforced, but a client (or a test fixture, or a log-scraping alarm) that matches AWS's sentence does not recognise the refusal and treats it as an unexpected validation failure rather than the index-count limit.
Fix: the CreateTable validation's message for the GSI-count limit.
Traces: create-table-21-global-secondary-indexes-rejected#task#1 (cluster affected_count 29; also covers e.g. dynamodb-create-table-secondary-index-key-schema-structure#task#1..#6, dynamodb-create-table-secondary-index-name-length-limits#task#4..#8, dynamodb-create-table-multi-error-fold#task#1/#3).

Cause 2 of 4: a ConditionExpression syntax error reports only the first character of the offending token and a truncated `near` window.
AWS: Smithy: DeleteItem.ConditionExpression -> ConditionExpression (unconstrained string); the parser's refusal is a service-common ValidationException, 400. The recorded message is '1 validation error detected: Invalid ConditionExpression: Syntax error; token: "abc", near: "[abc]"'. Fixed text: '1 validation error detected: Invalid ConditionExpression: Syntax error; token: "<token>", near: "<near>"'; the variable parts are the WHOLE offending token as it appears in the submitted expression and the `near` window, which is that token together with its surrounding delimiters/tokens — both taken from the request's expression, never a fixed string.
Emulator: '1 validation error detected: Invalid ConditionExpression: Syntax error; token: "a", near: "[ab"' — the token is cut to its first character and the near window is cut mid-token, so neither clause identifies the construct that failed to parse.
Why: the token/near clauses exist so a client can point a user at the offending part of its expression; a one-character token and a window that stops inside a token mislocate the error, and any client that re-parses the message to highlight the expression highlights the wrong span.
Fix: the condition/update-expression parser's error reporting (how it extracts the offending token and the `near` window) — it must emit the full lexed token and a window aligned to token boundaries.
Traces: deleteitem-condition-expression-parser-errors#task#6 (cluster affected_count 6; also dynamodb-delete-item-request-member-type-mismatches-rejected#task#11, dynamodb-legacy-expected-comparison-operator-arity-write-ops#task#6, dynamodb-null-member-and-table-name-aggregation-on-item-ops#task#7, dynamodb-return-options-enum-errors-aggregate-in-fixed-order#task#6).

Cause 3 of 4: an empty ExpressionAttributeNames map on BatchGetItem is diagnosed as an empty ProjectionExpression.
AWS: Smithy: BatchGetItem.RequestItems -> BatchGetRequestMap @length 1..100, whose value KeysAndAttributes carries ExpressionAttributeNames -> ExpressionAttributeNameMap and ProjectionExpression; no minimum size is modeled on the name map, so the refusal is recorded behavior only. AWS rejects the empty name map with 400 ValidationException and the message 'ExpressionAttributeNames must not be empty' — fixed text in full, with no '1 validation error detected' prefix and no variable part.
Emulator: 400 ValidationException with 'Invalid ProjectionExpression: The expression can not be empty;' — it blames a different member than the one at fault, so the precedence between the two checks is inverted as well as the wording.
Why: the client is told to fix its ProjectionExpression when the invalid member is ExpressionAttributeNames; a retry that corrects the named member keeps failing, and the message is unusable for diagnosing the request.
Fix: the BatchGetItem per-table KeysAndAttributes validation — the empty-ExpressionAttributeNames check must run (and emit its own message) ahead of the projection-expression emptiness check.
Traces: dynamodb-batch-get-item-empty-attribute-names-validation-precedence#task#5 (cluster affected_count 8; also dynamodb-batch-get-item-expression-attribute-names-error-precedence#task#4, dynamodb-batch-get-item-key-schema-mismatch-matrix#task#6, dynamodb-batchget-requestitems-null-and-key-aggregate-errors#task#5..#8, dynamodb-getitem-batchgetitem-duplicate-set-key-rendering#task#8).

Cause 4 of 4: the PartiQL number-overflow refusal names a placeholder instead of the attribute's document path.
AWS: Smithy: ExecuteStatement.Statement -> PartiQLStatement @length 1..8192, Parameters -> PreparedStatementParameters @length min 1; the numeric magnitude limit is recorded behavior only and is refused with 400 ValidationException. The recorded message is 'Number overflow. Attempting to store a number with magnitude larger than supported range under root.x'. Fixed text: 'Number overflow. Attempting to store a number with magnitude larger than supported range under '; the variable part is the offending value's DOCUMENT PATH inside the item, rooted at 'root' and dotted through the containing members ('root.x' here for a top-level attribute named x).
Emulator: 'Number overflow. Attempting to store a number with magnitude larger than supported range under m' — a bare internal marker with no 'root' prefix and no path, identifying no attribute of the item.
Why: for a nested or multi-attribute item the message is the only thing telling a client WHICH value overflowed; a marker that is not the attribute's path makes the refusal undiagnosable and breaks any client that extracts the path from the message.
Fix: the PartiQL/number-validation path in the ExecuteStatement handler — the overflow error must carry the document path accumulated while walking the item, rendered as root[.member][...]; the same message is produced for ExecuteTransaction and BatchExecuteStatement, so fix it where the path is composed rather than per operation.
Traces: dynamodb-execute-statement-literal-number-out-of-range-reports-path#task#9 (cluster affected_count 29; also dynamodb-execute-statement-n-parameter-boundaries-rejected#task#12, dynamodb-execute-statement-number-literal-exponent-overflow-rejected#task#3/#5/#7, dynamodb-partiql-set-add-refusal-messages#task#4..#12, dynamodb-partiql-insert-bag-of-items-rejected#task#3).

Related open issues: 20261120T225636Z-dynamodb-validationexception-envelope-diverges-member-paths-value-rendering.md, 20261129T071641Z-dynamodb-refusal-messages-diverge-missing-detail-clauses-wrong.md and 20261129T110836Z-dynamodb-8-net-new-causes-in-validationexception-wording.md cover neighbouring wording families, but the replay report leaves owned_by EMPTY for all four clusters above, so none of them is gated by an existing issue's replay key. They are filed here with their own fixture#step keys.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout. All four clusters: verdict=mismatch, status 400 -> 400, stub_path empty, owned_by empty.

Cause 1 — create-table-21-global-secondary-indexes-rejected#task#1, CreateTable, affected_count 29:
  $.message value_mismatch
    expected: 'One or more parameter values were invalid: GlobalSecondaryIndex count exceeds the per-table limit of 20'
    actual:   'One or more parameter values were invalid: Number of GlobalSecondaryIndexes exceeds per-table limit of 20'

Cause 2 — deleteitem-condition-expression-parser-errors#task#6, DeleteItem, affected_count 6:
  $.message value_mismatch
    expected: '1 validation error detected: Invalid ConditionExpression: Syntax error; token: "abc", near: "[abc]"'
    actual:   '1 validation error detected: Invalid ConditionExpression: Syntax error; token: "a", near: "[ab"'

Cause 3 — dynamodb-batch-get-item-empty-attribute-names-validation-precedence#task#5, BatchGetItem, affected_count 8:
  $.message value_mismatch
    expected: 'ExpressionAttributeNames must not be empty'
    actual:   'Invalid ProjectionExpression: The expression can not be empty;'

Cause 4 — dynamodb-execute-statement-literal-number-out-of-range-reports-path#task#9, ExecuteStatement, affected_count 29:
  $.message value_mismatch
    expected: 'Number overflow. Attempting to store a number with magnitude larger than supported range under root.x'
    actual:   'Number overflow. Attempting to store a number with magnitude larger than supported range under m'

In every cluster the status (400) and the __type (com.amazon.coral.validate#ValidationException) already match; the sole diverging key is $.message.

Model citations (dynamodb-20120810): CreateTable.GlobalSecondaryIndexes -> GlobalSecondaryIndexList, errors LimitExceededException/ResourceInUseException (GSI count limit unmodeled); DeleteItem.ConditionExpression -> ConditionExpression; BatchGetItem.RequestItems -> BatchGetRequestMap @length 1..100 (KeysAndAttributes.ExpressionAttributeNames -> ExpressionAttributeNameMap, no min size); ExecuteStatement.Statement -> PartiQLStatement @length 1..8192, Parameters -> PreparedStatementParameters @length min 1 (numeric magnitude limit unmodeled).

## Steps to Reproduce
1. Boot the emulator built from this checkout and replay the wire corpus (replay_wire_corpus).
2. Cause 1: fixture create-table-21-global-secondary-indexes-rejected, step task#1 — CreateTable with 21 GlobalSecondaryIndexes; assert 400 ValidationException with message 'One or more parameter values were invalid: GlobalSecondaryIndex count exceeds the per-table limit of 20'.
3. Cause 2: fixture deleteitem-condition-expression-parser-errors, step task#6 — DeleteItem with the unparseable ConditionExpression; assert the token clause carries the full offending token and the near clause a token-aligned window ('token: "abc", near: "[abc]"' for the recorded expression).
4. Cause 3: fixture dynamodb-batch-get-item-empty-attribute-names-validation-precedence, step task#5 — BatchGetItem whose per-table KeysAndAttributes has an empty ExpressionAttributeNames; assert 400 ValidationException with exactly 'ExpressionAttributeNames must not be empty'.
5. Cause 4: fixture dynamodb-execute-statement-literal-number-out-of-range-reports-path, step task#9 — ExecuteStatement storing an out-of-range number; assert the message ends '... supported range under root.x', i.e. the attribute's document path rooted at 'root'. Re-check a nested attribute to confirm the path is composed, not hard-coded.
6. Re-replay each cluster's remaining members (affected lists above) — they share the message template, so the four edits must close them too.
7. All four causes must pass before closing.
