Issue-Source: trace-sweep-divergence
Issue-Trace: rds-create-db-instance-catalog-triple
Issue-Step: task#6
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: rds-create-db-instance-catalog-triple rds-global-cluster-mutation-envelopes rds-refarch-aur-engine-version-and-serverless-class-lookups
Issue-Shape-Id: com.amazonaws.rds#AmazonRDSv19
Issue-Key: rds|DescribeDBEngineVersions|2xx->2xx|$.DescribeDBEngineVersionsResponse.DescribeDBEngineVersionsResult.DBEngineVersions.DBEngineVersion.MinorEngineVersion
Issue-Key: rds|DescribeDBEngineVersions|2xx->2xx|$.DescribeDBEngineVersionsResponse.DescribeDBEngineVersionsResult.DBEngineVersions.DBEngineVersion.SupportsCluster
Issue-Key: rds|DescribeDBEngineVersions|2xx->2xx|$.DescribeDBEngineVersionsResponse.DescribeDBEngineVersionsResult.DBEngineVersions.DBEngineVersion.SupportsDataGroups
Issue-Key: rds|DescribeDBEngineVersions|2xx->2xx|$.DescribeDBEngineVersionsResponse.DescribeDBEngineVersionsResult.DBEngineVersions.DBEngineVersion.SupportsRDSProxy
Issue-Key: rds|DescribeDBEngineVersions|2xx->2xx|$.DescribeDBEngineVersionsResponse.DescribeDBEngineVersionsResult.DBEngineVersions.DBEngineVersion.SupportsChangeDataCaptureStreams
Issue-Key: rds|DescribeDBEngineVersions|2xx->2xx|$.DescribeDBEngineVersionsResponse.DescribeDBEngineVersionsResult.DBEngineVersions.DBEngineVersion.SupportsEnhancedBinlog
Issue-Key: rds|DescribeOrderableDBInstanceOptions|2xx->2xx|$.DescribeOrderableDBInstanceOptionsResponse.DescribeOrderableDBInstanceOptionsResult.OrderableDBInstanceOptions.OrderableDBInstanceOption[*].RequiresCustomProcessorFeatures
Issue-Key: rds|DescribeOrderableDBInstanceOptions|2xx->2xx|$.DescribeOrderableDBInstanceOptionsResponse.DescribeOrderableDBInstanceOptionsResult.OrderableDBInstanceOptions.OrderableDBInstanceOption[*].SupportsOptimizedReads
Issue-Key: rds|DescribeOrderableDBInstanceOptions|2xx->2xx|$.DescribeOrderableDBInstanceOptionsResponse.DescribeOrderableDBInstanceOptionsResult.OrderableDBInstanceOptions.OrderableDBInstanceOption[*].SupportsOptimizedWrites
Issue-Commit: 34b3534f05050f63bbe7bf08922dbda3b89b0e7d

# rds engine-version and orderable-option catalog rows drop the capability members AWS reports

> _Note: this issue was identified against the code base at commit `34b3534f05050f63bbe7bf08922dbda3b89b0e7d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeDBEngineVersions

## Description
The emulator's reference-catalog reads answer 200 with rows that are missing the per-row capability members AWS always reports, so a client cannot use these catalogs for the capability lookups they exist for. 3 causes in this bundle.

Cause 1 of 3: DescribeDBEngineVersions rows for an RDS engine omit MinorEngineVersion, SupportsRDSProxy, SupportsDataGroups and SupportsCluster.
AWS: recorded behavior only for these four — none of them is present on the checked-in Smithy DBEngineVersion shape (which does carry the sibling booleans SupportsReadReplica, SupportsParallelQuery, SupportsGlobalDatabases, SupportsBabelfish, SupportsLimitlessDatabase in the same position). The recording shows AWS emitting MinorEngineVersion (the minor-version component of the row's EngineVersion; the fixture asserts its shape, not a literal), SupportsRDSProxy='true' for the queried engine version, SupportsDataGroups='false' and SupportsCluster='false'.
Emulator: DescribeDBEngineVersions answers 200 and the DBEngineVersion row omits all four members.
Why: a client that filters candidate engine versions by RDS Proxy support, Multi-AZ DB cluster support or minor version cannot do so — every capability reads as unknown, so version selection falls back to guessing.
Fix: the DescribeDBEngineVersions handler's engine-version catalog rows and the DBEngineVersion serializer.
Traces: rds-create-db-instance-catalog-triple#task#6.

Cause 2 of 3: DescribeDBEngineVersions rows for an Aurora MySQL engine version drop a wider set — SupportsRDSProxy, SupportsDataGroups, MinorEngineVersion, SupportsChangeDataCaptureStreams, SupportsCluster and SupportsEnhancedBinlog.
AWS: recorded behavior only, as cause 1; the recording additionally shows SupportsChangeDataCaptureStreams='false' and SupportsEnhancedBinlog='false' on the Aurora MySQL row (enhanced binlog and CDC-stream support are Aurora MySQL capabilities AWS reports per engine version).
Emulator: 200 with all six members absent from the row.
Why: an Aurora client choosing an engine version for enhanced binlog or CDC streams has no capability data to choose on, and the global-cluster and serverless-class lookup flows that start from this read cannot proceed on a version they can verify.
Fix: same catalog rows / serializer as cause 1, for the Aurora engine families.
Traces: rds-global-cluster-mutation-envelopes#task#1 (also rds-refarch-aur-engine-version-and-serverless-class-lookups#task#1).

Cause 3 of 3: DescribeOrderableDBInstanceOptions rows omit SupportsOptimizedReads, SupportsOptimizedWrites and RequiresCustomProcessorFeatures on every returned option.
AWS: recorded behavior only — these three are not on the checked-in Smithy OrderableDBInstanceOption shape (which does carry the sibling booleans SupportsStorageEncryption, SupportsIops, SupportsClusters, SupportsDedicatedLogVolume, SupportsHttpEndpoint). The recording shows AWS emitting SupportsOptimizedReads='false', SupportsOptimizedWrites='false' and RequiresCustomProcessorFeatures='false' on each orderable option row.
Emulator: DescribeOrderableDBInstanceOptions answers 200 and every OrderableDBInstanceOption row omits all three.
Why: a client sizing an instance class by Optimized Reads / Optimized Writes support, or deciding whether processor features must be supplied, gets no answer from the orderable-options catalog — the read AWS provides exactly for that decision.
Fix: the DescribeOrderableDBInstanceOptions handler's option rows and the OrderableDBInstanceOption serializer.
Traces: rds-refarch-aur-engine-version-and-serverless-class-lookups#task#4.

The open issues 20261108T233943Z-rds-describedbengineversions-serves-a-synthetic-engine-version-catalog-for.md, 20261126T074046Z-rds-reserved-offering-and-db-parameter-catalog-reads.md and 20261127T075347Z-rds-reference-catalog-reads-regress-orderable-option-rows.md describe neighbouring catalog defects, but none of them carries these three replay keys, so they do not cover this finding.

## Evidence
DescribeDBEngineVersions (rds-create-db-instance-catalog-triple#task#6): expected 200 / actual 200, but $...DBEngineVersions.DBEngineVersion.MinorEngineVersion missing (expected a shaped value), .SupportsRDSProxy missing (expected 'true'), .SupportsDataGroups missing (expected 'false'), .SupportsCluster missing (expected 'false').
DescribeDBEngineVersions (rds-global-cluster-mutation-envelopes#task#1): .SupportsRDSProxy missing (expected 'true'), .SupportsDataGroups missing (expected 'false'), .MinorEngineVersion missing, .SupportsChangeDataCaptureStreams missing (expected 'false'), .SupportsCluster missing (expected 'false'), .SupportsEnhancedBinlog missing (expected 'false'). 2 steps affected.
DescribeOrderableDBInstanceOptions (rds-refarch-aur-engine-version-and-serverless-class-lookups#task#4): $...OrderableDBInstanceOptions.OrderableDBInstanceOption[0] and [1] each missing SupportsOptimizedReads (expected 'false'), SupportsOptimizedWrites (expected 'false') and RequiresCustomProcessorFeatures (expected 'false').

## Steps to Reproduce
1. Replay fixture rds-create-db-instance-catalog-triple step task#6 (DescribeDBEngineVersions) and check the returned DBEngineVersion row for MinorEngineVersion, SupportsRDSProxy, SupportsDataGroups and SupportsCluster.
2. Replay rds-global-cluster-mutation-envelopes step task#1 (DescribeDBEngineVersions for an Aurora MySQL version) and check additionally SupportsChangeDataCaptureStreams and SupportsEnhancedBinlog.
3. Replay rds-refarch-aur-engine-version-and-serverless-class-lookups step task#4 (DescribeOrderableDBInstanceOptions) and check every option row for SupportsOptimizedReads, SupportsOptimizedWrites and RequiresCustomProcessorFeatures.
