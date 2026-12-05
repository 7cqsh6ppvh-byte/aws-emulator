Issue-Source: trace-sweep-divergence
Issue-Trace: rds-export-task-lifecycle
Issue-Step: task#3
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: rds-export-task-lifecycle
Issue-Shape-Id: com.amazonaws.rds#AmazonRDSv19
Issue-Key: rds|StartExportTask|4xx->4xx|$.ErrorResponse.Error.Code
Issue-Key: rds|StartExportTask|4xx->4xx|status
Issue-Related: 20261204T080825Z-rds-startexporttask-resolves-sourcearn-before-judging-kmskeyid-so.md
Issue-Commit: 2f6cf32ee316cd0c98a390b7a08a14b1d6610b64

# rds StartExportTask judges the export source before the KMS key, answering 404 DBSnapshotNotFound where AWS answers 400 KMSKeyNotAccessibleFault

> _Note: this issue was identified against the code base at commit `2f6cf32ee316cd0c98a390b7a08a14b1d6610b64`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StartExportTask

## Description
One net-new divergence cluster on the RDS control plane, found by replaying the wire fixture corpus simparity-wire-aws-v1 against the emulator built from this checkout. It was NOT stub-blocked (stub_path "") and the replay bound it to NO open issue (owned_by []); it is the only cluster of the 50 reported that is not owned.

Cause 1 of 1: StartExportTask decides the condition of the KMS key named by KmsKeyId only AFTER it has resolved the export source named by SourceArn. A request that is broken in both ways at once -- a KmsKeyId that resolves to no usable key in the region AND a SourceArn naming an export source that does not exist -- is therefore refused with the source's 404 not-found fault, where AWS refuses it with the 400 key fault.

AWS: Smithy (services/service-com-amazonaws-rds-amazonrdsv19/smithy-model/com-amazonaws-rds-amazonrdsv19.json) models StartExportTask with required input members ExportTaskIdentifier, SourceArn, S3BucketName, IamRoleArn and KmsKeyId, and binds among its errors KMSKeyNotAccessibleFault (errorKind client, httpError 400, awsQueryError code 'KMSKeyNotAccessibleFault') and DBSnapshotNotFoundFault (client, httpError 404, awsQueryError code 'DBSnapshotNotFound'). The model does not state the order in which the two conditions are judged, so for the ordering this is recorded behavior only: the recording shows AWS judging the KEY's own usability FIRST. For a StartExportTask whose KmsKeyId names a key that does not exist or is disabled and whose SourceArn names a DB snapshot that was never created, AWS answers HTTP 400 with $.ErrorResponse.Error.Code 'KMSKeyNotAccessibleFault' and $.ErrorResponse.Error.Message "The KMS key <KmsKeyId> doesn't exist or is disabled." -- the fixed text is 'The KMS key ' and " doesn't exist or is disabled.", and the single variable part is the key reference taken verbatim from the request's KmsKeyId. AWS says nothing at all about the snapshot. The key ARN and the snapshot identifier in the recording (an all-zero key ARN; snapshot 'probe-nonexistent-snapshot'), and the RequestId, are one run's values and are NOT part of the requirement.

Emulator: the same request is answered HTTP 404 with $.ErrorResponse.Error.Code 'DBSnapshotNotFound' and $.ErrorResponse.Error.Message 'DBSnapshot <identifier taken from SourceArn> not found.' Replay detail, verbatim: "status: expected 400, got 404"; "$.ErrorResponse.Error.Code: value_mismatch (expected 'KMSKeyNotAccessibleFault', got 'DBSnapshotNotFound')"; "$.ErrorResponse.Error.Message: value_mismatch". The handler resolves SourceArn against the RDS store and returns the matching not-found fault before it asks anything about the key, so the key refusal path is unreachable for every request whose source is also absent.

Why: the refusal changes class as well as wording. A client branching on Error.Code -- or merely on 404 versus 400, which drive different retry and remediation paths -- is told the export source is missing while the request also names a key the export could never be encrypted under, so remediating only the snapshot leaves the next call failing for a reason that was never reported. KMSKeyNotAccessibleFault is unreachable whenever the source is absent, so any negative test asserting StartExportTask's key contract (a deleted, disabled or wrong-account export key) cannot pass against the emulator.

Fix: the input-validation ORDERING stage of the StartExportTask handler in the RDS crate (services/service-com-amazonaws-rds-amazonrdsv19/src/ops/start_export_task.rs). The key's own usability probe and its KMSKeyNotAccessibleFault refusal must be decided ahead of resolving SourceArn, while a request carrying a usable key must still receive the source's 404 not-found fault for the ARN's resource type. The refusal must carry the key-absence sentence AWS words for this class ('The KMS key ' + the request's KmsKeyId + " doesn't exist or is disabled."), not the grant-not-created wording used for the role-scoped condition.

Already-filed issues a fixer should read first -- the replay bound this step to NONE of them, so by the ownership join none covers it: OPEN 20261204T080825Z-rds-startexporttask-resolves-sourcearn-before-judging-kmskeyid-so.md describes this same ordering fault at this same fixture step against an older commit (a2749f75) and is still unfixed, so this cluster is a re-detection of it at the current commit and the two should be closed together; OPEN 20261128T162723Z-rds-6-net-new-causes-the-dbsecuritygroups-in.md, OPEN 20261130T195843Z-rds-s3-startexporttask-against-a-bucket-the-export.md and OPEN 20261122T005804Z-rds-s3-4-net-new-causes-in-snapshot.md cover the destination-bucket, role-grant and task-progression causes, not this one. FIXED 20261129T152807Z-rds-startexporttask-probes-kmskeyid-before-resolving-sourcearn-so-a.md moved source resolution ahead of the key probe for a recording whose key was USABLE; this cluster is the recorded case that change broke, and a fix must satisfy both recordings -- key-first, with the source fault still answered when the key is fine.

Traces: rds-export-task-lifecycle#task#3.

## Evidence
Wire corpus simparity-wire-aws-v1 replayed against the emulator built from this checkout (emulator_up=true, "/__admin/health answered 200 and the data listener accepts"): 112 fixtures replayed, 1155 steps, 781 passed (score_pct 67.6), 374 mismatched, 0 errored, 0 blocked, 50 divergence clusters, bootstrap_signal false. 49 of those clusters were reported OWNED by existing open issues and none was stub-blocked; this is the ONLY cluster with owned_by [] and stub_path "". Its service token is 'rds'.

Cluster key: service=rds|StartExportTask|status=400->404|keys=$.ErrorResponse.Error.Code,$.ErrorResponse.Error.Message,status
Representative: rds-export-task-lifecycle#task#3; affected_count=1; verdict mismatch; expected_status 400; actual_status 404.

Expected (recorded AWS):
  HTTP 400
  $.ErrorResponse.Error.Code = 'KMSKeyNotAccessibleFault'
  $.ErrorResponse.Error.Message = "The KMS key <KmsKeyId from the request> doesn't exist or is disabled."
  (recorded instance: "The KMS key arn:aws:kms:us-west-2:000000000000:key/00000000-0000-0000-0000-000000000000 doesn't exist or is disabled.")

Actual (emulator):
  HTTP 404
  $.ErrorResponse.Error.Code = 'DBSnapshotNotFound'
  $.ErrorResponse.Error.Message = 'DBSnapshot <identifier from SourceArn> not found.'
  (recorded instance: 'DBSnapshot probe-nonexistent-snapshot not found.')

Smithy evidence: StartExportTask errors include KMSKeyNotAccessibleFault (client, httpError 400, awsQueryError code 'KMSKeyNotAccessibleFault') and DBSnapshotNotFoundFault (client, httpError 404, awsQueryError code 'DBSnapshotNotFound'); KmsKeyId is a required input member.

Requirements asserted: the 400 status, the KMSKeyNotAccessibleFault error code, and the message template above -- fixed text 'The KMS key ' / " doesn't exist or is disabled." with the key reference taken from the request's KmsKeyId. The particular key ARN, the snapshot identifier and the RequestId in the recording are per-run values and are not requirements.

## Steps to Reproduce
1. git_clone, then replay_wire_corpus against the booted emulator (trace set simparity-wire-aws-v1).
2. Call the Query-protocol RDS action StartExportTask with: an ExportTaskIdentifier; a well-formed SourceArn naming a DB snapshot that was never created (arn:aws:rds:<region>:<account>:snapshot:<identifier>); a valid S3BucketName and IamRoleArn; and a KmsKeyId naming a KMS key that does not exist or is disabled in the region.
3. Observe HTTP 404 with ErrorResponse.Error.Code 'DBSnapshotNotFound' and message 'DBSnapshot <identifier> not found.', where AWS answers HTTP 400 with ErrorResponse.Error.Code 'KMSKeyNotAccessibleFault' and "The KMS key <KmsKeyId from the request> doesn't exist or is disabled." and mentions the snapshot nowhere.
4. Regression guard: repeat with a KmsKeyId that DOES resolve to a usable key and the same nonexistent source, and confirm the 404 not-found fault for the ARN's resource type is still answered.
5. Fixture step to re-replay to confirm a fix: rds-export-task-lifecycle#task#3.
