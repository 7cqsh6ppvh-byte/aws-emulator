Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: rds.delete-cluster-automated-backup-boundary
Issue-Shape-Id: com.amazonaws.rds#AmazonRDSv19
Issue-Key: rds.delete-cluster-automated-backup-boundary|run#20|AssertionError|assert err_replay.get("Message") == (
Issue-Commit: 6d33042255db760cddf5b7ff7cee676c2262a503

# rds: REOPENS — the repeat DeleteDBClusterAutomatedBackup refusal words a known-but-already-removed resource id with the never-existed sentence

> _Note: this issue was identified against the code base at commit `6d33042255db760cddf5b7ff7cee676c2262a503`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DeleteDBClusterAutomatedBackup

## Description
REOPENS 20261203T090000Z-rds-three-remainders-cluster-replica-promotion-enhanced-monitoring-and-the-cluster-backup-refusal.md: its fix left the call refused. That report's Cause 3 carries this exact replay key (rds.delete-cluster-automated-backup-boundary|run#20|AssertionError) and says the recorded sentence was not known; the replay now discloses it, so this report supplies it.

Cause 1 of 1: DeleteDBClusterAutomatedBackup answers ONE sentence for both not-found conditions, where AWS words them differently.

AWS: Smithy (services/service-com-amazonaws-rds-amazonrdsv19/smithy-model/com-amazonaws-rds-amazonrdsv19.json) models DeleteDBClusterAutomatedBackup with the single required input member DbClusterResourceId and the errors DBClusterAutomatedBackupNotFoundFault (errorKind client, httpError 404, awsQueryError code DBClusterAutomatedBackupNotFoundFault) and InvalidDBClusterAutomatedBackupStateFault (client, 400). The model carries no message template for the fault, so the message below is recorded behavior only, taken from the behavioral check's assertion: AWS refuses BOTH conditions with HTTP 404 and Code DBClusterAutomatedBackupNotFoundFault but words them differently.
  (a) A DbClusterResourceId whose retained automated backup this Region HELD and that has already been deleted (a repeated delete): fixed text "The DB cluster automated backups weren't found for: " followed by the DbClusterResourceId taken verbatim from the request, and NO trailing period.
  (b) A DbClusterResourceId that never named a cluster of the Region: fixed text "The DB cluster automated backups weren't found for the following DB cluster resource id: " followed by the DbClusterResourceId from the request, and a trailing ".".
The resource id itself is a per-run value (the recording's cluster-P3Z424B0AGL6IREF08KSQO19X6 is one run's id, not part of the requirement); the two fixed texts and which condition each belongs to are the requirement.

Emulator: the backup boundary itself works (the retained backup appears after DeleteDBCluster(DeleteAutomatedBackups=false), the first delete removes it, the repeat is refused 404 with the right Code), but the message for condition (a) is the condition-(b) sentence: Type Sender, Code DBClusterAutomatedBackupNotFoundFault, Message "The DB cluster automated backups weren't found for the following DB cluster resource id: <DbClusterResourceId>." The two conditions are not distinguished, so only one of the two sentences can ever be served. (The earlier fix answered the model's own statement, "No automated backup for this DB cluster was found."; it now answers wording (b) for both.)

Why: a client or operator tool that reads the message — the only part of this refusal that distinguishes "the backup you had is gone" from "that resource id never existed here" — is told an id it legitimately held was never known to the Region. Both conditions share the Code and the status, so the message is the whole signal, and any test or runbook that asserts the repeated-delete sentence fails against the emulator.

Fix: the refusal-message construction of the DeleteDBClusterAutomatedBackup handler in the RDS crate (services/service-com-amazonaws-rds-amazonrdsv19/src/ops/delete_db_cluster_automated_backup.rs, over the cluster automated-backup state in src/state/cluster_automated_backups.rs): the not-found path must branch on whether the DbClusterResourceId is one the service knows (its backup record existed and was removed) or one it never held, and word the two sentences above, with the id taken from the request.

Traces: rds.delete-cluster-automated-backup-boundary (the assertion on the repeat delete's Message; the never-existed-id assertion that follows it is never reached).

## Evidence
Behavioral suite simparity-behavioral-aws-v1 replayed against the emulator built from this checkout (657/752 passed).

  [mismatch] rds.delete-cluster-automated-backup-boundary
  check_rds_delete_cluster_automated_backup_boundary.py, run(), line 165:
    assert err_replay.get("Message") == (f"The DB cluster automated backups weren't found for: {resource_id}")
  AssertionError: {'Type': 'Sender', 'Code': 'DBClusterAutomatedBackupNotFoundFault', 'Message': "The DB cluster automated backups weren't found for the following DB cluster resource id: cluster-P3Z424B0AGL6IREF08KSQO19X6."}

Expected (AWS, for a repeated delete of a resource id whose backup was held and removed): HTTP 404, Code DBClusterAutomatedBackupNotFoundFault, Message "The DB cluster automated backups weren't found for: <DbClusterResourceId>" (no trailing period).
Actual (emulator): HTTP 404, Code DBClusterAutomatedBackupNotFoundFault, Message "The DB cluster automated backups weren't found for the following DB cluster resource id: <DbClusterResourceId>." — which is the sentence AWS reserves for an id that never existed (the check's next assertion, lines 162-165 of the same file, is the one that expects that longer sentence).

The resource id in the output is this run's generated value and is not a requirement; the fixed text of each sentence is.

## Steps to Reproduce
1. git_clone, then run_behavioral_suite and read the failing check rds.delete-cluster-automated-backup-boundary.
2. CreateDBCluster(Engine=aurora-mysql, BackupRetentionPeriod=1, DBSubnetGroupName=<group>) and poll DescribeDBClusters until Status=available; keep DbClusterResourceId.
3. Poll DescribeDBClusterAutomatedBackups(DBClusterIdentifier=<cluster>) until a backup record exists.
4. DeleteDBCluster(SkipFinalSnapshot=true, DeleteAutomatedBackups=false); poll DescribeDBClusterAutomatedBackups(DbClusterResourceId=<resource id>) until the record reads Status=retained.
5. DeleteDBClusterAutomatedBackup(DbClusterResourceId=<resource id>) — succeeds; the record then reads as gone.
6. Call DeleteDBClusterAutomatedBackup(DbClusterResourceId=<resource id>) AGAIN and compare Error.Message with "The DB cluster automated backups weren't found for: <resource id>".
7. Call it once more with a synthetic id that never existed ("cluster-" + 26 upper-case hex chars) and confirm that one, and only that one, is worded "The DB cluster automated backups weren't found for the following DB cluster resource id: <id>."
