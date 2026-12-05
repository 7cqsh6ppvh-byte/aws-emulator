Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: rds__s3.rds-export-task-wrong-bucket-negative
Issue-Key: rds__s3.rds-export-task-wrong-bucket-negative|_start_export_task_expect_error#11|Timeout|time.sleep(interval_s)
Issue-Commit: 60ff3ed686c4cd15ff77d9b3870b2ce41971ffb9

# rds__s3: StartExportTask against a bucket the export role has no grant on still never produces the IamRoleMissingPermissions refusal — the check is killed at the per-check cap with no graded assertion

> _Note: this issue was identified against the code base at commit `60ff3ed686c4cd15ff77d9b3870b2ce41971ffb9`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StartExportTask

## Description
One root cause, grounded in one failing check that the replay reported neither ALREADY FILED nor OWNED by an open issue.

Why this is not already covered: resolved issue 20261130T195843Z-rds-s3-startexporttask-against-a-bucket-the-export.md carried exactly this check id and claimed the refusal had been made to appear; it is now status fixed, so it no longer owns the check, and the replay shows it ending the same way. Open issue 20261204T225048Z-rds-s3-the-whole-rds-snapshot-export-to.md describes the same surface and carries the eight OTHER rds__s3 export checks, but not this replay key, so it would close without this check being replayed. This is a convergence failure (no response and no assertion at all), not a refusal of a call the recording served, so it is reported as the live defect it is rather than as a reopened refusal.

Cause 1 of 1: the provision-snapshot-then-export sequence never reaches a terminal state inside the per-check budget, so neither StartExportTask's modeled IamRoleMissingPermissions refusal for a destination bucket the role has no grant on, nor the positive control against the granted bucket, is observable.
AWS: Smithy (services/service-com-amazonaws-rds-amazonrdsv19/smithy-model/com-amazonaws-rds-amazonrdsv19.json) models StartExportTask with required members ExportTaskIdentifier, SourceArn, S3BucketName, IamRoleArn, KmsKeyId; output ExportTask{Status, PercentProgress, TaskStartTime, TaskEndTime, FailureCause, ...}; and errors IamRoleMissingPermissionsFault (awsQueryError code IamRoleMissingPermissions, HTTP 400), IamRoleNotFoundFault (IamRoleNotFound, 404), InvalidS3BucketFault (InvalidS3BucketFault, 400), KMSKeyNotAccessibleFault (400), DBSnapshotNotFoundFault (DBSnapshotNotFound, 404), ExportTaskAlreadyExistsFault (ExportTaskAlreadyExists, 400), InvalidExportOnlyFault (400), InvalidExportSourceStateFault (400); DescribeExportTasks returns ExportTasks and errors ExportTaskNotFoundFault (404). Each of those refusals is answered synchronously on the StartExportTask call itself, not after a wait. Recorded behavior for this scenario: with an export role scoped by resource ARN to bucket A only, StartExportTask targeting an existing bucket B is refused with Code IamRoleMissingPermissions and Message "The IAM role <role arn> isn't authorized to call s3:GetBucketLocation on the S3 bucket <bucket name>." — the fixed text being "The IAM role ", " isn't authorized to call s3:GetBucketLocation on the S3 bucket " and the trailing ".", with the role ARN and the bucket name taken from the request (s3:GetBucketLocation is the action named because RDS probes it first and the role holds no grant on that bucket at all) — and nothing is written under <ExportTaskIdentifier>/ in bucket B. The same role/snapshot/key targeting bucket A is accepted, and both the StartExportTask response and an independent DescribeExportTasks(ExportTaskIdentifier=...) report Status in (STARTING, IN_PROGRESS, COMPLETE). The surrounding reads are recorded behavior too: DescribeDBInstances reports DBInstanceStatus 'available' and DescribeDBSnapshots reports Status 'available' on the caller's first probe after creation.
Emulator: the check ends with `Check timed out after 60.0s` and not one assertion is evaluated, so no HTTP status, no error code, no message and no export-task Status are produced for either leg. Hypothesis: the budget is spent before StartExportTask is ever reached — the setup creates a DB subnet group over the run's network, CreateDBInstance(mysql, db.t3.micro, 20 GiB) and polls DescribeDBInstances for 'available' at a 20 s interval, then CreateDBSnapshot and polls DescribeDBSnapshots for 'available' at a 15 s interval, so a single status that is not already terminal on the first probe exhausts the cap.
Why: the authorization boundary of RDS snapshot export to S3 is unusable and ungradeable. A client scoping an export role to one bucket cannot confirm that exporting to another bucket is refused — with the modeled code and AWS's sentence naming the role and the bucket — nor that the identical call against the granted bucket is accepted and starts; and it cannot confirm that the refused export left no objects behind.
Fix: the RDS crate's resource state machines these reads serve, plus StartExportTask's own validation — DBInstanceStatus behind DescribeDBInstances and snapshot Status behind DescribeDBSnapshots must be 'available' on the first read after creation, and StartExportTask must evaluate the IamRoleArn's S3 grant on the requested S3BucketName and answer IamRoleMissingPermissionsFault synchronously with AWS's sentence, while the granted-bucket call is accepted and reaches a terminal Status promptly.
Traces: rds__s3.rds-export-task-wrong-bucket-negative.

## Evidence
Behavioral suite replayed against the emulator built from this checkout: 2979/3407 checks passed (87.4%); 351 mismatched, 77 errored. In rds__s3 every other export failure is OWNED by 20261204T225048Z-rds-s3-the-whole-rds-snapshot-export-to.md; this one is marked neither ALREADY FILED nor OWNED.

Verbatim from the replay:
  [mismatch] rds__s3.rds-export-task-wrong-bucket-negative
  Error: Check timed out after 60.0s

Blocking waits read from the check source:
  _wait_db_instance_available(...)  -> DescribeDBInstances[0].DBInstanceStatus == 'available', interval_s=20, timeout_s=2400
  _wait_snapshot_available(...)     -> DescribeDBSnapshots[0].Status == 'available', interval_s=15, timeout_s=1800
  _start_export_task_expect_error(..., timeout_s=90, interval_s=15) -> the STABLE botocore Error dict

Expected (AWS):
  StartExportTask(ExportTaskIdentifier=<id>, SourceArn=<snapshot arn>, S3BucketName=<bucket the role has NO grant on>, IamRoleArn=<role scoped to another bucket>, KmsKeyId=<key>) is refused HTTP 400 with Code "IamRoleMissingPermissions" and Message "The IAM role <role arn> isn't authorized to call s3:GetBucketLocation on the S3 bucket <bucket name>."; ListObjectsV2 on that bucket under <id>/ returns no keys;
  the same call with S3BucketName=<the granted bucket> is accepted with Status in (STARTING, IN_PROGRESS, COMPLETE), and DescribeExportTasks(ExportTaskIdentifier=<id>) independently reports the same.
Actual (emulator): no status, no code, no message and no Status for either leg — the run is killed at the cap. Instance, snapshot, role, key and bucket identifiers are per-run values that fill the message template; the fixed text of the message and the error code are the requirement.

## Steps to Reproduce
1. Build and boot the emulator from this checkout and replay simparity-behavioral-aws-v1, re-running the check id in trace_ids.
2. CreateBucket twice (bucket A = authorized, bucket B = unauthorized). CreateKey in KMS (SYMMETRIC_DEFAULT, ENCRYPT_DECRYPT).
3. CreateDBSubnetGroup over the run's subnets, then CreateDBInstance(Engine=mysql, DBInstanceClass=db.t3.micro, AllocatedStorage=20, BackupRetentionPeriod=0, MultiAZ=false) and call DescribeDBInstances ONCE — DBInstanceStatus must be 'available' on that first read.
4. CreateDBSnapshot on that instance and call DescribeDBSnapshots ONCE — Status must be 'available' on that first read. Keep DBSnapshotArn.
5. CreateRole trusted by export.rds.amazonaws.com with an inline policy allowing s3:PutObject*, s3:ListBucket, s3:GetObject*, s3:DeleteObject*, s3:GetBucketLocation on arn:aws:s3:::<A> and arn:aws:s3:::<A>/* only, plus kms:CreateGrant and kms:DescribeKey on the key ARN.
6. StartExportTask(ExportTaskIdentifier=<id>, SourceArn=<snapshot arn>, S3BucketName=<B>, IamRoleArn=<role arn>, KmsKeyId=<key arn>) — expect HTTP 400, Code IamRoleMissingPermissions, Message "The IAM role <role arn> isn't authorized to call s3:GetBucketLocation on the S3 bucket <B>." synchronously, and ListObjectsV2(Bucket=<B>, Prefix="<id>/") empty.
7. StartExportTask again with S3BucketName=<A> — expect acceptance with Status in (STARTING, IN_PROGRESS, COMPLETE), confirmed independently by DescribeExportTasks(ExportTaskIdentifier=<id>).
Against the emulator the run is killed at the 60 s per-check cap before step 6 resolves.
