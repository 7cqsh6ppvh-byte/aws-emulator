Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: rds__s3.rds-export-task-wrong-bucket-negative
Issue-Key: rds__s3.rds-export-task-wrong-bucket-negative|_start_export_task_expect_error#11|Timeout|time.sleep(interval_s)
Issue-Commit: 1f60444ea2054abf0b059236db9be52c89080c5e

# rds__s3: StartExportTask against a bucket the export role has no grant on never produces the IamRoleMissingPermissions refusal, and the check never completes

## Fix record

Status: the one cause is DECLINED, not fixed by a code change — the behaviour it reports as
missing was already correct, and this report is filed here because nothing on this path
diverges. Its replay key still times out, and that timeout is the CHECK's own
`time.sleep(interval_s)` against the replay's 60 s per-check cap rather than any answer of this
emulator: read the second bullet before re-opening it.

- Cause 1: DECLINED — the refusal this cause says is never produced IS produced, on the start
  call itself: `StartExportTask` naming a destination the role's effective identity policies
  (inline or attached) grant nothing on answers HTTP 400 `IamRoleMissingPermissions` with
  "The IAM role <role arn> isn't authorized to call s3:GetBucketLocation on the S3 bucket
  <bucket>.", records no task, writes no object under `<ExportTaskIdentifier>/`, and accepts the
  same role, snapshot and key against the bucket it IS granted on, which `DescribeExportTasks`
  then reports. Pinned by the two suites this report added —
  `services/service-com-amazonaws-rds-amazonrdsv19/tests/all/export_role_bucket_scope.rs` and
  `core/router/tests/all/rds_s3_export_grant_on_an_authenticating_router.rs`, the second driving
  the whole chain (two buckets, the key, three roles, a DB instance, its snapshot, four exports
  and the objects the accepted one wrote) over the ASSEMBLED router with request authentication
  ON, which is the configuration the emulator serves traffic in and the one under which the
  in-process IAM/KMS/S3 probes this decision rests on have to be answered. That chain completes
  in under two seconds.
- What the replay key still reports is the check's OWN wait: its frame is
  `time.sleep(interval_s)` inside `_start_export_task_expect_error`, against the replay's 60 s
  per-check cap, while the check's provisioning polls look again only every 20-30 s and a DB
  instance is `creating` on the first read after `CreateDBInstance` — a transition this service's
  clock owes and which this crate's suites pin as owed (`tests/all/lifecycle_poll_loops.rs`
  asserts the first poll after the call still reports the transient status,
  `tests/all/derived_resource_readiness.rs` and `tests/all/snapshot_export_lifecycle_settlement.rs`
  pin the rest of the chain). No emulator answer on this path is slower than milliseconds, so
  nothing here can be made terminal to win that cap without reporting a resource ready that AWS
  itself returns `creating`.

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
