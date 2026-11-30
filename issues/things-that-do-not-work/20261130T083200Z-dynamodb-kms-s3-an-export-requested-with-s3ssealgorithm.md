Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: dynamodb__kms__s3.export-sse-algorithm-in-s3-header-spelling-rejected
Issue-Key: dynamodb__kms__s3.export-sse-algorithm-in-s3-header-spelling-rejected|run#37|AssertionError|assert not off_key, f"export objects not under the requested key (key: algorithm): {off_key!r}"
Issue-Commit: b6f1029511b52322eb5682b1207f3f91ebaf0b50

# dynamodb__kms__s3: an export requested with S3SseAlgorithm=KMS writes every S3 object under SSE-S3 (AES256), not the named customer key

> _Note: this issue was identified against the code base at commit `b6f1029511b52322eb5682b1207f3f91ebaf0b50`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ExportTableToPointInTime

## Description
Cause 1 of 1: ExportTableToPointInTime honours S3SseAlgorithm/S3SseKmsKeyId only in its own DescribeExport echo — the objects it actually writes to S3 are encrypted with SSE-S3 instead of the requested KMS key. Failing check: dynamodb__kms__s3.export-sse-algorithm-in-s3-header-spelling-rejected.

AWS: Smithy: ExportTableToPointInTimeInput.S3SseAlgorithm — "Type of encryption used on the bucket where export data will be stored. Valid values for S3SseAlgorithm are: AES256 - server-side encryption with Amazon S3 managed keys; KMS - server-side encryption with KMS managed keys"; ExportTableToPointInTimeInput.S3SseKmsKeyId — "The ID of the KMS managed key used to encrypt the S3 bucket where export data will be stored (if applicable)." So when an export is started with S3SseAlgorithm=KMS and S3SseKmsKeyId=<key ARN>, DynamoDB writes EVERY object of that export job — the _started marker, the gzipped data file(s) under data/, manifest-files.json, manifest-files.json.md5, manifest-summary.json and manifest-summary.json.md5 — with SSE-KMS under that key. A HeadObject on any of those keys therefore reports ServerSideEncryption "aws:kms" and SSEKMSKeyId equal to the ARN of the key named in the request.

Emulator: the export reaches COMPLETED and DescribeExport does report S3SseAlgorithm "KMS" with the requested key, but HeadObject on every object the job wrote reports ServerSideEncryption "AES256" and no SSEKMSKeyId — i.e. the bucket/SSE-S3 default was used and the request's S3SseAlgorithm/S3SseKmsKeyId were dropped on the write path. Replay output: `AssertionError: export objects not under the requested key (key: algorithm): {'<prefix>/AWSDynamoDB/<export-id>/_started': 'AES256', '<prefix>/AWSDynamoDB/<export-id>/data/<export-id>.json.gz': 'AES256', '<prefix>/AWSDynamoDB/<export-id>/manifest-files.json': 'AES256', '<prefix>/AWSDynamoDB/<export-id>/manifest-files.json.md5': 'AES256', '<prefix>/AWSDynamoDB/<export-id>/manifest-summary.json': 'AES256', '<prefix>/AWSDynamoDB/<export-id>/manifest-summary.json.md5': 'AES256'}` (the prefix and export id are per-run values; the invariant is that each listed object reports AES256 rather than aws:kms under the requested key).

Why: a client that exports table data under a customer-managed key to satisfy a key-ownership or key-policy requirement gets objects that are not under that key at all, while DescribeExport attests that they are. Key-policy denials, grant revocation and key disabling then have no effect on the exported data, so a tenant cannot revoke access to it; conversely any test that asserts the export is readable only via the CMK, or that reads the HeadObject SSEKMSKeyId to locate the key, diverges.

Fix: the ExportTableToPointInTime job writer — the component that puts the export's marker, data and manifest objects into S3 must propagate the request's S3SseAlgorithm (KMS -> SSE-KMS) and S3SseKmsKeyId onto every PutObject it issues, instead of writing with the bucket default; the request fields are already captured in export state since DescribeExport echoes them.

Related but not the same cause: open issue 20261127T132819Z-dynamodb-kms-s3-exporttabletopointintime-never-leaves-in-progress.md covers the export never leaving IN_PROGRESS and the S3SseAlgorithm enum refusal; both of those steps now pass in this replay and the failure has moved to the encryption of the written objects, which that issue does not describe.

Traces: dynamodb__kms__s3.export-sse-algorithm-in-s3-header-spelling-rejected.

## Evidence
Expected: after an export started with S3SseAlgorithm="KMS" and S3SseKmsKeyId=<CMK ARN> reaches ExportStatus COMPLETED, HeadObject on every object written under the export prefix reports ServerSideEncryption "aws:kms" and SSEKMSKeyId == the requested CMK ARN.
Actual: all six objects of the export report ServerSideEncryption "AES256" and no SSEKMSKeyId:
  AssertionError: export objects not under the requested key (key: algorithm): {'kms-export/AWSDynamoDB/<export-id>/_started': 'AES256', 'kms-export/AWSDynamoDB/<export-id>/data/<export-id>.json.gz': 'AES256', 'kms-export/AWSDynamoDB/<export-id>/manifest-files.json': 'AES256', 'kms-export/AWSDynamoDB/<export-id>/manifest-files.json.md5': 'AES256', 'kms-export/AWSDynamoDB/<export-id>/manifest-summary.json': 'AES256', 'kms-export/AWSDynamoDB/<export-id>/manifest-summary.json.md5': 'AES256'}
DescribeExport in the same run reported S3SseAlgorithm "KMS" and the matching S3SseKmsKeyId, so the divergence is between the echoed configuration and the objects actually written.

## Steps to Reproduce
1. kms:CreateKey -> symmetric customer-managed key; note its ARN.
2. s3:CreateBucket for a destination bucket (with LocationConstraint outside us-east-1).
3. dynamodb:CreateTable (PAY_PER_REQUEST, HASH key 'sku'), wait table_exists, then UpdateContinuousBackups with PointInTimeRecoveryEnabled=true and wait for PointInTimeRecoveryStatus ENABLED.
4. PutItem a few items.
5. ExportTableToPointInTime(TableArn=<table arn>, S3Bucket=<bucket>, S3Prefix='kms-export', ExportFormat='DYNAMODB_JSON', S3SseAlgorithm='KMS', S3SseKmsKeyId=<key ARN>).
6. Poll DescribeExport until ExportStatus != IN_PROGRESS; it reports COMPLETED with S3SseAlgorithm 'KMS' and the key.
7. ListObjectsV2 under 'kms-export/' and HeadObject each key — every object reports ServerSideEncryption 'AES256' with no SSEKMSKeyId, instead of 'aws:kms' with SSEKMSKeyId == <key ARN>.
