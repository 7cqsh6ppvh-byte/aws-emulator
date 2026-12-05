Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: rds.export-of-cluster-without-instances-rejected
Issue-Shape-Id: com.amazonaws.rds#AmazonRDSv19
Issue-Key: rds.export-of-cluster-without-instances-rejected|run#22|AssertionError|code == "InvalidExportSourceState"
Issue-Commit: 6d33042255db760cddf5b7ff7cee676c2262a503

# rds: REOPENS — StartExportTask still refuses a valid customer-managed KMS key with KMSKeyNotAccessibleFault, so the instance-less-cluster InvalidExportSourceState refusal is unreachable

> _Note: this issue was identified against the code base at commit `6d33042255db760cddf5b7ff7cee676c2262a503`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StartExportTask

## Description
REOPENS 20261129T152807Z-rds-startexporttask-probes-kmskeyid-before-resolving-sourcearn-so-a.md: its fix left the call refused. The source-resolution ordering that report asked for now works — the same check's control call, an export whose SourceArn names a cluster that does not exist, is correctly refused 404 DBClusterNotFoundFault with "DB cluster <id> was not found." — but the KMS probe behind it still fires on a key that is perfectly usable, so the call is refused all the same, now for the wrong reason.

Cause 1 of 1: StartExportTask refuses an export whose KmsKeyId is a valid, enabled customer-managed key of the same account and Region with 400 KMSKeyNotAccessibleFault, and consequently never judges the export SOURCE's state, so the modeled instance-less-cluster refusal can never be served.

AWS: Smithy (services/service-com-amazonaws-rds-amazonrdsv19/smithy-model/com-amazonaws-rds-amazonrdsv19.json) models StartExportTask with required members ExportTaskIdentifier, SourceArn, S3BucketName, IamRoleArn and KmsKeyId, and among its errors InvalidExportSourceStateFault (errorKind client, httpError 400, awsQueryError code InvalidExportSourceState), KMSKeyNotAccessibleFault (client, 400), DBClusterNotFoundFault (client, 404), DBClusterSnapshotNotFoundFault (client, 404), DBSnapshotNotFoundFault (client, 404, awsQueryError code DBSnapshotNotFound), IamRoleNotFoundFault (client, 404), IamRoleMissingPermissionsFault (client, 400), InvalidS3BucketFault (client, 400) and InvalidExportOnlyFault (client, 400). KMSKeyNotAccessibleFault is the class for a key that does not exist, is disabled, or that RDS is not authorized to use; a key just returned by KMS CreateKey in the same account and Region, with no deletion scheduled, is accessible and is NOT refused. Recorded behavior for the source-state class: exporting an AVAILABLE Aurora DB cluster that holds no DB instance (DBClusterMembers empty) is refused HTTP 400 with Code InvalidExportSourceState and a message whose fixed text is "The source cluster " ... " can't be exported because it doesn't have an instance.", with the cluster ARN from the request's SourceArn as its only variable part.

Emulator: the same request is refused HTTP 400 with Code KMSKeyNotAccessibleFault and Message "The specified KMS key [<kms key arn>] does not exist, is not enabled or you do not have permissions to access it.", naming the ARN that the run's own KMS CreateKey call returned seconds earlier (the bracketed ARN is a per-run value). Two things are wrong at once: the key-accessibility probe does not resolve a key that the emulator's own KMS state holds as enabled, and the export source's STATE is never judged, so InvalidExportSourceStateFault is unreachable for the exact condition it is modeled for.

Why: a client is told its encryption key is missing or unauthorized when the key is fine and the real fault is an export source that cannot be exported. An operator re-creates or re-grants a healthy CMK while the instance-less cluster is never mentioned; worse, EVERY export that supplies a customer-managed key is refused, so the operation's happy path is unreachable for such requests, and any negative test asserting the source-state contract cannot pass.

Fix: the StartExportTask handler in the RDS crate (services/service-com-amazonaws-rds-amazonrdsv19/src/ops/ — the start-export-task operation) in two places: (1) its KmsKeyId accessibility probe must accept a key the shared KMS state holds as existing and enabled for this account and Region (resolve by ARN as well as by key id/alias) and reserve KMSKeyNotAccessibleFault for a key that is absent, disabled or pending deletion; (2) after SourceArn is resolved, judge the source's state — a DB cluster with no member instance — and refuse it with InvalidExportSourceStateFault (400) and the sentence above, before the destination bucket and IAM role probes. Related OPEN issues a fixer should read first, none of which covers this check: 20261204T080825Z-rds-startexporttask-resolves-sourcearn-before-judging-kmskeyid-so.md and 20261204T101736Z-rds-startexporttask-judges-the-export-source-before-the.md (both about the ORDER of the same two probes, not about a valid key being refused), 20261130T195843Z-rds-s3-startexporttask-against-a-bucket-the-export.md and 20261204T225048Z-rds-s3-the-whole-rds-snapshot-export-to.md (rds__s3 export provisioning).

Traces: rds.export-of-cluster-without-instances-rejected (its control call, the nonexistent cluster, passes; the instance-less-cluster call is the failure).

## Evidence
Behavioral suite simparity-behavioral-aws-v1 replayed against the emulator built from this checkout (657/752 passed).

  [mismatch] rds.export-of-cluster-without-instances-rejected
  check_rds_export_of_cluster_without_instances_rejected.py, run(), line 190:
    assert code == "InvalidExportSourceState" and message.startswith("The source cluster arn:") and message.endswith(" can't be exported because it doesn't have an instance.")
  AssertionError: exporting the instance-less cluster answered ('KMSKeyNotAccessibleFault', 'The specified KMS key [arn:aws:kms:us-west-2:000000000000:key/e0f22ed9-312b-4359-9041-1d736ed725c5] does not exist, is not enabled or you do not have permissions to access it.')

The key named in that message is the one the check created immediately before, with kms.create_key(Description=<label>) in the same account and Region, and never disabled or scheduled for deletion.

Expected (AWS): HTTP 400, Error.Code InvalidExportSourceState, Error.Message "The source cluster <cluster ARN from SourceArn> can't be exported because it doesn't have an instance." (fixed text "The source cluster " and " can't be exported because it doesn't have an instance.").
Actual (emulator): HTTP 400, Error.Code KMSKeyNotAccessibleFault, Error.Message "The specified KMS key [<key ARN>] does not exist, is not enabled or you do not have permissions to access it."

Control in the same check, which PASSES and shows source resolution itself is now right: the same StartExportTask with a SourceArn naming a cluster that does not exist is refused 404 DBClusterNotFoundFault with a message starting "DB cluster " and ending " was not found." The key ARN, the account id and the generated cluster/task names in the output are per-run values.

## Steps to Reproduce
1. git_clone, then run_behavioral_suite and read the failing check rds.export-of-cluster-without-instances-rejected.
2. kms CreateKey — keep KeyMetadata.Arn.
3. Create a VPC with two subnets in two zones and a DB subnet group over them.
4. CreateDBCluster(Engine=aurora-postgresql, DBSubnetGroupName=<group>, BackupRetentionPeriod=1) and poll DescribeDBClusters until Status=available; confirm DBClusterMembers is empty (no CreateDBInstance is made).
5. StartExportTask(ExportTaskIdentifier=<task>, SourceArn=<the cluster's DBClusterArn>, S3BucketName=<bucket>, IamRoleArn=arn:aws:iam::<account>:role/<role>, KmsKeyId=<the ARN from step 2>).
6. Observe HTTP 400 KMSKeyNotAccessibleFault naming that key, where AWS answers HTTP 400 InvalidExportSourceState with "The source cluster <cluster ARN> can't be exported because it doesn't have an instance."
7. Repeat step 5 with a SourceArn whose cluster identifier does not exist to see that the 404 DBClusterNotFoundFault path is already correct.
