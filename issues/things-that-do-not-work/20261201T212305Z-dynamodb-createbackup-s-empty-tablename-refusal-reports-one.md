Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: dynamodb.create-backup-table-name-length-bounds-rejected
Issue-Shape-Id: com.amazonaws.dynamodb#DynamoDB_20120810
Issue-Key: dynamodb.create-backup-table-name-length-bounds-rejected|run#11|AssertionError|assert got == (
Issue-Commit: b68a7c5f18058292cbc0d45e6f2cf63d32e3605f

# dynamodb: CreateBackup's empty-TableName refusal reports one constraint at min 1 with an upper-cased member path instead of AWS's two table-name violations at 'tableName'

> _Note: this issue was identified against the code base at commit `b68a7c5f18058292cbc0d45e6f2cf63d32e3605f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateBackup

## Description
Cause 1 of 1: CreateBackup's ValidationException for an out-of-bounds TableName is built from the wrong rule and does not aggregate the violated constraints. Failing check: dynamodb.create-backup-table-name-length-bounds-rejected.

AWS: Smithy: CreateBackup.TableName -> TableArn, @required, @length min 1 max 1024 (so the model alone states only the 1..1024 bound). Recorded behavior: at runtime AWS validates CreateBackup's TableName against the DynamoDB table-name rule and reports EVERY violated constraint in ONE HTTP 400 ValidationException, with the member path rendered lower-camel ('tableName') and the offending value echoed and quoted. For an empty TableName the recorded refusal is ValidationException with message: "2 validation errors detected: Value '' at 'tableName' failed to satisfy constraint: Member must have length greater than or equal to 3; Value '' at 'tableName' failed to satisfy constraint: Member must satisfy regular expression pattern: [a-zA-Z0-9_.-]+". Fixed text of that message class: "<N> validation error(s) detected: ", then per violation "Value '<value>' at '<member>' failed to satisfy constraint: Member must have length greater than or equal to <min>" / "... Member must satisfy regular expression pattern: <pattern>", joined with "; ". Variable parts taken from the request and the rule: N (the number of violations found), <value> (the TableName sent, quoted even when empty), <member> ('tableName'), <min> (3 for the table-name rule) and <pattern> ([a-zA-Z0-9_.-]+). The 1024-maximum branch of the same check passes, so only the aggregation/empty-name path diverges.

Emulator: the same call answers ValidationException with "1 validation error detected: Value at 'TableName' failed to satisfy constraint: Member must have length greater than or equal to 1". Five divergences in one message: it counts 1 violation instead of 2; it omits the quoted "Value '<value>' " prefix entirely; it renders the member path as 'TableName' instead of 'tableName'; it applies the model's min 1 instead of the table-name minimum 3; and it never emits the regular-expression violation at all.

Why: a client that branches on, logs or surfaces the validation text sees a different violation count, a different member path (so it cannot match the member it sent), no echoed value, and a bound (1) that contradicts the real minimum (3) — an empty or 1-2 character table name is reported as violating a limit AWS does not enforce, and the pattern rule is reported as satisfied when AWS reports it violated.

Fix: CreateBackup's input validation and the shared DynamoDB ValidationException message builder — collect all violated constraints for a member before serializing, render the member path lower-camel, echo the quoted request value, and apply the table-name rule (length >= 3, pattern [a-zA-Z0-9_.-]+) to CreateBackup.TableName.

Traces: dynamodb.create-backup-table-name-length-bounds-rejected (the empty-TableName assertion; the 1025-character assertion before it already matches).

## Evidence
Check dynamodb.create-backup-table-name-length-bounds-rejected, assertion on the empty-TableName refusal:

Expected (recorded AWS): ('ValidationException', "2 validation errors detected: Value '' at 'tableName' failed to satisfy constraint: Member must have length greater than or equal to 3; Value '' at 'tableName' failed to satisfy constraint: Member must satisfy regular expression pattern: [a-zA-Z0-9_.-]+")

Actual (emulator): ('ValidationException', "1 validation error detected: Value at 'TableName' failed to satisfy constraint: Member must have length greater than or equal to 1")

AssertionError: an empty TableName answered ('ValidationException', "1 validation error detected: Value at 'TableName' failed to satisfy constraint: Member must have length greater than or equal to 1")

The preceding assertion in the same check — a 1025-character TableName refused with "1 validation error detected: Value '<1025 b's>' at 'tableName' failed to satisfy constraint: Member must have length less than or equal to 1024" — passed, so the error code and the max-length branch are correct and only the empty/short-name aggregation diverges.

## Steps to Reproduce
1. CreateTable a PAY_PER_REQUEST table with a single HASH key and wait for ACTIVE.
2. Call CreateBackup with TableName="" and BackupName="sim2real-empty", using a client with parameter_validation disabled so the request reaches the emulator.
3. Observe the returned error code and message.
   Expected: ValidationException, "2 validation errors detected: Value '' at 'tableName' failed to satisfy constraint: Member must have length greater than or equal to 3; Value '' at 'tableName' failed to satisfy constraint: Member must satisfy regular expression pattern: [a-zA-Z0-9_.-]+".
   Actual: ValidationException, "1 validation error detected: Value at 'TableName' failed to satisfy constraint: Member must have length greater than or equal to 1".
4. Replay: dynamodb.create-backup-table-name-length-bounds-rejected
