Issue-Source: trace-sweep-divergence
Issue-Trace: rds-export-task-cluster-source-not-found
Issue-Step: task#2
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: rds-export-task-cluster-source-not-found
Issue-Shape-Id: com.amazonaws.rds#AmazonRDSv19
Issue-Key: rds|StartExportTask|4xx->4xx|$.ErrorResponse.Error.Message
Issue-Related: 20261128T133812Z-rds-2-net-new-causes-createdbinstance-skips-request.md
Issue-Commit: 0089120d8f56a9500fdf3a8d76b45c13eb066e13

# StartExportTask probes KmsKeyId before resolving SourceArn, so a nonexistent export source is refused 400 KMSKeyNotAccessibleFault instead of 404 DBClusterSnapshotNotFoundFault

> _Note: this issue was identified against the code base at commit `0089120d8f56a9500fdf3a8d76b45c13eb066e13`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StartExportTask

## Description
One net-new root cause on the RDS control plane, found by replaying the wire fixture corpus (simparity-wire-aws-v1) against the emulator built from this checkout. It was neither blocked by an unimplemented stub nor reported OWNED by any open issue (owned_by was empty for this cluster).

Cause 1 of 1: StartExportTask validates the request's KmsKeyId before (or instead of) resolving the export source named by SourceArn, so an export whose source snapshot does not exist is refused with HTTP 400 KMSKeyNotAccessibleFault instead of the 404 not-found fault for the ARN's resource type.

AWS: Smithy (services/service-com-amazonaws-rds-amazonrdsv19/smithy-model/com-amazonaws-rds-amazonrdsv19.json) models StartExportTask with required input members ExportTaskIdentifier, SourceArn, S3BucketName, IamRoleArn and KmsKeyId, and among its modeled errors DBClusterSnapshotNotFoundFault (errorKind client, httpError 404, awsQueryError code 'DBClusterSnapshotNotFoundFault'), DBSnapshotNotFoundFault (client, 404, awsQueryError code 'DBSnapshotNotFound'), DBClusterNotFoundFault (client, 404), InvalidS3BucketFault (client, 400), IamRoleNotFoundFault (client, 404), IamRoleMissingPermissionsFault (client, 400) and KMSKeyNotAccessibleFault (client, 400). AWS resolves the export source first: when the resource named by SourceArn does not exist the call is refused 404 with the not-found fault matching the ARN's resource type, and nothing about the KMS key, the destination bucket or the IAM role is reported. Recorded refusal envelope for this class: HTTP 404, $.ErrorResponse.Error.Code 'DBClusterSnapshotNotFoundFault', $.ErrorResponse.Error.Message 'DBClusterSnapshot <db cluster snapshot identifier> not found.' — the fixed text of that message is 'DBClusterSnapshot ' and ' not found.', and its single variable part is the snapshot identifier taken from the request's SourceArn. The identifier in the recording (sim2real-probe-rds-nosnap-7923664c) is one run's generated name and is not part of the requirement; neither is the RequestId.

Emulator: the same request is answered HTTP 400 with $.ErrorResponse.Error.Code 'KMSKeyNotAccessibleFault' and $.ErrorResponse.Error.Message 'The specified KMS key [<kms key arn>] does not exist, is not enabled or you do not have permissions to access it.' (replay detail: "status: expected 404, got 400"; "$.ErrorResponse.Error.Code: value_mismatch (expected 'DBClusterSnapshotNotFoundFault', got 'KMSKeyNotAccessibleFault')"; "$.ErrorResponse.Error.Message: value_mismatch"). The KMS probe runs ahead of source resolution, so the one actually broken thing in the request — a source snapshot that does not exist — is never named, and a key the request did supply is blamed instead. The bracketed key ARN in the recorded actual message is a per-run value.

Why: the refusal misdiagnoses the request and moves it into a different class. A client branching on Error.Code, or merely on 404 vs 400 (which drive different retry and remediation paths), is told its KMS key is missing or unauthorized when the real fault is a typo'd, deleted or not-yet-created export source. An operator chases the wrong resource — re-granting or recreating a key that is fine — while the missing snapshot is never mentioned, and DBClusterSnapshotNotFoundFault / DBSnapshotNotFound are unreachable for the exact condition they are modeled for. Any negative test that asserts the snapshot-not-found contract of StartExportTask cannot pass against the emulator.

Fix: the input-validation ordering stage of the StartExportTask handler in the RDS crate (services/service-com-amazonaws-rds-amazonrdsv19/src/ops/ — the start-export-task operation): resolve SourceArn against snapshot/cluster state first and answer the modeled not-found fault matching the ARN's resource type (DBClusterSnapshotNotFoundFault / DBSnapshotNotFoundFault / DBClusterNotFoundFault, 404) with the message template above, before probing KmsKeyId, the destination bucket or the IAM role. Related OPEN issues a fixer should read first, which the replay did NOT bind to this step (owned_by empty), so none of them covers it: 20261128T133812Z-rds-2-net-new-causes-createdbinstance-skips-request.md (its Cause 2 describes the same ordering fault but its Issue-Trace/Issue-Step point at a CreateDBInstance fixture, so re-replaying this step is not gated by it), 20261125T121533Z-rds-s3-2-net-new-causes-startexporttask-refuses.md (bucket-existence check running after the ROLE probe — a different pair in the ordering and a different status class) and 20261122T005804Z-rds-s3-4-net-new-causes-in-snapshot.md.

Traces: rds-export-task-cluster-source-not-found#task#2 (representative) and rds-export-task-cluster-source-not-found#task#3 — one cluster, 2 affected steps.

## Evidence
Wire corpus simparity-wire-aws-v1 replayed against the emulator built from this checkout (emulator_up=true, /__admin/health answered 200, data listener accepting): 112 fixtures replayed, 1155 steps, 761 passed (score 65.9%), 390 mismatched, 1 errored, 3 blocked, 59 divergence clusters. 58 of those clusters were reported OWNED by existing open issues and none was stub-blocked; this is the only net-new cluster, and its service token is 'rds'.

Cluster key: service=rds|StartExportTask|status=404->400|keys=$.ErrorResponse.Error.Code,$.ErrorResponse.Error.Message,status
Representative: rds-export-task-cluster-source-not-found#task#2; affected_count=2 (rds-export-task-cluster-source-not-found#task#2, rds-export-task-cluster-source-not-found#task#3); verdict mismatch; owned_by [] ; stub_path "".

  Expected (recorded AWS): HTTP 404; $.ErrorResponse.Error.Code = 'DBClusterSnapshotNotFoundFault'; $.ErrorResponse.Error.Message = 'DBClusterSnapshot <snapshot identifier from SourceArn> not found.' (recorded instance: 'DBClusterSnapshot sim2real-probe-rds-nosnap-7923664c not found.').
  Actual (emulator): HTTP 400; $.ErrorResponse.Error.Code = 'KMSKeyNotAccessibleFault'; $.ErrorResponse.Error.Message = 'The specified KMS key [<key arn>] does not exist, is not enabled or you do not have permissions to access it.' (recorded instance named arn:aws:kms:us-west-2:000000000000:key/d553053d-2196-46aa-8434-69da28f3e344).

Requirements asserted: the 404 status, the not-found error code for the ARN's resource type, and the message template ('DBClusterSnapshot ' + identifier from SourceArn + ' not found.'). The snapshot identifier, the KMS key ARN and the RequestId in the recording are per-run values and are not requirements.

## Steps to Reproduce
1. git_clone, then replay_wire_corpus against the booted emulator (trace set simparity-wire-aws-v1).
2. Call the Query-protocol RDS action StartExportTask with a well-formed SourceArn naming a DB cluster snapshot that was never created (arn:aws:rds:<region>:<account>:cluster-snapshot:<identifier>), together with an ExportTaskIdentifier, a valid S3BucketName, IamRoleArn and KmsKeyId.
3. Observe HTTP 400 with ErrorResponse.Error.Code 'KMSKeyNotAccessibleFault' and a message naming the KMS key, where AWS answers HTTP 404 with ErrorResponse.Error.Code 'DBClusterSnapshotNotFoundFault' and 'DBClusterSnapshot <identifier> not found.' and says nothing about the key.
4. Fixture steps to re-replay to confirm a fix: rds-export-task-cluster-source-not-found#task#2 and rds-export-task-cluster-source-not-found#task#3.
