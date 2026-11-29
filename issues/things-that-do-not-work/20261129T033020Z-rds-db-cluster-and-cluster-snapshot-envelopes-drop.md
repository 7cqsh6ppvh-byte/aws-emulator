Issue-Source: trace-sweep-divergence
Issue-Trace: rds-aurora-serverless-data-api-managed-secret-sql-round-trip
Issue-Step: task#9
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: rds-aurora-serverless-data-api-managed-secret-sql-round-trip rds-aurora-serverless-v2-config-read-back rds-db-cluster-aurora-mysql-provider-explicit-flags-one-writer-tags-and-not-found rds-db-cluster-lifecycle rds-db-cluster-lifecycle-with-snapshot rds-delete-requires-final-snapshot-param rds-duplicate-create-error rds-multi-cluster-isolation rds-db-cluster-state-roles-and-capacity-operations rds-global-cluster-delete-with-member
Issue-Shape-Id: com.amazonaws.rds#AmazonRDSv19
Issue-Key: rds|DescribeDBClusters|2xx->2xx|$.DescribeDBClustersResponse.DescribeDBClustersResult.DBClusters.DBCluster.CustomDataGroupPresent
Issue-Key: rds|DescribeDBClusters|2xx->2xx|$.DescribeDBClustersResponse.DescribeDBClustersResult.DBClusters.DBCluster.DBActivityStreamStatus
Issue-Key: rds|DescribeDBClusters|2xx->2xx|$.DescribeDBClustersResponse.DescribeDBClustersResult.DBClusters.DBCluster.DocdbAnalyticsEnabled
Issue-Key: rds|CreateDBCluster|2xx->2xx|$.CreateDBClusterResponse.CreateDBClusterResult.DBCluster.CustomDataGroupPresent
Issue-Key: rds|CreateDBCluster|2xx->2xx|$.CreateDBClusterResponse.CreateDBClusterResult.DBCluster.DocdbAnalyticsEnabled
Issue-Key: rds|DeleteDBCluster|2xx->2xx|$.DeleteDBClusterResponse.DeleteDBClusterResult.DBCluster.CustomDataGroupPresent
Issue-Key: rds|DeleteDBCluster|2xx->2xx|$.DeleteDBClusterResponse.DeleteDBClusterResult.DBCluster.DocdbAnalyticsEnabled
Issue-Key: rds|ModifyDBCluster|2xx->2xx|$.ModifyDBClusterResponse.ModifyDBClusterResult.DBCluster.CustomDataGroupPresent
Issue-Key: rds|ModifyDBCluster|2xx->2xx|$.ModifyDBClusterResponse.ModifyDBClusterResult.DBCluster.DocdbAnalyticsEnabled
Issue-Key: rds|CreateDBCluster|2xx->2xx|$.CreateDBClusterResponse.CreateDBClusterResult.DBCluster.GlobalClusterResourceId
Issue-Key: rds|CreateDBClusterSnapshot|2xx->2xx|$.CreateDBClusterSnapshotResponse.CreateDBClusterSnapshotResult.DBClusterSnapshot.CustomDataGroupPresent
Issue-Key: rds|DescribeDBClusterSnapshots|2xx->2xx|$.DescribeDBClusterSnapshotsResponse.DescribeDBClusterSnapshotsResult.DBClusterSnapshots.DBClusterSnapshot.FullSnapshotSizeInBytes
Issue-Key: rds|DeleteDBClusterSnapshot|2xx->2xx|$.DeleteDBClusterSnapshotResponse.DeleteDBClusterSnapshotResult.DBClusterSnapshot.CustomDataGroupPresent
Issue-Related: 20261108T233943Z-rds-db-cluster-envelopes-report-the-emulator-s-random.md
Issue-Commit: 34b3534f05050f63bbe7bf08922dbda3b89b0e7d

# rds DB cluster and cluster-snapshot envelopes drop recorded members and republish the ephemeral listener port

> _Note: this issue was identified against the code base at commit `34b3534f05050f63bbe7bf08922dbda3b89b0e7d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeDBClusters

## Description
Every DBCluster and DBClusterSnapshot envelope the emulator serializes is incomplete: a set of members AWS always emits on these shapes is absent, and on the DBCluster shape the modeled Port member still carries the emulator's OS-assigned data listener port rather than the cluster's engine port. The same serializer defect surfaces on eight distinct operations, which is 8 causes in this bundle.

Cause 1 of 8: DescribeDBClusters.
AWS: Smithy: DBCluster$Port (IntegerOptional) is documented as 'The port that the database engine is listening on', and CreateDBClusterMessage$Port documents the defaults 'RDS for MySQL and Aurora MySQL - 3306; RDS for PostgreSQL and Aurora PostgreSQL - 5432', so a read-back reports the engine port the cluster was created with, never a per-boot value. The members DBActivityStreamStatus, DocdbAnalyticsEnabled and CustomDataGroupPresent are not in the checked-in Smithy DBCluster shape: recorded behavior only — the recording shows AWS emitting DBActivityStreamStatus='stopped' (the activity-stream state of a cluster that has never had one started), DocdbAnalyticsEnabled='false' and CustomDataGroupPresent='false' on every DBCluster read.
Emulator: DescribeDBClusters answers 200 but omits DBActivityStreamStatus, DocdbAnalyticsEnabled and CustomDataGroupPresent entirely, and reports DBClusters.DBCluster.Port as the ephemeral listener port (a per-boot value, recorded as 33715 where the aurora-postgresql cluster's 5432 was expected).
Why: a client that reads these flags to decide whether to stop an activity stream, or that builds a connection string from the described cluster's Port, gets an absent field it must treat as unknown and a port no database engine is listening on, so discovery-then-connect and activity-stream flows both break.
Fix: the DBCluster envelope serializer and the cluster state it reads from — the stored engine port must be rendered, and the three always-present flags must be populated from cluster state.
Traces: rds-aurora-serverless-data-api-managed-secret-sql-round-trip#task#9 (10 steps in the cluster, also rds-aurora-serverless-v2-config-read-back#task#2, rds-db-cluster-lifecycle#task#4, rds-multi-cluster-isolation#task#3).

Cause 2 of 8: CreateDBCluster.
AWS: as cause 1 — the create response echoes the request's Port or the engine default (3306 for aurora-mysql) and carries DocdbAnalyticsEnabled='false' and CustomDataGroupPresent='false' (recorded behavior only; not in the checked-in DBCluster shape).
Emulator: CreateDBCluster answers 200 with those two members missing and Port set to the ephemeral listener port (recorded 39641 where 3306 was expected).
Why: a client that dials (Endpoint, Port) straight out of the create response cannot reach any engine.
Fix: the CreateDBCluster handler's envelope construction, same serializer as cause 1.
Traces: rds-db-cluster-aurora-mysql-provider-explicit-flags-one-writer-tags-and-not-found#task#5 (also rds-db-cluster-lifecycle-with-snapshot#task#1, rds-db-cluster-state-roles-and-capacity-operations#setup#1, rds-multi-cluster-isolation#setup#1 and #setup#2).

Cause 3 of 8: DeleteDBCluster.
AWS: DeleteDBCluster returns the envelope of the cluster being deleted, with the same Port and the same DocdbAnalyticsEnabled / CustomDataGroupPresent members it reported while available.
Emulator: 200 with both members missing and Port = the ephemeral listener port (recorded 39641 where 3306 was expected).
Why: a client that keeps the terminal envelope for audit records a configuration the cluster never had.
Fix: the delete path must re-serialize stored cluster state, not re-synthesize it.
Traces: rds-db-cluster-aurora-mysql-provider-explicit-flags-one-writer-tags-and-not-found#task#19 (also rds-db-cluster-lifecycle#teardown#6, rds-db-cluster-lifecycle-with-snapshot#teardown#10, rds-db-cluster-state-roles-and-capacity-operations#teardown#13, rds-multi-cluster-isolation#teardown#5 and #teardown#6).

Cause 4 of 8: ModifyDBCluster.
AWS: ModifyDBCluster returns the modified cluster's DBCluster envelope, unchanged members included — Port stays the engine port and DocdbAnalyticsEnabled / CustomDataGroupPresent are present.
Emulator: 200 with DocdbAnalyticsEnabled and CustomDataGroupPresent missing and Port = the ephemeral listener port (recorded 44227 where 3306 was expected).
Why: a modify-then-use client is handed the unusable port on the very response it is expected to act on.
Fix: the ModifyDBCluster handler's envelope construction.
Traces: rds-db-cluster-lifecycle-with-snapshot#task#3.

Cause 5 of 8: CreateDBCluster for a cluster joined to a global cluster additionally omits GlobalClusterResourceId.
AWS: recorded behavior only (GlobalClusterResourceId is not in the checked-in DBCluster shape) — when CreateDBCluster is given a GlobalClusterIdentifier, the recording shows the response carrying GlobalClusterResourceId, the immutable resource id of the global cluster the new cluster joined, alongside the cause-2 members.
Emulator: 200 with GlobalClusterResourceId, DocdbAnalyticsEnabled and CustomDataGroupPresent all missing and Port = the ephemeral listener port (recorded 46069 where 3306 was expected).
Why: a client cannot correlate the member cluster back to the global cluster's resource id, so cross-region global-database bookkeeping has nothing to key on.
Fix: the CreateDBCluster handler must propagate the resolved global cluster's resource id into the DBCluster envelope.
Traces: rds-global-cluster-delete-with-member#task#7.

Cause 6 of 8: CreateDBClusterSnapshot omits CustomDataGroupPresent.
AWS: recorded behavior only (the checked-in Smithy DBClusterSnapshot shape has no such member) — the recording shows AWS emitting CustomDataGroupPresent='false' on the snapshot envelope.
Emulator: 200 with DBClusterSnapshot.CustomDataGroupPresent absent.
Why: a client that branches on the flag must treat 'absent' as unknown and cannot distinguish a snapshot with no custom data group from one it failed to read.
Fix: the DBClusterSnapshot envelope serializer.
Traces: rds-db-cluster-lifecycle-with-snapshot#task#4.

Cause 7 of 8: DescribeDBClusterSnapshots omits FullSnapshotSizeInBytes.
AWS: recorded behavior only (not in the checked-in DBClusterSnapshot shape) — the recording shows AWS reporting FullSnapshotSizeInBytes on each described snapshot; for a snapshot of a freshly created, empty cluster the recorded value is 0.
Emulator: 200 with DBClusterSnapshots.DBClusterSnapshot.FullSnapshotSizeInBytes absent.
Why: a client sizing restores or billing from the snapshot listing has no size to read.
Fix: the DescribeDBClusterSnapshots serializer must render the stored snapshot size.
Traces: rds-db-cluster-lifecycle-with-snapshot#task#5.

Cause 8 of 8: DeleteDBClusterSnapshot omits CustomDataGroupPresent.
AWS: as cause 6 — the delete response returns the snapshot envelope with the same members.
Emulator: 200 with DBClusterSnapshot.CustomDataGroupPresent absent.
Why: the terminal snapshot envelope is incomplete in the same way as the create one, so neither path can be relied on.
Fix: same DBClusterSnapshot serializer as cause 6.
Traces: rds-db-cluster-lifecycle-with-snapshot#teardown#8.

The open issue 20261126T074046Z-rds-db-cluster-envelopes-publish-an-ephemeral-listener.md describes the ephemeral-port/endpoint-host half of causes 1-3, but its replay keys are the Endpoint / ReaderEndpoint keys; none of the eight divergence keys above (Port plus the missing members, and the whole snapshot envelope) is carried by it or by any other open issue, so it does not cover this finding.

## Evidence
DescribeDBClusters (rds-aurora-serverless-data-api-managed-secret-sql-round-trip#task#9): expected 200 / actual 200, but $...DBClusters.DBCluster.DBActivityStreamStatus missing (expected 'stopped'), .DocdbAnalyticsEnabled missing (expected 'false'), .CustomDataGroupPresent missing (expected 'false'), .Port expected '5432' got '33715'. 10 steps affected.
CreateDBCluster (rds-db-cluster-aurora-mysql-provider-explicit-flags-one-writer-tags-and-not-found#task#5): .DocdbAnalyticsEnabled missing, .CustomDataGroupPresent missing, .Port expected '3306' got '39641'. 5 steps affected.
DeleteDBCluster (rds-db-cluster-aurora-mysql-provider-explicit-flags-one-writer-tags-and-not-found#task#19): same three keys, .Port expected '3306' got '39641'. 6 steps affected.
ModifyDBCluster (rds-db-cluster-lifecycle-with-snapshot#task#3): same three keys, .Port expected '3306' got '44227'.
CreateDBCluster (rds-global-cluster-delete-with-member#task#7): .GlobalClusterResourceId missing (expected a shaped id), .DocdbAnalyticsEnabled missing, .CustomDataGroupPresent missing, .Port expected '3306' got '46069'.
CreateDBClusterSnapshot (rds-db-cluster-lifecycle-with-snapshot#task#4): $...DBClusterSnapshot.CustomDataGroupPresent missing (expected 'false').
DescribeDBClusterSnapshots (rds-db-cluster-lifecycle-with-snapshot#task#5): $...DBClusterSnapshots.DBClusterSnapshot.FullSnapshotSizeInBytes missing (expected '0').
DeleteDBClusterSnapshot (rds-db-cluster-lifecycle-with-snapshot#teardown#8): $...DBClusterSnapshot.CustomDataGroupPresent missing (expected 'false').
The actual Port values (33715 / 39641 / 44227 / 46069) differ per cluster and per boot, while the expected values are exactly the engine defaults for the cluster's engine (3306 aurora-mysql, 5432 aurora-postgresql) — the signature of the local listener port being published instead of the engine port.

## Steps to Reproduce
1. Replay fixture rds-aurora-serverless-data-api-managed-secret-sql-round-trip step task#9 (DescribeDBClusters on an aurora-postgresql cluster) and check that DBCluster carries DBActivityStreamStatus, DocdbAnalyticsEnabled and CustomDataGroupPresent and that Port is 5432.
2. Replay rds-db-cluster-aurora-mysql-provider-explicit-flags-one-writer-tags-and-not-found steps task#5 (CreateDBCluster) and task#19 (DeleteDBCluster) and check the same members plus Port = 3306.
3. Replay rds-db-cluster-lifecycle-with-snapshot step task#3 (ModifyDBCluster) for the same members.
4. Replay rds-global-cluster-delete-with-member step task#7 (CreateDBCluster with a GlobalClusterIdentifier) and check GlobalClusterResourceId is present.
5. Replay rds-db-cluster-lifecycle-with-snapshot steps task#4, task#5 and teardown#8 and check DBClusterSnapshot.CustomDataGroupPresent and FullSnapshotSizeInBytes.
