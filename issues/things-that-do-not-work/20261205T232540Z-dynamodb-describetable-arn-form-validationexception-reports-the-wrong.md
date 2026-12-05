Issue-Source: trace-sweep-divergence
Issue-Trace: dynamodbstreams-onyx-traj-table-arn-where-the-stream-arn-belongs
Issue-Step: task#2
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: dynamodbstreams-onyx-traj-table-arn-where-the-stream-arn-belongs
Issue-Shape-Id: com.amazonaws.dynamodbstreams#DynamoDBStreams_20120810
Issue-Key: dynamodb|DescribeTable|4xx->4xx|$.message
Issue-Commit: aa6a9223dbd7efe603614d23278af9f9819739db

# DynamoDB DescribeTable ARN-form ValidationException reports the wrong constraint clauses

> _Note: this issue was identified against the code base at commit `aa6a9223dbd7efe603614d23278af9f9819739db`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeTable

## Description
One cause.

Cause 1 of 1: when DescribeTable's TableName is an ARN whose resource portion is not a bare table resource (here a stream ARN of the form arn:<partition>:dynamodb:<region>:<account>:table/<table>/stream/<label> passed where a table ARN belongs), DynamoDB refuses it with a ValidationException whose constraint clause enumerates the full ARN-format rule. The emulator refuses with the same HTTP status and error class but substitutes its own, much shorter constraint clause, so the refusal reason a client reads is not AWS's.

AWS: recorded behavior only — the Smithy model constrains DescribeTable.TableName only by shape (DescribeTable.TableName -> com.amazonaws.dynamodb#TableArn, @required, @length min 1 max 1024; modeled errors InternalServerError / InvalidEndpointException / ResourceNotFoundException), so the ARN-form rule and its wording are not in the model and come from the recording. The recorded response is HTTP 400 with the awsJson1_0 ValidationException and the message
  "1 validation error detected: Value '<rejected value>' at 'tableName' failed to satisfy constraint: Valid ARN format is 'arn:<awsPartition>:<vendor>:<region>:<subscriber>:resourceType/resourceName', where Resource name must have length less than or equal to 255, Resource name must have length greater than or equal to 3, Resource name must satisfy regular expression pattern: [a-zA-Z0-9_.-]+"
Fixed text: everything except the rejected value — i.e. the prefix "1 validation error detected: Value '", the clause "' at 'tableName' failed to satisfy constraint: ", and the whole constraint sentence "Valid ARN format is 'arn:<awsPartition>:<vendor>:<region>:<subscriber>:resourceType/resourceName', where Resource name must have length less than or equal to 255, Resource name must have length greater than or equal to 3, Resource name must satisfy regular expression pattern: [a-zA-Z0-9_.-]+" (the angle-bracket tokens and the 255/3/pattern limits are literal text AWS emits, not substituted values). The only variable parts are the member path ('tableName', from the request member being validated) and the rejected value, echoed verbatim from the request.

Emulator: same HTTP 400 and same error class, but the constraint clause is replaced by "Table name of ARN must satisfy regular expression pattern: [a-zA-Z0-9_.-]+", giving
  "1 validation error detected: Value '<rejected value>' at 'tableName' failed to satisfy constraint: Table name of ARN must satisfy regular expression pattern: [a-zA-Z0-9_.-]+".
The prefix, the member path and the echoed value are correct; the ARN-format sentence and both resource-name length clauses are missing and an invented clause stands in their place.

Why: a client that reads the refusal reason — SDK error-message assertions, CLI output, support tooling, or code that matches on the documented constraint text to tell an ARN-shape rejection from a plain table-name-pattern rejection — sees a constraint that AWS never emits and loses the information that the value was rejected as a malformed *ARN* (resourceType/resourceName form plus the 3..255 resource-name bounds), not merely as a bad table name.

Fix: the DescribeTable input validation path for ARN-form TableName values — the validator that classifies an ARN-shaped TableName and renders its ValidationException message. The message template must be AWS's full ARN-format constraint sentence with only the member path and the rejected value substituted. Note the open issues "DynamoDB refusal messages diverge: missing detail clauses, wrong reason text and unrendered rejected values (5 causes)", "DynamoDB refusal messages report the wrong violation and drop AWS's validation prefix and value clauses (5 causes)" and "dynamodb: TagResource with another Region's table ARN answers the wrong ValidationException message" — they describe the same family of wording defects on other operations but none of them carries this step's replay key, so this cause is net-new and must be closed on its own.

Traces: dynamodbstreams-onyx-traj-table-arn-where-the-stream-arn-belongs#task#2 (replayed DescribeTable; expected 400 / actual 400, $.message value_mismatch).

## Evidence
Fixture dynamodbstreams-onyx-traj-table-arn-where-the-stream-arn-belongs, step task#2, operation DescribeTable (service dynamodb). Verdict: mismatch on $.message. Expected status 400, actual status 400 — only the message text diverges.

Expected (recorded AWS) $.message:
"1 validation error detected: Value 'arn:aws:dynamodb:us-west-2:000000000000:table/sim2real-probe-onyx-arn-reg-7bab9910/stream/2026-12-05T23:24:33.713' at 'tableName' failed to satisfy constraint: Valid ARN format is 'arn:<awsPartition>:<vendor>:<region>:<subscriber>:resourceType/resourceName', where Resource name must have length less than or equal to 255, Resource name must have length greater than or equal to 3, Resource name must satisfy regular expression pattern: [a-zA-Z0-9_.-]+"

Actual (emulator) $.message:
"1 validation error detected: Value 'arn:aws:dynamodb:us-west-2:000000000000:table/sim2real-probe-onyx-arn-reg-7bab9910/stream/2026-12-05T23:24:33.713' at 'tableName' failed to satisfy constraint: Table name of ARN must satisfy regular expression pattern: [a-zA-Z0-9_.-]+"

The table name and stream label in the quoted value are this recording's generated values, echoed from the request; the requirement is that the rejected request value be echoed verbatim and that the constraint sentence be AWS's fixed ARN-format text with its 255/3/pattern clauses.

Model evidence: smithy_query operation=DescribeTable on services/service-com-amazonaws-dynamodb-dynamodb-20120810 -> input {TableName: target TableArn, required, length 1..1024}; smithy_query shape=TableArn -> string, length 1..1024, no @pattern. The ARN-form rule is therefore recorded behavior only.

## Steps to Reproduce
1. Clone the repo and boot the emulator built from it.
2. Replay fixture dynamodbstreams-onyx-traj-table-arn-where-the-stream-arn-belongs, step task#2: call DynamoDB DescribeTable with TableName set to a DynamoDB *stream* ARN (arn:aws:dynamodb:<region>:<account>:table/<table>/stream/<label>) rather than a table ARN.
3. Observe HTTP 400 with a ValidationException whose message ends "failed to satisfy constraint: Table name of ARN must satisfy regular expression pattern: [a-zA-Z0-9_.-]+".
4. AWS instead ends the message "failed to satisfy constraint: Valid ARN format is 'arn:<awsPartition>:<vendor>:<region>:<subscriber>:resourceType/resourceName', where Resource name must have length less than or equal to 255, Resource name must have length greater than or equal to 3, Resource name must satisfy regular expression pattern: [a-zA-Z0-9_.-]+", with the same echoed request value and the same 'tableName' member path.
