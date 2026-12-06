Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: dynamodb__logs__s3.import-duplicate-keys-collapse-to-one-item-without-error-or-log dynamodb__logs__s3.import-with-undefined-sort-key-attribute-rejected
Issue-Key: dynamodb__logs__s3.import-duplicate-keys-collapse-to-one-item-without-error-or-log|run#29|AssertionError|assert time.monotonic() < log_deadline, (
Issue-Key: dynamodb__logs__s3.import-with-undefined-sort-key-attribute-rejected|run#37|AssertionError|assert time.monotonic() < log_deadline, (
Issue-Commit: d59673d969f06205cf1f2c0c6245919f6667afcb

# dynamodb__logs__s3: the import job's CloudWatch Logs records are an emulator JSON envelope, not AWS's record form — the start line is unrecognisable and a clean import also emits a completion record

> _Note: this issue was identified against the code base at commit `d59673d969f06205cf1f2c0c6245919f6667afcb`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ImportTable

## Description
Two net-new causes in the CloudWatch Logs publication of a DynamoDB table import. Both are in the same emitter but are separate defects and must both be closed. Context: 20261127T132819Z-dynamodb-logs-s3-importtable-publishes-nothing-to-the.md is RESOLVED and did land a per-import log stream, so this is not that gap; what it published has the wrong record form. It is not a REOPENS either: nothing here is refused — every call answers 2xx and the import itself completes correctly (ImportStatus COMPLETED, ProcessedItemCount/ImportedItemCount/ErrorCount all as AWS reports them), only the log records diverge.

Cause 1 of 2: the import's start record is a JSON status envelope instead of AWS's start line.
AWS: recorded behavior only — the Smithy model says nothing about the log record form (ImportTable's input is ClientToken/S3BucketSource/InputFormat/InputFormatOptions/InputCompressionType/TableCreationParameters and its output is ImportTableDescription; no member describes a log record), and AWS's S3 import documentation does not publish it either. The recording pins it: when an import starts, the import's log stream in /aws-dynamodb/imports carries one event whose `message` is exactly the single line `Starting to import data for <ImportArn>` — fixed text `Starting to import data for ` followed by one variable part, the ImportArn the ImportTable response returned for this import (`<table arn>/import/<import id>`). It is a bare sentence, not JSON, and the whole message equals that line (the checks test `message == start_line`, not containment).
Emulator: the stream's first event's message is a JSON object instead — `{"eventType":"IMPORT_STARTED","message":"Import started","importArn":"<arn>","importId":"<id>","tableName":...,"tableArn":...,"importStatus":"IN_PROGRESS","startTime":...,"inputFormat":"DYNAMODB_JSON","inputCompressionType":"NONE","s3Bucket":...,"s3KeyPrefix":...}`. No event in the group ever equals the AWS start line, so both checks poll their start-event precondition to its deadline and fail.
Why: the import log group is the only place an operator (or any log-driven automation: a metric filter, a subscription filter, a log-insights query, a human grep) can see that an import began and which rows it dropped. Anything matching AWS's record text finds nothing, and anything parsing the emulator's JSON would break against real AWS. The start record is also the delivery-lag reference the absence assertions are measured against, so its absence blocks every later statement about the group.
Fix: the ImportTable handler's CloudWatch Logs publication — the record the import task writes when it begins must be AWS's plain-text line, not a serialised status structure.
Traces: dynamodb__logs__s3.import-duplicate-keys-collapse-to-one-item-without-error-or-log, dynamodb__logs__s3.import-with-undefined-sort-key-attribute-rejected.

Cause 2 of 2: an import that ends COMPLETED with no item errors additionally emits a completion record AWS does not write to the group.
AWS: recorded behavior only. For an import that ends COMPLETED with ErrorCount 0, the import's log stream holds ONLY the start line — nothing else, held past the import's end for three times the measured delivery lag of the start record (floor 10 s), read both through the group and stream by stream. The terminal status, the end time and the tallies are reported by DescribeImport, not by a log record. Per-row records exist only for source rows the import could not apply; a duplicate partition key that overwrites an earlier row is NOT such a row (it is counted in ImportedItemCount, never in ErrorCount), so it adds no record.
Emulator: a second event is written, `{"eventType":"IMPORT_COMPLETED","message":"Import completed","importArn":...,"importStatus":"COMPLETED","endTime":...,"processedItemCount":4,"importedItemCount":4,"errorCount":0,"processedSizeBytes":213}` — so the group holds two events where AWS holds one, and the extra one is a status structure rather than any AWS record.
Why: a client that reads the import group to decide whether anything went wrong sees an unexpected record per import. A consumer counting records, or alarming on "any event beyond the start line", reports a problem on every clean import against the emulator and misses real ones against AWS.
Fix: the ImportTable handler's CloudWatch Logs publication — a successful import must not write a terminal/status record into the import's log group; the only records are the start line and one per source row the import could not apply.
Traces: dynamodb__logs__s3.import-duplicate-keys-collapse-to-one-item-without-error-or-log (the check that holds the absence window past the import's end).

## Evidence
Check dynamodb__logs__s3.import-duplicate-keys-collapse-to-one-item-without-error-or-log (mismatch), AssertionError at the start-event precondition:
`the import's start event never reached /aws-dynamodb/imports; its events are [{... 'message': '{"eventType":"IMPORT_STARTED","message":"Import started","importArn":"arn:aws:dynamodb:us-west-2:<account>:table/<table>/import/<import id>",...,"importStatus":"IN_PROGRESS",...}'}, {... 'message': '{"eventType":"IMPORT_COMPLETED","message":"Import completed",...,"importStatus":"COMPLETED","processedItemCount":4,"importedItemCount":4,"errorCount":0,...}'}]`

Check dynamodb__logs__s3.import-with-undefined-sort-key-attribute-rejected (mismatch), same precondition:
`the accepted import's start event never reached /aws-dynamodb/imports: ['{"eventType":"IMPORT_STARTED",...}', '{"eventType":"IMPORT_COMPLETED",...}']`

Expected (AWS): the group holds exactly one event for this import, message == `Starting to import data for <ImportArn>` (fixed text `Starting to import data for ` + the ImportArn the ImportTable response returned), and NO further event once the import has ended COMPLETED with ErrorCount 0.
Actual (emulator): two events, both JSON status envelopes (`IMPORT_STARTED`, `IMPORT_COMPLETED`); no event equals the AWS start line.
Everything else in both checks matched: ImportArn is shaped `<table arn>/import/<id>`, the import reaches COMPLETED, (ProcessedItemCount, ImportedItemCount, ErrorCount) == (4, 4, 0) with the duplicate key collapsed to one item, the undefined-sort-key ImportTable is refused ValidationException `Invalid KeySchema: Some index key attribute have no definition`, and ListImports lists only the accepted import.

## Steps to Reproduce
1. Create the CloudWatch Logs group /aws-dynamodb/imports (if the emulator does not already own it).
2. Create an S3 bucket and PutObject a DYNAMODB_JSON newline-delimited source under prefix `src/` holding four rows over two partition keys — three sharing key `dup` and one key `solo`.
3. Call dynamodb ImportTable with S3BucketSource {S3Bucket: that bucket, S3KeyPrefix: "src/"}, InputFormat DYNAMODB_JSON, TableCreationParameters keyed by `pk` (HASH, S), BillingMode PAY_PER_REQUEST. Keep the returned ImportArn.
4. Poll DescribeImport until ImportStatus leaves IN_PROGRESS; it reaches COMPLETED with (4, 4, 0).
5. FilterLogEvents on /aws-dynamodb/imports for the stream(s) whose name carries the import id, and also GetLogEvents stream by stream.
   Observed: two events, `{"eventType":"IMPORT_STARTED",...}` and `{"eventType":"IMPORT_COMPLETED",...}`.
   Expected: one event whose message is exactly `Starting to import data for <the ImportArn from step 3>`, and nothing more once the import has ended.
6. Repeat with a key schema naming a sort key `sk` absent from AttributeDefinitions (refused ValidationException), then the corrected definitions, and read the accepted import's stream — same divergence.
