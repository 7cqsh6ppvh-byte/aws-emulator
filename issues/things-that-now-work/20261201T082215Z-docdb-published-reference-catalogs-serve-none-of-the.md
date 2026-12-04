Issue-Source: trace-sweep-divergence
Issue-Trace: docdb-catalog-describe-db-engine-versions
Issue-Step: task#1
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: docdb-catalog-describe-db-engine-versions docdb-catalog-describe-orderable-db-instance-options
Issue-Shape-Id: com.amazonaws.docdb#AmazonRDSv19
Issue-Key: docdb|DescribeDBEngineVersions|2xx->2xx|$.DescribeDBEngineVersionsResponse.DescribeDBEngineVersionsResult.DBEngineVersions.DBEngineVersion[*]
Issue-Key: docdb|DescribeOrderableDBInstanceOptions|2xx->2xx|$.DescribeOrderableDBInstanceOptionsResponse.DescribeOrderableDBInstanceOptionsResult.OrderableDBInstanceOptions.OrderableDBInstanceOption[*]
Issue-Commit: 743fb76da21a302763cfc3f74f31e15ca25f077c

# DocDB published reference catalogs serve none of the recorded engine-version records and omit OrderableDBInstanceOption elements

## Resolution

Both reports are served by the Amazon RDS view of the shared `rds` front door, because an SDK
DocumentDB client signs `rds` and the resolved routing key is therefore `rds`
(`services/service-com-amazonaws-rds-amazonrdsv19/src/service.rs`); the file pointers below name
the DocumentDB view's own projections, which no recorded client reaches.

* The ELEMENT SET of both reports — what both causes report — is FIXED. A record of this door's
  published engine-version and orderable-option catalogs now carries, for an engine whose own
  control plane publishes a capability catalog, every capability that catalog holds, including the
  ones no model of this door declares a member for: `MinorEngineVersion`, `SupportsRDSProxy` and
  `SupportsCluster` on a `DBEngineVersion`, `MajorEngineVersion`, `MinorEngineVersion` and
  `SupportsSnapshotUpgrade` on each of its upgrade targets, and `SupportsOptimizedReads`,
  `SupportsOptimizedWrites` and `RequiresCustomProcessorFeatures` on an orderable option — each
  read from the one shared catalog `service_common::docdb_engine_catalog`, which already held
  them unread. The projection is `services/common/src/rds_front_door_catalog_elements.rs`, pinned
  by `services/service-com-amazonaws-rds-amazonrdsv19/tests/all/front_door_catalog_elements.rs`
  and `core/router/tests/all/rds_front_door_catalog_elements.rs`. The engine-version report also
  publishes all eight recorded releases, so cause 1's "no record at any position" is no longer
  the behaviour.
* Two RESIDUALS are DECLINED, and the two replay keys are still red on them:
  * the orderable-option list's ROW SET: the recording carries 66 option records where the
    published instance-class table yields 62 for that release, and the first position the two
    lists disagree at is class index 20 (`db.r6gd.large`). That is the "which records" half,
    owned by the class-table lineage (20261126T061759Z added the `r6gd` family); the recorded
    class names are withheld by the replay, and
    `core/router/tests/all/rds_front_door_document_orderable_classes.rs` pins `db.r6gd.large` as
    orderable, so the row set cannot be changed on inference. Replay evidence of the element fix:
    the first divergence of that unit moved from position [0] to position [40], so positions
    [0]..[39] now match element for element.
  * the engine-version record's remaining difference: every element this report quotes for the
    first record is served with the recorded value (verified over the served XML), and so are all
    nine elements of each of its five upgrade targets, with the recorded eight records; the
    replay withholds every other recorded value, so what still differs cannot be located from the
    evidence.

> _Note: this issue was identified against the code base at commit `743fb76da21a302763cfc3f74f31e15ca25f077c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeDBEngineVersions, DescribeOrderableDBInstanceOptions

## Description
TWO net-new wire divergences in the docdb read-only reference catalogs, one shared fault: the catalog projections of this view serve a record set that is not the one the shared Amazon RDS front door publishes for this engine — the engine-version report carries none of the recorded records at all, and every orderable-instance-option record is served with only part of the element set AWS puts on it. Both statuses are 200 and no error is involved. Both causes must be closed before this issue is submitted.

Shared AWS grounding: smithy_query(query='operation', operation='DescribeDBEngineVersions,DescribeOrderableDBInstanceOptions') shows both operations model no errors and return a list plus a Marker, and smithy_query(query='shape', shape='DBEngineVersion,OrderableDBInstanceOption') shows the model declares only a SUBSET of what the recordings carry: DBEngineVersion has no MajorEngineVersion/MinorEngineVersion/SupportsBabelfish/SupportsRDSProxy/SupportsGlobalDatabases/SupportsCluster/SupportsParallelQuery/SupportsReadReplica/SupportsDataGroups/SupportsLimitlessDatabase member, and OrderableDBInstanceOption declares only Engine, EngineVersion, DBInstanceClass, LicenseModel, AvailabilityZones, Vpc and StorageType. For those extra elements the requirement is RECORDED BEHAVIOR ONLY: DocumentDB is served by the shared Amazon RDS front door, whose awsQuery projection emits them on every record, and the values are engine-fixed facts (an engine with no Babelfish, no RDS Proxy, no global databases, no HTTP/Data API endpoint reports 'false'; the version's own line reports its MajorEngineVersion/MinorEngineVersion), not per-run values. This service's crate already emits unmodeled elements on the orderable-option record (it serves OutpostCapable, SupportsEnhancedMonitoring, SupportedEngineModes and others that the model does not declare), so the gap is in WHICH elements and WHICH records the catalog projection publishes, not in the generated structs.

=== Cause 1 of 2: DescribeDBEngineVersions serves none of the engine-version records AWS publishes for this engine (fixture docdb-catalog-describe-db-engine-versions, step task#1) ===
AWS: recorded behavior only for the extra elements; the operation itself is modeled (status 200, DBEngineVersions list, no errors). The recording carries EIGHT DBEngineVersion records, the first of them Engine 'docdb', EngineVersion '3.6.0', DBParameterGroupFamily 'docdb3.6', MajorEngineVersion '3.6', MinorEngineVersion '0', DBEngineVersionDescription 'Amazon DocumentDB (with MongoDB compatibility)', SupportedCACertificateIdentifiers ['rds-ca-rsa4096-g1','rds-ca-rsa2048-g1'], SupportsCertificateRotationWithoutRestart 'true', the engine-fixed 'false' flags (SupportsBabelfish, SupportsRDSProxy, SupportsGlobalDatabases, SupportsParallelQuery, SupportsDataGroups, SupportsReadReplica, SupportsCluster, SupportsLimitlessDatabase) and a ValidUpgradeTarget list whose entries each carry Engine, EngineVersion, MajorEngineVersion, MinorEngineVersion, Description, AutoUpgrade, IsMajorVersionUpgrade, SupportsSnapshotUpgrade and SupportsDataGroups.
Emulator: status 200, but replay reports EVERY recorded record position as absent — '$.DescribeDBEngineVersionsResponse.DescribeDBEngineVersionsResult.DBEngineVersions.DBEngineVersion[0]: missing (expected {...}, got None)', and the same for positions [1] through [7]. The response therefore resolves to no engine-version record at any position the recording has: this view's catalog serves none of the eight versions AWS publishes for 'docdb' in answer to the recorded request.
Why: DescribeDBEngineVersions is how a client discovers which versions it may create or upgrade to; an empty (or unindexable) list makes every version lookup, upgrade-target check and 'is my version still offered' gate fail, and tooling that picks an EngineVersion from this report has nothing to pick. A client reading the records it does get would also find none of the RDS front-door elements it branches on.
Fix: this view's engine-version catalog and its projection — crate::state::engine_versions() / engine_version_to_shape() in services/service-com-amazonaws-docdb-amazonrdsv19/src/state.rs (engine_version_to_shape at lines 2259-2277, which enumerates exactly the modeled members), fed by ::service_common::docdb_engine_catalog, as read by the DescribeDBEngineVersions handler in src/ops/describe_db_engine_versions.rs (the selection at lines 184-239). The published version list must contain the versions AWS publishes for this engine and the record writer must emit the front-door elements above.

=== Cause 2 of 2: DescribeOrderableDBInstanceOptions serves every option record without the capability elements AWS puts on it (fixture docdb-catalog-describe-orderable-db-instance-options, step task#1) ===
AWS: recorded behavior only for the unmodeled elements (the model declares seven members; see shared grounding). The recording's option records carry, besides the modeled members, OutpostCapable, MultiAZCapable, ReadReplicaCapable, SupportsStorageEncryption, SupportsIops, SupportsStorageThroughput, SupportsEnhancedMonitoring, SupportsIAMDatabaseAuthentication, SupportsPerformanceInsights, AvailableProcessorFeatures, SupportedEngineModes, SupportsKerberosAuthentication AND the ones this emulator does not serve: SupportsGlobalDatabases, SupportsClusters, SupportsHttpEndpoint, SupportedActivityStreamModes, SupportsOptimizedReads, SupportsOptimizedWrites, SupportsAdditionalStorageVolumes, SupportedNetworkTypes (['IPV4','DUAL']), RequiresCustomProcessorFeatures and SupportsDedicatedLogVolume. Each is an engine-fixed flag or a fixed value list, not a per-run value.
Emulator: status 200, but replay reports all 66 recorded positions '$.DescribeOrderableDBInstanceOptionsResponse.DescribeOrderableDBInstanceOptionsResult.OrderableDBInstanceOptions.OrderableDBInstanceOption[0]'..'[65]' as diverging, and shows for position [0] an expected record of 29 elements against an actual record that carries only the subset listed above — the capability elements named in the AWS paragraph are absent.
Why: this report is what a client consults to decide whether an instance class it is about to order supports clusters, global databases, optimized reads/writes, a given network type or a dedicated log volume. A client reading absence instead of an explicit 'false'/value cannot distinguish 'this engine does not offer it' from 'the service did not answer', and any client that diffs the emulator's catalog against AWS's sees a different element set on every one of the 66 records.
Fix: this view's orderable-option catalog projection in services/service-com-amazonaws-docdb-amazonrdsv19/src/state.rs (the OrderableDBInstanceOption writer fed by crate::state::instance_classes()/STORAGE_TYPES and ::service_common::docdb_engine_catalog, around the instance-family catalog re-exports at state.rs:2334-2360) and the awsQuery element writer the DescribeOrderableDBInstanceOptions handler serializes through: the missing elements must be emitted for every option record with the engine-fixed values the recording shows.

Relation to already-filed issues: the earlier catalog issues with similar titles — 20261126T061759Z-docdb-3-net-new-causes-describedbengineversions-serves-none.md, 20261119T235338Z-docdb-published-reference-catalogs-diverge-from-aws-engine.md and 20261117T135409Z-docdb-reference-data-catalogs-are-incomplete-engine-versions.md — are all in the RESOLVED folder, so neither covers these two failures, which the current replay still reports; no OPEN issue names either of them.

Traces: docdb-catalog-describe-db-engine-versions#task#1 (cause 1); docdb-catalog-describe-orderable-db-instance-options#task#1 (cause 2).

## Evidence
Cause 1 — fixture docdb-catalog-describe-db-engine-versions, step task#1, DescribeDBEngineVersions, expected status 200 / actual 200.
Expected (AWS, recorded), first record: {'Engine': 'docdb', 'EngineVersion': '3.6.0', 'MajorEngineVersion': '3.6', 'MinorEngineVersion': '0', 'DBParameterGroupFamily': 'docdb3.6', 'DBEngineVersionDescription': 'Amazon DocumentDB (with MongoDB compatibility)', 'SupportedCACertificateIdentifiers': {'member': ['rds-ca-rsa4096-g1', 'rds-ca-rsa2048-g1']}, 'SupportsCertificateRotationWithoutRestart': 'true', 'SupportsBabelfish': 'false', 'SupportsRDSProxy': 'false', 'SupportsGlobalDatabases': 'false', 'SupportsParallelQuery': 'false', 'SupportsDataGroups': 'false', 'SupportsReadReplica': 'false', 'SupportsCluster': 'false', 'SupportsLimitlessDatabase': 'false', 'ValidUpgradeTarget': {'UpgradeTarget': [{'Engine':'docdb','EngineVersion':'5.0.0','MajorEngineVersion':'5.0','MinorEngineVersion':'0','Description':'Amazon DocumentDB (with MongoDB compatibility)','AutoUpgrade':'false','IsMajorVersionUpgrade':'true','SupportsSnapshotUpgrade':'false','SupportsDataGroups':'false'}, ...]}}.
Actual (emulator): '$.DescribeDBEngineVersionsResponse.DescribeDBEngineVersionsResult.DBEngineVersions.DBEngineVersion[0]: missing (expected {...}, got None)', and the divergence key lists the same verdict for DBEngineVersion[1] .. DBEngineVersion[7] — no record resolves at any recorded position.

Cause 2 — fixture docdb-catalog-describe-orderable-db-instance-options, step task#1, DescribeOrderableDBInstanceOptions, expected status 200 / actual 200.
Expected (AWS, recorded), position [0]: Engine 'docdb', EngineVersion '5.0.0', DBInstanceClass 'db.r5.12xlarge', LicenseModel 'na', AvailabilityZones us-west-2a..d, Vpc 'true', StorageType 'standard', MultiAZCapable 'false', ReadReplicaCapable 'false', OutpostCapable 'false', SupportsStorageEncryption 'true', SupportsIops 'false', SupportsStorageThroughput 'false', SupportsEnhancedMonitoring 'false', SupportsIAMDatabaseAuthentication 'false', SupportsPerformanceInsights 'true', SupportsKerberosAuthentication 'false', AvailableProcessorFeatures '', SupportedEngineModes {'member': 'provisioned'}, SupportsGlobalDatabases 'true', SupportsClusters 'true', SupportsHttpEndpoint 'false', SupportedActivityStreamModes '', SupportsOptimizedReads 'false', SupportsOptimizedWrites 'false', SupportsAdditionalStorageVolumes 'false', SupportedNetworkTypes {'member': ['IPV4','DUAL']}, RequiresCustomProcessorFeatures 'false', SupportsDedicatedLogVolume 'false'.
Actual (emulator): the same record WITHOUT SupportsGlobalDatabases, SupportsClusters, SupportsHttpEndpoint, SupportedActivityStreamModes, SupportsOptimizedReads, SupportsOptimizedWrites, SupportsAdditionalStorageVolumes, SupportedNetworkTypes, RequiresCustomProcessorFeatures and SupportsDedicatedLogVolume; the divergence key lists positions [0] through [65], i.e. every record in the report.

Model check used for both: smithy_query(query='shape', shape='DBEngineVersion,OrderableDBInstanceOption', model_path='services/service-com-amazonaws-docdb-amazonrdsv19/smithy-model/com-amazonaws-docdb-amazonrdsv19.json') — the elements above are not modeled members, so they are recorded-behavior requirements of the shared RDS front door and must come from the catalog projection/serializer (state.rs engine_version_to_shape at 2259-2277 enumerates only modeled members).

## Steps to Reproduce
1. git clone the repo and boot the emulator built from this checkout.
2. Cause 1 — replay fixture docdb-catalog-describe-db-engine-versions, step task#1: a docdb DescribeDBEngineVersions Query call for this engine. Observed: the DBEngineVersions list resolves to no record at any of the eight positions the recording carries. Expected: the eight DocumentDB engine-version records AWS publishes, each with the RDS front-door elements (MajorEngineVersion, MinorEngineVersion, the engine-fixed Supports* flags) and ValidUpgradeTarget entries carrying MajorEngineVersion/MinorEngineVersion/SupportsSnapshotUpgrade/SupportsDataGroups.
3. Cause 2 — replay fixture docdb-catalog-describe-orderable-db-instance-options, step task#1: a docdb DescribeOrderableDBInstanceOptions Query call for Engine='docdb'. Observed: all 66 option records are served without SupportsGlobalDatabases, SupportsClusters, SupportsHttpEndpoint, SupportedActivityStreamModes, SupportsOptimizedReads, SupportsOptimizedWrites, SupportsAdditionalStorageVolumes, SupportedNetworkTypes, RequiresCustomProcessorFeatures and SupportsDedicatedLogVolume. Expected: each record carries them with the engine-fixed values above.
4. Equivalently, replay the whole simparity-wire-aws-v1 corpus and read the two docdb catalog divergence clusters.
