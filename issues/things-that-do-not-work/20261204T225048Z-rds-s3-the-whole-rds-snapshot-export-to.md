Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: rds__s3.cli-rds-create-snapshot-export-to-s3-workflow rds__s3.cli-rds-export-invalid-bucket-name-negative rds__s3.cli-rds-export-missing-permission-negative rds__s3.rds-snapshot-export-missing-iam-role-negative rds__s3.rds-snapshot-export-missing-s3-permission-negative rds__s3.rds-snapshot-export-nonexistent-bucket-negative rds__s3.rds-snapshot-export-task-creates-s3-objects rds__s3.rds-snapshot-export-task-respects-s3-prefix
Issue-Key: rds__s3.cli-rds-create-snapshot-export-to-s3-workflow|_poll_until#19|Timeout|return last
Issue-Key: rds__s3.cli-rds-export-invalid-bucket-name-negative|_poll_until#24|Timeout|return last
Issue-Key: rds__s3.cli-rds-export-missing-permission-negative|_poll_until#24|Timeout|return last
Issue-Key: rds__s3.rds-snapshot-export-missing-iam-role-negative|_poll_until#21|Timeout|return last
Issue-Key: rds__s3.rds-snapshot-export-missing-s3-permission-negative|_poll_until#24|Timeout|return last
Issue-Key: rds__s3.rds-snapshot-export-nonexistent-bucket-negative|_poll_until#19|Timeout|return last
Issue-Key: rds__s3.rds-snapshot-export-task-creates-s3-objects|_poll_until#13|Timeout|return last
Issue-Key: rds__s3.rds-snapshot-export-task-respects-s3-prefix|_poll_until#18|Timeout|return last
Issue-Commit: bd393192fcbc5a6861d7886e27b8de76cf9a2b9c

# rds__s3: the whole RDS snapshot-export-to-S3 provisioning chain still never settles — all eight remaining export checks are killed at the per-check cap with no graded assertion

> _Note: this issue was identified against the code base at commit `bd393192fcbc5a6861d7886e27b8de76cf9a2b9c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StartExportTask

## Description
One root cause, grounded in eight failing checks that the replay reported neither ALREADY FILED nor OWNED by an open issue.

Why this is not already covered: resolved issue 20261122T005804Z-rds-s3-4-net-new-causes-in-snapshot.md (status fixed) carried exactly these eight check ids under its "Cause 4" and claimed the chain had been made to settle; the replay shows all eight still ending the same way, and because that issue is resolved it no longer owns them. Open issue 20261130T195843Z-rds-s3-startexporttask-against-a-bucket-the-export.md carries only rds__s3.rds-export-task-wrong-bucket-negative, a ninth check of the same family, so it would close without any of these eight being replayed. This is a convergence failure (no response at all), not a refusal, so it is reported as the live defect it is rather than as a reopened refusal.

Cause 1 of 1: the provision-snapshot-then-export sequence never reaches a terminal state inside the per-check budget, so NEITHER StartExportTask's modeled refusals NOR a successful export is observable for any of these eight scenarios.
AWS: Smithy (services/service-com-amazonaws-rds-amazonrdsv19/smithy-model/com-amazonaws-rds-amazonrdsv19.json) models StartExportTask -> ExportTask{Status, PercentProgress, TaskStartTime, TaskEndTime, FailureCause, ...} with errors DBSnapshotNotFoundFault (awsQueryError DBSnapshotNotFound, 404), InvalidS3BucketFault (awsQueryError InvalidS3BucketFault, 400), IamRoleNotFoundFault (awsQueryError IamRoleNotFound, 404), IamRoleMissingPermissionsFault (awsQueryError IamRoleMissingPermissions, 400), KMSKeyNotAccessibleFault (400), ExportTaskAlreadyExistsFault (400), InvalidExportOnlyFault (400), InvalidExportSourceStateFault (400); DescribeExportTasks returns ExportTasks and errors ExportTaskNotFoundFault (404). Each of these refusals is answered on the StartExportTask call itself, not after a wait. The surrounding reads are recorded behaviour: DescribeDBInstances reports DBInstanceStatus 'available' and DescribeDBSnapshots reports the snapshot Status 'available' promptly after creation, so a caller's first terminal-state probe succeeds. For the nonexistent-bucket leg the recorded refusal is Code `InvalidS3BucketFault` with Message "The S3 bucket <bucket name> isn't valid. Either it isn't located in the current AWS Region or it doesn't exist." — the fixed text being "The S3 bucket " and " isn't valid. Either it isn't located in the current AWS Region or it doesn't exist.", with the bucket name taken from the request — and no export task by that identifier appears in DescribeExportTasks afterwards.
Emulator: every one of the eight checks ends with `Check timed out after 60.0s` and NOT ONE assertion is evaluated. The budget is spent inside the checks' own terminal-state polls — the shared setup helper creates a DB subnet group, a DB instance, waits for DBInstanceStatus == 'available' (interval 30 s, deadline 1800 s), creates a DB snapshot, waits for its Status == 'available' (interval 30 s, deadline 1800 s), then starts the export and waits for Status in (COMPLETE, FAILED, CANCELED) (interval 30 s, deadline 2400 s). Hypothesis: at least one of those three statuses is not already terminal on the first probe, so a single 30 s sleep is enough to exhaust the 60 s cap and the export branch is never entered at all.
Why: the entire RDS snapshot-export-to-S3 surface is unusable and ungradeable for these scenarios. A client following the documented provision-snapshot-export sequence hangs in a poll rather than receiving either an export or one of the eight modeled refusals; the negative paths (invalid bucket name, nonexistent bucket, missing export role, role without the S3 grant, missing S3 permission) cannot be exercised, and the positive paths (objects written under the task prefix, S3Prefix honoured) cannot be confirmed.
Fix: the RDS crate's resource state machines these reads serve and StartExportTask's own validation — DBInstanceStatus behind DescribeDBInstances and snapshot Status behind DescribeDBSnapshots must be 'available' on the first read after creation, the export task's status must reach a terminal value promptly, and StartExportTask must answer its modeled refusals synchronously on the start call.
Traces: the eight check ids in trace_ids.

## Evidence
Behavioral suite replayed against the emulator built from this checkout: 2939/3407 checks passed (86.3%); 389 mismatched, 79 errored. rds__s3 scored 126/136 with 10 failures; one is OWNED (rds-export-task-wrong-bucket-negative) and one is a different cause, leaving these eight.

All eight report exactly:
  [mismatch] rds__s3.<check>
  Error: Check timed out after 60.0s
with no assertion evaluated, for:
  cli-rds-create-snapshot-export-to-s3-workflow, cli-rds-export-invalid-bucket-name-negative, cli-rds-export-missing-permission-negative, rds-snapshot-export-missing-iam-role-negative, rds-snapshot-export-missing-s3-permission-negative, rds-snapshot-export-nonexistent-bucket-negative, rds-snapshot-export-task-creates-s3-objects, rds-snapshot-export-task-respects-s3-prefix.

Blocking waits read from the check sources (identical shape across the eight), e.g. rds-snapshot-export-task-creates-s3-objects:
  _poll_until(DescribeDBInstances(...)["DBInstances"][0]["DBInstanceStatus"] == 'available', timeout_s=1800, interval_s=30)
  _poll_until(DescribeDBSnapshots(...)["DBSnapshots"][0]["Status"] == 'available', timeout_s=1800, interval_s=30)
  _poll_until(DescribeExportTasks(ExportTaskIdentifier=<id>)["ExportTasks"][0]["Status"] in ("COMPLETE","FAILED","CANCELED"), timeout_s=2400, interval_s=30)

Expected (AWS) for the representative negative leg, rds-snapshot-export-nonexistent-bucket-negative:
  StartExportTask(ExportTaskIdentifier=<id>, SourceArn=<snapshot arn>, S3BucketName=<a bucket that does not exist>, IamRoleArn=<valid export role>, KmsKeyId=<valid key>) is refused with Code "InvalidS3BucketFault" and Message "The S3 bucket <that bucket name> isn't valid. Either it isn't located in the current AWS Region or it doesn't exist.", DescribeExportTasks(SourceArn=<snapshot arn>) lists no task with that identifier, and the same call against the real bucket is accepted and reaches Status COMPLETE with at least one object under the task-identifier prefix.
Actual (emulator): no status, no error code and no message are produced for any leg — the run is killed at the cap. Instance, snapshot, task and bucket identifiers are per-run values.

## Steps to Reproduce
1. Build and boot the emulator from this checkout and replay simparity-behavioral-aws-v1, re-running the eight rds__s3 check ids in trace_ids.
2. Isolate the stalled status: CreateDBSubnetGroup over the run's subnets, CreateDBInstance(Engine=mysql, DBInstanceClass=db.t3.micro, AllocatedStorage=20, BackupRetentionPeriod=0), then call DescribeDBInstances ONCE and read DBInstanceStatus — AWS's recording has it 'available' on that first read.
3. CreateDBSnapshot on that instance, then call DescribeDBSnapshots ONCE and read Status — it must be 'available' on that first read.
4. CreateKey in KMS and CreateRole trusted by export.rds.amazonaws.com with the S3 export actions on a target bucket plus kms:CreateGrant/kms:DescribeKey.
5. StartExportTask with a nonexistent S3BucketName — expect Code InvalidS3BucketFault and the "The S3 bucket <name> isn't valid. Either it isn't located in the current AWS Region or it doesn't exist." message synchronously, and no such task in DescribeExportTasks.
6. Repeat step 5's variants for an invalid bucket name, a missing IamRoleArn, and a role lacking the S3 grant — each must be refused on the start call with its modeled code.
7. StartExportTask against the granted bucket and poll DescribeExportTasks once — the task must reach a terminal Status promptly, with objects under <S3Prefix>/<ExportTaskIdentifier>/.
Against the emulator every one of these runs is killed at the 60 s per-check cap before step 5 resolves.
