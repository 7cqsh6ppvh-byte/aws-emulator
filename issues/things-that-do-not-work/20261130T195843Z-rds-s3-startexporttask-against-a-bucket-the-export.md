Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: rds__s3.rds-export-task-wrong-bucket-negative
Issue-Key: rds__s3.rds-export-task-wrong-bucket-negative|_start_export_task_expect_error#11|Timeout|time.sleep(interval_s)
Issue-Commit: 1f60444ea2054abf0b059236db9be52c89080c5e

# rds__s3: StartExportTask against a bucket the export role has no grant on never produces the IamRoleMissingPermissions refusal, and the check never completes

> _Note: this issue was identified against the code base at commit `1f60444ea2054abf0b059236db9be52c89080c5e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StartExportTask

## Description
Cause 1 of 1: the RDS snapshot-export permission probe never yields a verdict — neither the refusal for the unauthorized bucket nor the acceptance for the authorized one is produced inside the harness deadline.

AWS: StartExportTask validates the supplied IamRoleArn against the target bucket before starting work. When the role's policy grants nothing on that bucket, the call is refused with error code `IamRoleMissingPermissions` (Smithy: rds StartExportTask errors include IamRoleMissingPermissionsFault with awsQueryError code `IamRoleMissingPermissions`, HTTP 400) and the message

  The IAM role <role arn> isn't authorized to call s3:GetBucketLocation on the S3 bucket <bucket name>.

where `The IAM role `, ` isn't authorized to call s3:GetBucketLocation on the S3 bucket ` and the trailing `.` are fixed text and the role ARN and bucket name come from the request; nothing is written under `<ExportTaskIdentifier>/` in that bucket. The same role, snapshot and KMS key targeting the bucket it IS granted on is accepted and DescribeExportTasks reports Status STARTING / IN_PROGRESS / COMPLETE.

Emulator: the check never reaches an assertion — it is killed by the harness with `Check timed out after 60.0s`. The snapshot-export flow (create snapshot, create KMS key, create the scoped role, StartExportTask) does not progress to the point where either the refusal or the acceptance can be read, so no status, error code or message is produced for either leg.

Why: a client cannot test or rely on RDS's pre-flight role check. Against AWS a mis-scoped export role fails fast with a precise, actionable code and message; against the emulator the call simply never resolves, so an export pipeline neither starts nor reports why.

Why this is not already covered: open issue 20261122T005804Z-rds-s3-4-net-new-causes-in-snapshot.md owns the other eight rds__s3 snapshot-export checks that time out the same way, and 20261125T230334Z-rds-s3-2-net-new-causes-addroletodbcluster-answers.md owns another rds__s3 cause; neither carries this check's replay key, so this check would be closed unrun.

Fix: the RDS StartExportTask handler — its IAM-role/bucket authorization probe (and the snapshot/KMS prerequisites it depends on) must resolve and return either IamRoleMissingPermissions with the wording above or an accepted export task described by DescribeExportTasks.

Traces: rds__s3.rds-export-task-wrong-bucket-negative.

## Evidence
Expected (AWS), negative leg: StartExportTask(ExportTaskIdentifier=<id>, SourceArn=<snapshot arn>, S3BucketName=<bucket the role has no grant on>, IamRoleArn=<scoped role>, KmsKeyId=<key>) is refused with Code "IamRoleMissingPermissions" and Message "The IAM role <role arn> isn't authorized to call s3:GetBucketLocation on the S3 bucket <bucket>.", and ListObjectsV2 under "<id>/" in that bucket returns nothing.
Expected positive leg: the same call against the granted bucket returns Status in (STARTING, IN_PROGRESS, COMPLETE) and DescribeExportTasks(ExportTaskIdentifier=<id>) reports the same.

Actual (emulator): no verdict at all. The suite reports:

  [mismatch] rds__s3.rds-export-task-wrong-bucket-negative
  Error: Check timed out after 60.0s

## Steps to Reproduce
1. Create two S3 buckets (A = authorized, B = unauthorized) and a KMS key.
2. Create a DB snapshot and wait for it to be available.
3. Create an export IAM role whose policy grants the S3 export actions on bucket A's ARN only (and kms use on the key).
4. rds.StartExportTask(ExportTaskIdentifier=<id1>, SourceArn=<snapshot arn>, S3BucketName=B, IamRoleArn=<role>, KmsKeyId=<key>) — expect Code IamRoleMissingPermissions and the s3:GetBucketLocation message naming the role ARN and bucket B.
5. ListObjectsV2(Bucket=B, Prefix="<id1>/") — expect no objects.
6. rds.StartExportTask with the same inputs but S3BucketName=A — expect acceptance, then DescribeExportTasks(ExportTaskIdentifier=<id2>) reporting STARTING/IN_PROGRESS/COMPLETE.
Against the emulator the run is killed at the harness deadline before step 4 resolves.
