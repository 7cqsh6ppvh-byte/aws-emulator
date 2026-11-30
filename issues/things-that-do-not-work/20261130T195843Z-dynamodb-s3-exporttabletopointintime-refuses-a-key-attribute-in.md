Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: dynamodb__s3.filtered-export-key-attribute-in-filter-beside-key-condition-rejected
Issue-Key: dynamodb__s3.filtered-export-key-attribute-in-filter-beside-key-condition-rejected|run#19|AssertionError|assert refused == (
Issue-Commit: 1f60444ea2054abf0b059236db9be52c89080c5e

# dynamodb__s3: ExportTableToPointInTime refuses a key attribute in FilterExpression with the Query/Scan wording instead of the export-specific ValidationException message

> _Note: this issue was identified against the code base at commit `1f60444ea2054abf0b059236db9be52c89080c5e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ExportTableToPointInTime

## Description
Cause 1 of 1: the refusal for a primary-key attribute named in a filtered export's FilterExpression carries the wrong message text.

AWS: ExportTableToPointInTime with a FilterSpecification that has a KeyConditionExpression and whose FilterExpression names a primary-key attribute of the table is refused with error code `ValidationException` (HTTP 400; ValidationException is a DynamoDB common error, so it is not listed among the modeled errors of ExportTableToPointInTime — Smithy lists only ExportConflictException, InvalidExportTimeException, LimitExceededException, PointInTimeRecoveryUnavailableException, TableNotFoundException and InternalServerError), and the message is:

  Invalid Request: Invalid FilterExpression: key attributes are not allowed in the filter expression when a KeyConditionExpression is present: <attribute name>

Everything up to and including the final colon is fixed text; the trailing value is the offending key attribute name taken from the request's FilterExpression/ExpressionAttributeNames. Recorded behavior only for the exact sentence (it is prose, not modeled); the recording shows this message and no export being created.

Emulator: the call IS refused with `ValidationException`, but the message is the Query/Scan FilterExpression refusal instead:

  Filter Expression can only contain non-primary key attributes: Primary key attribute: order

That is the sentence DynamoDB uses for Query/Scan, not for a filtered export, and it omits the `Invalid Request: Invalid FilterExpression: ...` framing and the `when a KeyConditionExpression is present` clause.

Why: a client that classifies export failures by message text (or surfaces it to an operator) sees a sentence that names the wrong API surface and the wrong rule. The error code is right, so the divergence is invisible to a code-only check and only bites on the message.

Fix: the ExportTableToPointInTime handler's FilterSpecification validation — it must emit the export-specific ValidationException sentence with the offending key attribute name appended, rather than reusing the Query/Scan filter-expression message.

Traces: dynamodb__s3.filtered-export-key-attribute-in-filter-beside-key-condition-rejected.

## Evidence
Request: ExportTableToPointInTime(TableArn=<table>, S3Bucket=<bucket>, ExportFormat="DYNAMODB_JSON", FilterSpecification={KeyConditionExpression:"#t = :t", FilterExpression:"#o = :o", ExpressionAttributeNames:{"#t":"tenant","#o":"order"}, ExpressionAttributeValues:{":t":{"S":"acme"},":o":{"S":"o-1"}}}) on a table keyed (tenant HASH, order RANGE).

Expected (AWS): ("ValidationException", "Invalid Request: Invalid FilterExpression: key attributes are not allowed in the filter expression when a KeyConditionExpression is present: order").

Actual (emulator): ("ValidationException", "Filter Expression can only contain non-primary key attributes: Primary key attribute: order").

  AssertionError: a key attribute in the filter beside a key condition was refused with ('ValidationException', 'Filter Expression can only contain non-primary key attributes: Primary key attribute: order')

(check_dynamodb__s3_filtered_export_key_attribute_in_filter_beside_key_condition_rejected.py line 175)

## Steps to Reproduce
1. Create a DynamoDB table with a composite key (e.g. HASH "tenant", RANGE "order") and enable point-in-time recovery.
2. Create an S3 bucket in the same region.
3. Call ExportTableToPointInTime with FilterSpecification.KeyConditionExpression naming the hash key and FilterSpecification.FilterExpression naming the RANGE key attribute.
4. Compare the returned Error Code and Message with the AWS wording above; the code matches, the message does not.
5. ListExports on the table — no export must have been created (this part holds).
