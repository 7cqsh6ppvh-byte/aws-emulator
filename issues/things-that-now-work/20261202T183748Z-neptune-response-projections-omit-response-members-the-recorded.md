Issue-Source: trace-sweep-divergence
Issue-Trace: neptune-catalog-describe-db-engine-versions
Issue-Step: task#1
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: neptune-catalog-describe-db-engine-versions neptune-catalog-describe-orderable-db-instance-options neptune-db-cluster-lifecycle-and-custom-endpoint neptune-db-cluster-snapshot-lifecycle neptune-npt-traj-engine-version-catalog-to-create
Issue-Shape-Id: com.amazonaws.neptune#AmazonRDSv19
Issue-Key: neptune|DescribeDBEngineVersions|2xx->2xx|$.DescribeDBEngineVersionsResponse.DescribeDBEngineVersionsResult.DBEngineVersions.DBEngineVersion[*]
Issue-Key: neptune|DescribeOrderableDBInstanceOptions|2xx->2xx|$.DescribeOrderableDBInstanceOptionsResponse.DescribeOrderableDBInstanceOptionsResult.OrderableDBInstanceOptions.OrderableDBInstanceOption[*]
Issue-Key: neptune|CreateDBCluster|2xx->2xx|$.CreateDBClusterResponse.CreateDBClusterResult.DBCluster.CustomDataGroupPresent
Issue-Key: neptune|CreateDBCluster|2xx->2xx|$.CreateDBClusterResponse.CreateDBClusterResult.DBCluster.DocdbAnalyticsEnabled
Issue-Key: neptune|DescribeDBClusters|2xx->2xx|$.DescribeDBClustersResponse.DescribeDBClustersResult.DBClusters.DBCluster.CustomDataGroupPresent
Issue-Key: neptune|DescribeDBClusters|2xx->2xx|$.DescribeDBClustersResponse.DescribeDBClustersResult.DBClusters.DBCluster.DBActivityStreamStatus
Issue-Key: neptune|DescribeDBClusters|2xx->2xx|$.DescribeDBClustersResponse.DescribeDBClustersResult.DBClusters.DBCluster.DocdbAnalyticsEnabled
Issue-Key: neptune|ModifyDBCluster|2xx->2xx|$.ModifyDBClusterResponse.ModifyDBClusterResult.DBCluster.CustomDataGroupPresent
Issue-Key: neptune|ModifyDBCluster|2xx->2xx|$.ModifyDBClusterResponse.ModifyDBClusterResult.DBCluster.DocdbAnalyticsEnabled
Issue-Key: neptune|CreateDBClusterSnapshot|2xx->2xx|$.CreateDBClusterSnapshotResponse.CreateDBClusterSnapshotResult.DBClusterSnapshot.CustomDataGroupPresent
Issue-Key: neptune|DescribeDBClusterSnapshots|2xx->2xx|$.DescribeDBClusterSnapshotsResponse.DescribeDBClusterSnapshotsResult.DBClusterSnapshots.DBClusterSnapshot.FullSnapshotSizeInBytes
Issue-Key: neptune|DescribeDBEngineVersions|2xx->2xx|$.DescribeDBEngineVersionsResponse.DescribeDBEngineVersionsResult.DBEngineVersions.DBEngineVersion.MinorEngineVersion
Issue-Key: neptune|DescribeDBEngineVersions|2xx->2xx|$.DescribeDBEngineVersionsResponse.DescribeDBEngineVersionsResult.DBEngineVersions.DBEngineVersion.SupportsChangeDataCaptureStreams
Issue-Key: neptune|DescribeDBEngineVersions|2xx->2xx|$.DescribeDBEngineVersionsResponse.DescribeDBEngineVersionsResult.DBEngineVersions.DBEngineVersion.SupportsCluster
Issue-Key: neptune|DescribeDBEngineVersions|2xx->2xx|$.DescribeDBEngineVersionsResponse.DescribeDBEngineVersionsResult.DBEngineVersions.DBEngineVersion.SupportsDataGroups
Issue-Key: neptune|DescribeDBEngineVersions|2xx->2xx|$.DescribeDBEngineVersionsResponse.DescribeDBEngineVersionsResult.DBEngineVersions.DBEngineVersion.SupportsEnhancedBinlog
Issue-Key: neptune|DescribeDBEngineVersions|2xx->2xx|$.DescribeDBEngineVersionsResponse.DescribeDBEngineVersionsResult.DBEngineVersions.DBEngineVersion.SupportsRDSProxy
Issue-Commit: b9829c8f19a1be6eea8e72f987daf2d6c7a512ec

# Neptune response projections omit response members the recorded endpoint always emits

> _Note: this issue was identified against the code base at commit `b9829c8f19a1be6eea8e72f987daf2d6c7a512ec`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeDBEngineVersions

## Description
The Neptune control plane is served by the shared Amazon RDS backend (the service's Smithy model is com.amazonaws.neptune, sdkId `neptune`, bound to the amazonrdsv19 service), so the real endpoint serializes the FULL RDS element for every Neptune response shape — DBEngineVersion, OrderableDBInstanceOption, DBCluster and DBClusterSnapshot all carry members that the trimmed com.amazonaws.neptune Smithy model does not declare. The emulator projects only the members it finds in the Neptune model (plus a few it invents), so across the whole Neptune surface the status (200) and the core identifiers are right while the element's member set is short. Every one of the nine causes below is the same defect in a different projection: a response member AWS emits and the emulator omits (and in one case a member AWS omits and the emulator emits).

NINE causes must be closed before this issue is submitted.

Cause 1 of 9 — DescribeDBEngineVersions catalog elements are structurally short.
AWS: recorded behavior only (com.amazonaws.neptune#DBEngineVersion declares only Engine, EngineVersion, DBParameterGroupFamily, DBEngineDescription, DBEngineVersionDescription, DefaultCharacterSet, SupportedCharacterSets, ValidUpgradeTarget, SupportedTimezones, ExportableLogTypes, SupportsLogExportsToCloudwatchLogs, SupportsReadReplica, SupportsGlobalDatabases). The recording shows the endpoint emits, for every DBEngineVersion member of the catalog, the full RDS member set: MajorEngineVersion, MinorEngineVersion, SupportsBabelfish, SupportsRDSProxy, SupportsCertificateRotationWithoutRestart, SupportedEngineModes, SupportedCACertificateIdentifiers, SupportsParallelQuery, SupportsDataGroups, SupportsChangeDataCaptureStreams, SupportsCluster, SupportsLimitlessDatabase, SupportsReadReplica, SupportsGlobalDatabases, DBEngineVersionDescription, DBParameterGroupFamily, plus a ValidUpgradeTarget list whose UpgradeTarget entries likewise carry MajorEngineVersion/MinorEngineVersion/AutoUpgrade/IsMajorVersionUpgrade/SupportsGlobalMinorVersionUpgrade/SupportsSnapshotUpgrade/SupportsIntegrations/SupportsLocalWriteForwarding/SupportsDataGroups/SupportedEngineModes/Description.
Emulator: status 200, but EVERY element of the catalog diverges — all 29 entries DBEngineVersion[0]..DBEngineVersion[28] are reported missing against their expected element, because the member set the emulator serializes is not the member set the endpoint serializes.
Why: a client that selects an engine version by a capability flag (SupportsCluster, SupportsGlobalDatabases, SupportsRDSProxy) or that splits MajorEngineVersion/MinorEngineVersion reads None for every candidate, so version selection and upgrade-path planning silently pick nothing or the wrong version.
Fix: the DescribeDBEngineVersions catalog projection/serializer in the neptune service crate — the DBEngineVersion (and nested UpgradeTarget) element builder must emit the full RDS member set, not just the members the trimmed Neptune model declares.
Traces: neptune-catalog-describe-db-engine-versions#task#1.

Cause 2 of 9 — DescribeOrderableDBInstanceOptions catalog elements are structurally short.
AWS: recorded behavior only (com.amazonaws.neptune#OrderableDBInstanceOption declares Engine, EngineVersion, DBInstanceClass, LicenseModel, AvailabilityZones, MultiAZCapable, ReadReplicaCapable, Vpc, SupportsStorageEncryption, StorageType, SupportsIops, SupportsEnhancedMonitoring, SupportsIAMDatabaseAuthentication, SupportsPerformanceInsights, Min/MaxStorageSize, Min/MaxIopsPerDbInstance, Min/MaxIopsPerGib, SupportsGlobalDatabases, SupportedNetworkTypes). The recording shows the endpoint additionally emits SupportsClusters, SupportsHttpEndpoint, SupportsOptimizedReads, SupportsOptimizedWrites, SupportsAdditionalStorageVolumes, SupportsDedicatedLogVolume, RequiresCustomProcessorFeatures, OutpostCapable, SupportedActivityStreamModes, SupportedEngineModes, SupportsKerberosAuthentication, SupportsStorageThroughput and AvailableProcessorFeatures on each option.
Emulator: status 200, but EVERY option diverges — all 148 entries OrderableDBInstanceOption[0]..[147] are reported missing against their expected element; the emulator's element carries Engine/EngineVersion/DBInstanceClass/LicenseModel/AvailabilityZones/MultiAZCapable/ReadReplicaCapable/Vpc/SupportsStorageEncryption/StorageType/SupportsIops/SupportsStorageThroughput/SupportsEnhancedMonitoring/SupportsIAMDatabaseAuthentication/SupportsPerformanceInsights/AvailableProcessorFeatures/SupportedEngineModes/SupportsKerberosAuthentication/OutpostCapable/SupportedActivityStreamModes/SupportsGlobalDatabases/SupportedNetworkTypes and omits the SupportsClusters / SupportsHttpEndpoint / SupportsOptimizedReads / SupportsOptimizedWrites / SupportsAdditionalStorageVolumes / SupportsDedicatedLogVolume / RequiresCustomProcessorFeatures group.
Why: a client that filters orderable options on SupportsClusters (the flag that says an instance class may join a DB cluster) or on the optimized-reads/writes and dedicated-log-volume flags reads None for every option, so instance-class selection degrades to guessing.
Fix: the DescribeOrderableDBInstanceOptions catalog projection/serializer in the neptune service crate — the OrderableDBInstanceOption element builder must emit the full RDS member set.
Traces: neptune-catalog-describe-orderable-db-instance-options#task#1.

Cause 3 of 9 — CreateDBCluster's DBCluster omits DocdbAnalyticsEnabled and CustomDataGroupPresent.
AWS: recorded behavior only (neither member is declared on com.amazonaws.neptune#DBCluster). The recording shows the endpoint emits both on the created cluster, as booleans defaulting to false for a plain Neptune cluster.
Emulator: status 200, CreateDBClusterResponse.CreateDBClusterResult.DBCluster.DocdbAnalyticsEnabled absent (expected 'false') and .CustomDataGroupPresent absent (expected 'false').
Why: a client that reads the flags off the create response to decide whether analytics/custom data groups are in play gets an absent member rather than a definite false, which deserializes to null in strongly typed SDKs and forces the caller to re-describe or treat the cluster's capability as unknown.
Fix: the DBCluster response projection in the neptune service crate (shared by the Create/Describe/Modify serializers) — both flags must be emitted with their false default.
Traces: neptune-db-cluster-lifecycle-and-custom-endpoint#task#1.

Cause 4 of 9 — DescribeDBClusters' DBCluster omits DBActivityStreamStatus, DocdbAnalyticsEnabled and CustomDataGroupPresent.
AWS: recorded behavior only (none of the three is declared on com.amazonaws.neptune#DBCluster). The recording shows the described cluster carries DBActivityStreamStatus with the activity-stream state of the cluster — 'stopped' for a cluster on which no activity stream was ever started — plus DocdbAnalyticsEnabled and CustomDataGroupPresent as false.
Emulator: status 200, DescribeDBClustersResponse.DescribeDBClustersResult.DBClusters.DBCluster.DBActivityStreamStatus absent (expected 'stopped'), .DocdbAnalyticsEnabled absent (expected 'false'), .CustomDataGroupPresent absent (expected 'false').
Why: a client polling DBActivityStreamStatus to learn whether a database activity stream is stopped/starting/started never sees a state at all, so activity-stream orchestration cannot make progress and the two capability flags again read as unknown instead of false.
Fix: the DBCluster response projection plus the cluster state record in the neptune service crate — the activity-stream status must be part of cluster state and default to 'stopped', and both flags must be serialized.
Traces: neptune-db-cluster-lifecycle-and-custom-endpoint#task#2.

Cause 5 of 9 — ModifyDBCluster's DBCluster omits DocdbAnalyticsEnabled and CustomDataGroupPresent.
AWS: recorded behavior only; the modify response returns the same full DBCluster element as create/describe, including both flags as false.
Emulator: status 200, ModifyDBClusterResponse.ModifyDBClusterResult.DBCluster.DocdbAnalyticsEnabled absent (expected 'false') and .CustomDataGroupPresent absent (expected 'false').
Why: the modify response is the authoritative post-modify view of the cluster; a client that diffs it against the pre-modify describe sees the two members appear/disappear depending on which call it used, so change detection reports spurious drift.
Fix: same shared DBCluster response projection in the neptune service crate — ModifyDBCluster must serialize the identical member set as CreateDBCluster/DescribeDBClusters.
Traces: neptune-db-cluster-lifecycle-and-custom-endpoint#task#9.

Cause 6 of 9 — CreateDBClusterSnapshot's DBClusterSnapshot omits CustomDataGroupPresent.
AWS: recorded behavior only (not declared on com.amazonaws.neptune#DBClusterSnapshot). The recording shows the endpoint emits CustomDataGroupPresent on the created snapshot, false for a snapshot of a cluster with no custom data group.
Emulator: status 200, CreateDBClusterSnapshotResponse.CreateDBClusterSnapshotResult.DBClusterSnapshot.CustomDataGroupPresent absent (expected 'false').
Why: a restore workflow that inspects the snapshot element to decide whether a custom data group must be recreated reads null instead of a definite false.
Fix: the DBClusterSnapshot response projection in the neptune service crate.
Traces: neptune-db-cluster-snapshot-lifecycle#task#1.

Cause 7 of 9 — DescribeDBClusterSnapshots' DBClusterSnapshot omits FullSnapshotSizeInBytes.
AWS: recorded behavior only (not declared on com.amazonaws.neptune#DBClusterSnapshot). The recording shows the endpoint emits FullSnapshotSizeInBytes on the described snapshot — the snapshot's full size in bytes, 0 for a snapshot of an empty cluster.
Emulator: status 200, DescribeDBClusterSnapshotsResponse.DescribeDBClusterSnapshotsResult.DBClusterSnapshots.DBClusterSnapshot.FullSnapshotSizeInBytes absent (expected '0').
Why: a client that reports or budgets on snapshot size reads no size at all; a numeric member that is absent rather than zero makes cost/capacity arithmetic fail instead of yielding zero.
Fix: the DBClusterSnapshot response projection plus the snapshot state record in the neptune service crate — the snapshot's full size must be tracked and serialized.
Traces: neptune-db-cluster-snapshot-lifecycle#task#3.

Cause 8 of 9 — the single-version DescribeDBEngineVersions response (filtered by Engine/EngineVersion) is short six members.
AWS: recorded behavior only; the filtered single-element response carries the same full RDS member set as the catalog, including SupportsRDSProxy, SupportsDataGroups, MinorEngineVersion, SupportsChangeDataCaptureStreams, SupportsCluster and SupportsEnhancedBinlog.
Emulator: status 200, but DescribeDBEngineVersionsResponse.DescribeDBEngineVersionsResult.DBEngineVersions.DBEngineVersion omits SupportsRDSProxy (expected 'false'), SupportsDataGroups (expected 'false'), MinorEngineVersion (expected the version's minor component, e.g. '8.0' for engine version 1.4.8.0), SupportsChangeDataCaptureStreams (expected 'false'), SupportsCluster (expected 'false') and SupportsEnhancedBinlog (expected 'false').
Why: this is the call a client makes right before CreateDBCluster to validate the engine version it is about to request; with MinorEngineVersion and the capability flags absent, the pre-create validation step reads nothing it can check and proceeds blind. It also shows the omission is in the element builder itself, not only in the bulk catalog path.
Fix: the same DBEngineVersion element builder in the neptune service crate, on the filtered DescribeDBEngineVersions path — MinorEngineVersion must be derived from the engine version and the capability flags emitted with their defaults.
Traces: neptune-npt-traj-engine-version-catalog-to-create#task#1.

Cause 9 of 9 — DescribeOrderableDBInstanceOptions for db.serverless both omits members AWS emits and emits AvailabilityZones AWS does not.
AWS: recorded behavior only; for the serverless orderable option the endpoint emits SupportsClusters, SupportsHttpEndpoint, SupportsOptimizedReads, SupportsOptimizedWrites, SupportsAdditionalStorageVolumes, SupportsDedicatedLogVolume and RequiresCustomProcessorFeatures, and emits NO AvailabilityZones member for that option.
Emulator: status 200, but both affected options (OrderableDBInstanceOption[0] and [1]) diverge: the emulator's element lacks the SupportsClusters/SupportsHttpEndpoint/optimized-reads-and-writes/additional-storage-volumes/dedicated-log-volume/RequiresCustomProcessorFeatures group and additionally carries an AvailabilityZones list (us-west-2a..us-west-2d) that the recorded serverless option does not have.
Why: a client choosing a serverless instance class cannot read SupportsClusters, and the spurious AvailabilityZones makes the serverless option look AZ-pinned, so placement logic constrains a class that is not AZ-scoped.
Fix: the DescribeOrderableDBInstanceOptions projection in the neptune service crate — per-instance-class member selection must match the endpoint's, including suppressing AvailabilityZones on the serverless option.
Traces: neptune-npt-traj-engine-version-catalog-to-create#task#4.

No open issue covers these: the nearest neighbours are 'DescribeDBEngineVersions serves a synthetic engine-version catalog ...' (20261108T233943Z, service rds — a different service token and about catalog CONTENT, not Neptune's omitted members) and 'Neptune DBCluster projection publishes the emulator's listener port instead of the engine's default 8182' (20261116T010226Z — the Port VALUE, not an absent member).

## Evidence
Replay of trace set simparity-wire-aws-v1: 181 steps, 172 passed, 9 mismatched (score 95.0%), emulator up (/__admin/health 200). All 9 mismatches are service=neptune, verdict=mismatch, expected_status 200 / actual_status 200 — the fault is the serialized member set, never the status.

1. neptune-catalog-describe-db-engine-versions#task#1 — DescribeDBEngineVersions. detail: '$.DescribeDBEngineVersionsResponse.DescribeDBEngineVersionsResult.DBEngineVersions.DBEngineVersion[0]: missing (expected {... SupportsBabelfish, MajorEngineVersion, SupportsRDSProxy, DBEngineVersionDescription, SupportsCertificateRotationWithoutRestart, SupportedEngineModes, SupportedCACertificateIdentifiers, SupportsGlobalDatabases, DBParameterGroupFamily, SupportsParallelQuery, SupportsDataGroups, MinorEngineVersion, Engine, SupportsChangeDataCaptureStreams, EngineVersion, SupportsReadReplica, SupportsCluster, SupportsLimitlessDatabase, ValidUpgradeTarget{UpgradeTarget[...]}})'. Diverging keys: DBEngineVersion[0] through DBEngineVersion[28] — all 29 catalog entries.

2. neptune-catalog-describe-orderable-db-instance-options#task#1 — DescribeOrderableDBInstanceOptions. detail for OrderableDBInstanceOption[0] (db.r5.12xlarge): expected carries OutpostCapable, SupportsStorageThroughput, SupportsAdditionalStorageVolumes, SupportedEngineModes, SupportsGlobalDatabases, SupportsClusters, SupportsHttpEndpoint, SupportedActivityStreamModes, SupportsOptimizedReads, SupportsOptimizedWrites, SupportsEnhancedMonitoring, RequiresCustomProcessorFeatures, SupportsDedicatedLogVolume, ...; got the same element WITHOUT SupportsClusters/SupportsHttpEndpoint/SupportsOptimizedReads/SupportsOptimizedWrites/SupportsAdditionalStorageVolumes/SupportsDedicatedLogVolume/RequiresCustomProcessorFeatures. Diverging keys: OrderableDBInstanceOption[0] through [147].

3. neptune-db-cluster-lifecycle-and-custom-endpoint#task#1 — CreateDBCluster. detail: '$...DBCluster.DocdbAnalyticsEnabled: missing (expected "false", got None)' and '$...DBCluster.CustomDataGroupPresent: missing (expected "false", got None)'.

4. neptune-db-cluster-lifecycle-and-custom-endpoint#task#2 — DescribeDBClusters. detail: '$...DBCluster.DBActivityStreamStatus: missing (expected "stopped", got None)', '$...DBCluster.DocdbAnalyticsEnabled: missing (expected "false", got None)', '$...DBCluster.CustomDataGroupPresent: missing (expected "false", got None)'.

5. neptune-db-cluster-lifecycle-and-custom-endpoint#task#9 — ModifyDBCluster. detail: '$...DBCluster.DocdbAnalyticsEnabled: missing (expected "false", got None)', '$...DBCluster.CustomDataGroupPresent: missing (expected "false", got None)'.

6. neptune-db-cluster-snapshot-lifecycle#task#1 — CreateDBClusterSnapshot. detail: '$...DBClusterSnapshot.CustomDataGroupPresent: missing (expected "false", got None)'.

7. neptune-db-cluster-snapshot-lifecycle#task#3 — DescribeDBClusterSnapshots. detail: '$...DBClusterSnapshot.FullSnapshotSizeInBytes: missing (expected "0", got None)'.

8. neptune-npt-traj-engine-version-catalog-to-create#task#1 — DescribeDBEngineVersions. detail: SupportsRDSProxy, SupportsDataGroups, MinorEngineVersion (expected '8.0'), SupportsChangeDataCaptureStreams, SupportsCluster and SupportsEnhancedBinlog all 'missing ... got None' on $.DescribeDBEngineVersionsResponse.DescribeDBEngineVersionsResult.DBEngineVersions.DBEngineVersion.

9. neptune-npt-traj-engine-version-catalog-to-create#task#4 — DescribeOrderableDBInstanceOptions. detail for OrderableDBInstanceOption[0] (db.serverless): expected element has NO AvailabilityZones and DOES have SupportsClusters/SupportsHttpEndpoint/SupportsOptimizedReads/SupportsOptimizedWrites/SupportsAdditionalStorageVolumes/SupportsDedicatedLogVolume/RequiresCustomProcessorFeatures; got an element WITH AvailabilityZones {us-west-2a, us-west-2b, us-west-2c, us-west-2d} and without that group. Diverging keys: OrderableDBInstanceOption[0] and [1].

Model evidence (smithy_query, services/service-com-amazonaws-neptune-amazonrdsv19/smithy-model/com-amazonaws-neptune-amazonrdsv19.json): com.amazonaws.neptune#DBEngineVersion, #OrderableDBInstanceOption, #DBCluster and #DBClusterSnapshot declare NONE of DocdbAnalyticsEnabled, CustomDataGroupPresent, DBActivityStreamStatus, FullSnapshotSizeInBytes, MinorEngineVersion, SupportsRDSProxy, SupportsDataGroups, SupportsChangeDataCaptureStreams, SupportsCluster, SupportsEnhancedBinlog, SupportsClusters, SupportsHttpEndpoint, SupportsOptimizedReads, SupportsOptimizedWrites, SupportsAdditionalStorageVolumes, SupportsDedicatedLogVolume or RequiresCustomProcessorFeatures — these are recorded-behavior members the shared RDS backend emits for the Neptune surface, which is why a model-driven projection drops exactly them.

## Steps to Reproduce
1. git clone the repo and boot the emulator built from that checkout.
2. Replay trace set simparity-wire-aws-v1 (replay_wire_corpus). 9 of 181 steps mismatch, all service=neptune.
3. Catalog projections: replay neptune-catalog-describe-db-engine-versions step task#1 and neptune-catalog-describe-orderable-db-instance-options step task#1 — i.e. POST the Query-protocol Action=DescribeDBEngineVersions (Engine=neptune) and Action=DescribeOrderableDBInstanceOptions (Engine=neptune) to the neptune endpoint and compare each DBEngineVersion / OrderableDBInstanceOption element's member set with the fixture: every element diverges.
4. Cluster projections: replay neptune-db-cluster-lifecycle-and-custom-endpoint steps task#1 (CreateDBCluster), task#2 (DescribeDBClusters) and task#9 (ModifyDBCluster) and check the DBCluster element for DocdbAnalyticsEnabled, CustomDataGroupPresent and (on describe) DBActivityStreamStatus — all absent.
5. Snapshot projections: replay neptune-db-cluster-snapshot-lifecycle steps task#1 (CreateDBClusterSnapshot) and task#3 (DescribeDBClusterSnapshots) and check the DBClusterSnapshot element for CustomDataGroupPresent and FullSnapshotSizeInBytes — both absent.
6. Filtered catalog: replay neptune-npt-traj-engine-version-catalog-to-create steps task#1 (DescribeDBEngineVersions filtered to one engine version) and task#4 (DescribeOrderableDBInstanceOptions including db.serverless) — the single DBEngineVersion lacks MinorEngineVersion and five capability flags, and the db.serverless option lacks the SupportsClusters group while carrying an AvailabilityZones list the recording does not have.
7. After the fix, re-replay all eight fixture#step bindings named in trace_ids plus the representative neptune-catalog-describe-db-engine-versions#task#1.
