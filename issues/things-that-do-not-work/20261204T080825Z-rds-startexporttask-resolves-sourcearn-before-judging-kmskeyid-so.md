Issue-Source: trace-sweep-divergence
Issue-Trace: rds-export-task-lifecycle
Issue-Step: task#3
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: rds-export-task-lifecycle
Issue-Shape-Id: com.amazonaws.rds#AmazonRDSv19
Issue-Key: rds|StartExportTask|4xx->4xx|$.ErrorResponse.Error.Message
Issue-Related: 20261128T133812Z-rds-2-net-new-causes-createdbinstance-skips-request.md
Issue-Commit: a2749f753cfda81e3dad36c06b572a5d6eb310ca

# rds StartExportTask resolves SourceArn before judging KmsKeyId, so an unusable export key is refused 404 DBSnapshotNotFound instead of 400 KMSKeyNotAccessibleFault

> _Note: this issue was identified against the code base at commit `a2749f753cfda81e3dad36c06b572a5d6eb310ca`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StartExportTask

## Description
One net-new root cause on the RDS control plane, found by replaying the wire fixture corpus (simparity-wire-aws-v1) against the emulator built from this checkout. The cluster was NOT stub-blocked (stub_path "") and was NOT reported OWNED by any open issue (owned_by []).

Cause 1 of 1: StartExportTask decides the condition of the request's KmsKeyId only AFTER resolving the export source named by SourceArn, so a request that is broken in BOTH ways — a KMS key the account holds nothing usable under AND a source snapshot that does not exist — is refused with the source's 404 not-found fault instead of the 400 KMSKeyNotAccessibleFault AWS answers.

AWS: Smithy (services/service-com-amazonaws-rds-amazonrdsv19/smithy-model/com-amazonaws-rds-amazonrdsv19.json) models StartExportTask with required input members ExportTaskIdentifier, SourceArn, S3BucketName, IamRoleArn and KmsKeyId, and among its errors KMSKeyNotAccessibleFault (errorKind client, httpError 400, awsQueryError code 'KMSKeyNotAccessibleFault', documented 'An error occurred accessing an Amazon Web Services KMS key') and DBSnapshotNotFoundFault (client, httpError 404, awsQueryError code 'DBSnapshotNotFound', documented "DBSnapshotIdentifier doesn't refer to an existing DB snapshot"). The model also states on KmsKeyId that the key identifier may be a key ARN, key ID, alias ARN or alias name and that the caller must be authorized for kms:CreateGrant and kms:DescribeKey on it. The recording shows AWS deciding the KEY's own condition ahead of resolving the source: for a StartExportTask whose KmsKeyId names a key that does not exist (or is disabled) and whose SourceArn names a DB snapshot that was never created, AWS answers HTTP 400 with $.ErrorResponse.Error.Code 'KMSKeyNotAccessibleFault' and $.ErrorResponse.Error.Message "The KMS key <kms key identifier as the request supplied it> doesn't exist or is disabled." — fixed text 'The KMS key ' and " doesn't exist or is disabled.", the single variable part being the key reference taken from the request's KmsKeyId. The key ARN and the snapshot identifier in the recording (an all-zero key ARN; snapshot 'probe-nonexistent-snapshot') are one run's values and are NOT part of the requirement, nor is RequestId. Note this is the complement of the already-FIXED ordering issue 20261129T152807Z-rds-startexporttask-probes-kmskeyid-before-resolving-sourcearn-so-a.md, whose recording had a USABLE key and therefore (correctly) expected the 404 source fault: both recordings hold only if the key's own usability is judged BEFORE the source is resolved, and the not-found fault is answered for a request whose key is fine. The present cluster is the half the emulator now gets wrong.

Emulator: the same request is answered HTTP 404 with $.ErrorResponse.Error.Code 'DBSnapshotNotFound' and $.ErrorResponse.Error.Message 'DBSnapshot <snapshot identifier from SourceArn> not found.' (replay detail: "status: expected 400, got 404"; "$.ErrorResponse.Error.Code: value_mismatch (expected 'KMSKeyNotAccessibleFault', got 'DBSnapshotNotFound')"; "$.ErrorResponse.Error.Message: value_mismatch"). The handler resolves SourceArn against this service's store and returns the matching not-found fault before it ever asks KMS about the key, so the key's refusal path is unreachable for any request whose source is also missing.

Why: the refusal misdiagnoses the request and changes its class. A client branching on Error.Code — or merely on 404 vs 400, which drive different retry and remediation paths — is told the export source is missing when the request ALSO names a KMS key the export could never be encrypted under, so remediating only the snapshot leaves the next call failing for a reason that was never reported. KMSKeyNotAccessibleFault becomes unreachable whenever the source is absent, and any negative test asserting the key contract of StartExportTask (a deleted, disabled or wrong-account export key) cannot pass against the emulator.

Fix: the input-validation ORDERING stage of the StartExportTask handler in the RDS crate, services/service-com-amazonaws-rds-amazonrdsv19/src/ops/start_export_task.rs: the key's own condition (the kms_key_is_inaccessible probe and its KMSKeyNotAccessibleFault refusal) must be decided ahead of resolving SourceArn, not after it, so that a key that cannot encrypt the export is reported as the key's own absence whatever the source resolves to, while a request with a usable key still gets the source's 404 not-found fault. The refusal must carry the key-absence sentence AWS words for this class ('The KMS key ' + the request's KmsKeyId + " doesn't exist or is disabled."), not the generic grant-not-created wording the crate uses for the role-scoped condition.

Traces: rds-export-task-lifecycle#task#3 (representative, affected_count=1). Code: start_export_task.rs lines 315-336 resolve the source first via resolve_export_export_source under the store guard; lines 360-377 hold the key's own KMSKeyNotAccessibleFault probe, reached only afterwards.

## Evidence
Wire corpus simparity-wire-aws-v1 replayed against the emulator built from this checkout (emulator_up=true, /__admin/health answered 200 and the data listener accepts): 112 fixtures replayed, 1155 steps, 777 passed (score 67.3%), 378 mismatched, 0 errored, 0 blocked, 51 divergence clusters. 50 of those clusters were reported OWNED by existing open issues and none was stub-blocked; this is the ONLY net-new cluster, and its service token is 'rds'.

Cluster key: service=rds|StartExportTask|status=400->404|keys=$.ErrorResponse.Error.Code,$.ErrorResponse.Error.Message,status
Representative: rds-export-task-lifecycle#task#3; affected_count=1; verdict mismatch; owned_by []; stub_path "".

  Expected (recorded AWS): HTTP 400; $.ErrorResponse.Error.Code = 'KMSKeyNotAccessibleFault'; $.ErrorResponse.Error.Message = "The KMS key <kms key identifier from the request> doesn't exist or is disabled." (recorded instance: "The KMS key arn:aws:kms:us-west-2:000000000000:key/00000000-0000-0000-0000-000000000000 doesn't exist or is disabled.").
  Actual (emulator): HTTP 404; $.ErrorResponse.Error.Code = 'DBSnapshotNotFound'; $.ErrorResponse.Error.Message = 'DBSnapshot <identifier from SourceArn> not found.' (recorded instance: 'DBSnapshot probe-nonexistent-snapshot not found.').

Requirements asserted: the 400 status, the KMSKeyNotAccessibleFault error code, and the message template above (fixed text 'The KMS key ' / " doesn't exist or is disabled." with the key reference taken from the request). The key ARN, the snapshot identifier and the RequestId in the recording are per-run values and are not requirements.

Related OPEN issues a fixer should read first — the replay bound this step to NONE of them (owned_by empty), so none covers this cause: 20261128T133812Z-rds-2-net-new-causes-createdbinstance-skips-request.md (its Cause 2 asserts the opposite ordering for a request whose key was usable), 20261130T195843Z-rds-s3-startexporttask-against-a-bucket-the-export.md and 20261122T005804Z-rds-s3-4-net-new-causes-in-snapshot.md (destination/role and task-progression causes). The already-FIXED 20261129T152807Z-rds-startexporttask-probes-kmskeyid-before-resolving-sourcearn-so-a.md moved the source resolution ahead of the key probe; this cluster is the recorded case that ordering now breaks, and a fix must satisfy both recordings.

## Steps to Reproduce
1. git_clone, then replay_wire_corpus against the booted emulator (trace set simparity-wire-aws-v1).
2. Call the Query-protocol RDS action StartExportTask with: an ExportTaskIdentifier, a well-formed SourceArn naming a DB snapshot that was never created (arn:aws:rds:<region>:<account>:snapshot:<identifier>), a valid S3BucketName and IamRoleArn, and a KmsKeyId naming a KMS key that does not exist (or is disabled) in the region.
3. Observe HTTP 404 with ErrorResponse.Error.Code 'DBSnapshotNotFound' and 'DBSnapshot <identifier> not found.', where AWS answers HTTP 400 with ErrorResponse.Error.Code 'KMSKeyNotAccessibleFault' and "The KMS key <KmsKeyId from the request> doesn't exist or is disabled." and says nothing about the snapshot.
4. Regression guard: repeat the same call with a KmsKeyId that DOES resolve to a usable key and the same nonexistent source, and confirm the 404 not-found fault for the ARN's resource type is still answered (fixture rds-export-task-cluster-source-not-found#task#2/#task#3).
5. Fixture step to re-replay to confirm a fix: rds-export-task-lifecycle#task#3.
