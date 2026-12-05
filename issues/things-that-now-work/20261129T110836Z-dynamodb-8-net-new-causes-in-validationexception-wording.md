Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: dynamodb.create-table-lsi-projection-type-outside-enum-rejected dynamodb.delete-item-lowercase-conditional-operator-rejected dynamodb.update-table-vector-index-unknown-distance-function-rejected dynamodb.vector-index-unlisted-distance-function-rejected dynamodb.update-item-add-delete-operand-type-rejects-list-and-string dynamodb.update-item-delete-string-operand-on-absent-item dynamodb.update-item-delete-list-operand-rejected dynamodb.create-backup-table-name-length-bounds-rejected dynamodb.execute-statement-next-token-over-32768-rejected dynamodb.delete-table-arn-over-1024-chars-rejected dynamodb.describe-contributor-insights-index-name-length-bounds-rejected dynamodb.describe-import-arn-outside-length-bounds-rejected-as-invalid dynamodb.list-tags-of-resource-arn-length-bounds-rejected dynamodb.transact-write-items-update-table-name-over-1024-rejected
Issue-Shape-Id: com.amazonaws.dynamodb#DynamoDB_20120810
Issue-Key: dynamodb.create-table-lsi-projection-type-outside-enum-rejected|run#6|AssertionError|assert got == (
Issue-Key: dynamodb.delete-item-lowercase-conditional-operator-rejected|run#10|AssertionError|assert got == (
Issue-Key: dynamodb.update-table-vector-index-unknown-distance-function-rejected|run#12|AssertionError|assert got == (
Issue-Key: dynamodb.vector-index-unlisted-distance-function-rejected|run#8|AssertionError|assert got == want, f"an unlisted distance function gave {got!r}, expected {want!r}"
Issue-Key: dynamodb|UpdateItem|ValidationException
Issue-Key: dynamodb.update-item-delete-list-operand-rejected|run#12|AssertionError|assert got == _LIST_OPERAND, f"DELETE with a list operand answered {got!r}"
Issue-Key: dynamodb.create-backup-table-name-length-bounds-rejected|run#9|AssertionError|assert got == (
Issue-Key: dynamodb.execute-statement-next-token-over-32768-rejected|run#17|AssertionError|assert got[0] == want[0] and got == want, (
Issue-Key: dynamodb.delete-table-arn-over-1024-chars-rejected|run#17|AssertionError|assert message.endswith(
Issue-Key: dynamodb.describe-contributor-insights-index-name-length-bounds-rejected|run#13|AssertionError|assert got == (
Issue-Key: dynamodb.describe-import-arn-outside-length-bounds-rejected-as-invalid|run#10|AssertionError|assert got == _INVALID, f"a 1025-character import ARN was answered {got!r}"
Issue-Key: dynamodb.list-tags-of-resource-arn-length-bounds-rejected|run#9|AssertionError|assert got == (
Issue-Key: dynamodb.transact-write-items-update-table-name-over-1024-rejected|run#10|AssertionError|assert got[0] == want[0] and got == want, (
Issue-Commit: 2be4f5ca0893d88ecbca6ce7a9100715afe86670

# DynamoDB: 8 net-new causes in ValidationException wording — missing '1 validation error detected' prefix, wrong enum set and typeSet, abbreviated values, 1-based TransactItems paths, wrong per-operation messages

> _Note: this issue was identified against the code base at commit `2be4f5ca0893d88ecbca6ce7a9100715afe86670`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DeleteItem/CreateTable/UpdateItem/UpdateTable/CreateBackup/ExecuteStatement/DeleteTable/DescribeContributorInsights/DescribeImport/ListTagsOfResource/TransactWriteItems

## Description
Eight net-new root causes in how the DynamoDB emulator words its refusals, all grounded in failing checks listed under `### dynamodb` and none of them marked ALREADY FILED or OWNED. Related but distinct open issue: 20261111T170613Z-dynamodb-non-constraint-validationexception-messages-are-wrapped-in.md covers NON-constraint messages that are wrongly wrapped in the '1 validation error detected' envelope; Cause 1 here is the opposite direction (genuine constraint violations served WITHOUT the envelope) and is not covered by it.

=== Cause 1 of 8: constraint violations are served without the '1 validation error detected: ' envelope (and one enum set is wrong) ===
AWS: a modeled constraint violation is reported as ValidationException whose message is '<n> validation error(s) detected: Value '<value>' at '<memberPath>' failed to satisfy constraint: <rule>'. The fixed parts are the envelope and 'failed to satisfy constraint: Member must satisfy enum value set: [...]'; the value, the member path and the enum members come from the request and the model. Smithy: ProjectionType = [ALL, KEYS_ONLY, INCLUDE]; ConditionalOperator = [AND, OR]; the vector-index distance function enum = [DOT_PRODUCT, COSINE, EUCLIDEAN].
Emulator: the envelope is missing on these paths — it answers ValidationException "Value 'KEYS' at 'localSecondaryIndexes.1.member.projection.projectionType' failed to satisfy constraint: Member must satisfy enum value set: [ALL, KEYS_ONLY, INCLUDE]", "Value 'and' at 'conditionalOperator' failed to satisfy constraint: Member must satisfy enum value set: [ALL, OR]", "Value 'MANHATTAN' at 'vectorIndexUpdates.1.member.create.distanceFunction' ..." and "Value 'MANHATTAN' at 'vectorIndexes.1.member.distanceFunction' ...", each without the leading '1 validation error detected: '. Independently, the ConditionalOperator enum it reports is [ALL, OR] where the model (and AWS) says [AND, OR].
Why: clients and tests that match on the AWS envelope (or that parse the listed enum members to build a retry/repair) see a message AWS never sends, and the ConditionalOperator list names a value, ALL, that the API does not accept.
Fix: the shared constraint-violation serializer in the DynamoDB validation layer, plus the enum member list used for ConditionalOperator.
Traces: dynamodb.create-table-lsi-projection-type-outside-enum-rejected, dynamodb.delete-item-lowercase-conditional-operator-rejected, dynamodb.update-table-vector-index-unknown-distance-function-rejected, dynamodb.vector-index-unlisted-distance-function-rejected.

=== Cause 2 of 8: UpdateExpression operand-type refusals use the wrong operand-type case and the wrong typeSet ===
AWS: an operand of the wrong type for ADD/DELETE is refused with ValidationException '1 validation error detected: Invalid UpdateExpression: Incorrect operand type for operator or function; operator: <OP>, operand type: <TYPE>, typeSet: <SET>'. The type is rendered in upper case (STRING, LIST), and for a DELETE whose operand is a STRING, AWS names typeSet ALLOWED_FOR_ADD_OPERAND; for a DELETE whose operand is a LIST it names ALLOWED_FOR_DELETE_OPERAND. Fixed text apart from operator, operand type and typeSet, which follow the request.
Emulator: it renders the operand type in mixed case ('String', 'List') and always names typeSet ALLOWED_FOR_DELETE_OPERAND for a DELETE, so a DELETE with a string operand comes back as '... operator: DELETE, operand type: String, typeSet: ALLOWED_FOR_DELETE_OPERAND' where AWS says '... operand type: STRING, typeSet: ALLOWED_FOR_ADD_OPERAND', and a DELETE with a list operand differs only in the case of 'List'.
Why: a client that matches the documented message (or shows it to a user) cannot recognize the error class, and the typeSet it is told to consult is the wrong one.
Fix: the UpdateExpression operand-type diagnostic in the UpdateItem expression validation.
Traces: dynamodb.update-item-add-delete-operand-type-rejects-list-and-string, dynamodb.update-item-delete-string-operand-on-absent-item, dynamodb.update-item-delete-list-operand-rejected.

=== Cause 3 of 8: long request values are abbreviated inside validation messages instead of echoed verbatim ===
AWS: the constraint message echoes the offending value in full — CreateBackup with a 1025-character TableName answers "1 validation error detected: Value '<the full 1025 characters>' at 'tableName' failed to satisfy constraint: Member must have length less than or equal to 1024", and ExecuteStatement with a 32769-character NextToken answers the same shape at 'nextToken' with 'less than or equal to 32768'.
Emulator: the envelope, member path and rule are right but the echoed value is replaced by an abbreviation of the form "<leading characters>... [<n> bytes]" (seen as "Value 'bbbb…... [1025 bytes]' at 'tableName' ..." and, within the first 300 characters of the NextToken refusal, "Value 'ZZZZ…... [327"), so the message never matches AWS. Hypothesis: a value-shortening helper in the message formatter is applied before the message is serialized.
Why: clients and tests that compare the refusal message byte-for-byte, or that recover the rejected value from it, get a value that was never sent.
Fix: the value-rendering step of the constraint-violation message builder in the DynamoDB validation layer.
Traces: dynamodb.create-backup-table-name-length-bounds-rejected, dynamodb.execute-statement-next-token-over-32768-rejected.

=== Cause 4 of 8: DeleteTable applies the table-name rules instead of the 1024 bound to an over-long TableName ===
AWS: DeleteTable's TableName accepts a name or an ARN of at most 1024 characters. At 1025 characters the refusal is exactly the length rule: ValidationException "1 validation error detected: Value '<value>' at 'tableName' failed to satisfy constraint: Member must have length less than or equal to 1024". (Only once inside the 1024 bound does the ARN-form rule apply, with '... Table name of ARN must have length less than or equal to 255'.)
Emulator: the 1025-character value is refused with a message whose tail is '...gth less than or equal to 255, Resource name must have length greater than or equal to 3, Resource name must satisfy regular expression pattern: [a-zA-Z0-9_.-]+' — the resource-name rules are reported instead of the 1024-character length bound, and several rules are packed into one message.
Why: the client is told its name is too long at 255 and malformed, rather than that it exceeded the parameter's 1024-character bound, so the correction it derives is wrong.
Fix: ordering/selection of the TableName validators in the DeleteTable handler's validation (the length bound must be evaluated and reported first).
Traces: dynamodb.delete-table-arn-over-1024-chars-rejected.

=== Cause 5 of 8: DescribeContributorInsights reports the generic constraint message for an out-of-range IndexName ===
AWS: an IndexName shorter than 3 or longer than 255 characters is refused with ValidationException 'IndexName must be at least 3 characters long and at most 255 characters long' — fixed text, no echoed value, for both ends of the range.
Emulator: it answers the generic envelope instead: "1 validation error detected: Value '<the 256-character name>' at 'indexName' failed to satisfy constraint: Member must have length less than or equal to 255".
Why: a client matching the documented operation-specific message does not recognize the refusal, and the short-name end of the range is reported differently from AWS too.
Fix: IndexName validation in the DescribeContributorInsights handler.
Traces: dynamodb.describe-contributor-insights-index-name-length-bounds-rejected.

=== Cause 6 of 8: DescribeImport's invalid-ARN refusal carries the wrong message ===
AWS: an ImportArn outside the modeled length bounds (36 or 1025 characters) is refused not by length but as an invalid ARN: ValidationException 'Invalid Import ARN' — fixed text, nothing echoed. (A well-formed ARN of an import that never ran gives ImportNotFoundException 'Import not found: Import with arn: <arn> doesn't exist'.)
Emulator: it answers ValidationException 'Invalid ImportArn: Invalid ImportArn provided as input <the ARN as sent>' — a different, doubled wording that echoes the input.
Why: a client branching on the message (and tests pinned to it) cannot match the refusal; the member name 'ImportArn' leaks where AWS names the concept.
Fix: the ImportArn parsing/validation message in the DescribeImport handler.
Traces: dynamodb.describe-import-arn-outside-length-bounds-rejected-as-invalid.

=== Cause 7 of 8: ListTagsOfResource refuses an over-long ResourceArn with the wrong message ===
AWS: a ResourceArn padded past the DynamoDB ARN form (1283 and 1284 characters here) is refused with ValidationException 'One or more parameter values were invalid: Provided Arn is not a DynamoDB resource arn: <arn>' (fixed text plus the ARN as sent), and an empty one with 'One or more parameter values were invalid: ARNs must start with 'arn:': '.
Emulator: it answers ValidationException with a different message (1339 characters for a 1283-character ARN, where the AWS message would be the 88-character prefix plus the ARN) — the ARN-form rule is not the one reported.
Why: a client is told its ARN broke a length constraint rather than that it is not a DynamoDB resource ARN, which is the diagnosis AWS gives for the same input.
Fix: ResourceArn validation in the ListTagsOfResource handler.
Traces: dynamodb.list-tags-of-resource-arn-length-bounds-rejected.

=== Cause 8 of 8: TransactWriteItems validation paths number TransactItems from 1 instead of 0 ===
AWS: a constraint violation inside TransactItems names the slot by its zero-based index — for the first item: '1 validation error detected: Value at 'TransactItems.0.member.Update.TableName' failed to satisfy constraint: Member must have length less than or equal to 1024'. The fixed text is the envelope and the rule; the path's index and the member names come from the request.
Emulator: the same request is refused with 'TransactItems.1.member.Update.TableName', i.e. the index is one-based (the already-filed Get variant in 20261127T132819Z-dynamodb-if-not-exists-arithmetic-message-an-mrsc.md shows the same off-by-one on TransactGetItems; this Update path is not covered by it).
Why: a client that uses the member path to point at the offending slot of its transaction blames the wrong item — and for a single-item transaction it names a slot that does not exist.
Fix: the member-path construction for list members in the TransactWriteItems request validation.
Traces: dynamodb.transact-write-items-update-table-name-over-1024-rejected.

## Evidence
Cause 1: expected "1 validation error detected: Value 'and' at 'conditionalOperator' failed to satisfy constraint: Member must satisfy enum value set: [AND, OR]"; got ('ValidationException', "Value 'and' at 'conditionalOperator' failed to satisfy constraint: Member must satisfy enum value set: [ALL, OR]"). Same missing envelope on "Value 'KEYS' at 'localSecondaryIndexes.1.member.projection.projectionType' ...", "Value 'MANHATTAN' at 'vectorIndexUpdates.1.member.create.distanceFunction' ..." and "Value 'MANHATTAN' at 'vectorIndexes.1.member.distanceFunction' ..." (the last reported verbatim as: expected "1 validation error detected: Value 'MANHATTAN' ...", got the same text without the prefix).
Cause 2: expected ('ValidationException', '1 validation error detected: Invalid UpdateExpression: Incorrect operand type for operator or function; operator: DELETE, operand type: STRING, typeSet: ALLOWED_FOR_ADD_OPERAND'); got ('ValidationException', '1 validation error detected: Invalid UpdateExpression: Incorrect operand type for operator or function; operator: DELETE, operand type: String, typeSet: ALLOWED_FOR_DELETE_OPERAND'). For the list operand, expected '... operand type: LIST, typeSet: ALLOWED_FOR_DELETE_OPERAND', got '... operand type: List, ...'.
Cause 3: 'a 1025-character TableName answered (ValidationException, "1 validation error detected: Value \'bbbb...... [1025 bytes]\' at \'tableName\' failed to satisfy constraint: Member must have length less than or equal to 1024")'; '32769-character NextToken: expected ValidationException with the length message, got ValidationException: "1 validation error detected: Value \'ZZZZ...ZZZZ... [327"'.
Cause 4: "a 1024-character TableName gave the message ending 'gth less than or equal to 255, Resource name must have length greater than or equal to 3, Resource name must satisfy regular expression pattern: [a-zA-Z0-9_.-]+'" where the assertion under test was the 1025-character case expecting '... Member must have length less than or equal to 1024'.
Cause 5: expected ('ValidationException', 'IndexName must be at least 3 characters long and at most 255 characters long'); got ('ValidationException', "1 validation error detected: Value 'xxx…(256)' at 'indexName' failed to satisfy constraint: Member must have length less than or equal to 255").
Cause 6: expected ('ValidationException', 'Invalid Import ARN'); got ('ValidationException', 'Invalid ImportArn: Invalid ImportArn provided as input arn:aws:dynamodb:<region>:<account>:table/<table>/import/000…').
Cause 7: expected ('ValidationException', 'One or more parameter values were invalid: Provided Arn is not a DynamoDB resource arn: <arn>'); got 'a 1283-character ResourceArn answered ValidationException with a 1339-character message'.
Cause 8: expected "1 validation error detected: Value at 'TransactItems.0.member.Update.TableName' failed to satisfy constraint: Member must have length less than or equal to 1024"; got the same message with 'TransactItems.1.member.Update.TableName'.

## Steps to Reproduce
Boot the emulator and replay the dynamodb checks in trace_ids. Per cause:
1. CreateTable with an LSI Projection.ProjectionType='KEYS'; DeleteItem with ConditionalOperator='and'; CreateTable with VectorIndexes[0].DistanceFunction='MANHATTAN'; UpdateTable with VectorIndexUpdates[0].Create.DistanceFunction='MANHATTAN'. Compare each message with the AWS envelope and enum list.
2. UpdateItem with UpdateExpression='DELETE finishes :gone' and ExpressionAttributeValues={':gone': {'S': 'brass'}} (then {'L': [...]}) against a stored string set.
3. CreateBackup with TableName='b'*1025; ExecuteStatement with NextToken='Z'*32769.
4. DeleteTable with TableName = a table ARN padded to exactly 1025 characters.
5. DescribeContributorInsights with IndexName='x'*256 (and 'ix').
6. DescribeImport with ImportArn 1025 characters long, and with a 36-character value (parameter validation disabled).
7. ListTagsOfResource with the table's ARN padded to 1283 characters, and with ''.
8. TransactWriteItems with a single Update whose TableName is 'q'*1025, and read the member path in the message.
