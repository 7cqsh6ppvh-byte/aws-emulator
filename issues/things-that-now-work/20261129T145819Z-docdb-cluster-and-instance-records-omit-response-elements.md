Issue-Source: trace-sweep-divergence
Issue-Trace: docdb-cluster-and-instance-endpoint-discovery
Issue-Step: task#7
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: docdb-cluster-and-instance-endpoint-discovery docdb-cluster-lifecycle
Issue-Shape-Id: com.amazonaws.docdb#AmazonRDSv19
Issue-Key: docdb|CreateDBCluster|2xx->2xx|$.CreateDBClusterResponse.CreateDBClusterResult.DBCluster.CustomDataGroupPresent
Issue-Key: docdb|CreateDBCluster|2xx->2xx|$.CreateDBClusterResponse.CreateDBClusterResult.DBCluster.DocdbAnalyticsEnabled
Issue-Key: docdb|DescribeDBClusters|2xx->2xx|$.DescribeDBClustersResponse.DescribeDBClustersResult.DBClusters.DBCluster.CustomDataGroupPresent
Issue-Key: docdb|DescribeDBClusters|2xx->2xx|$.DescribeDBClustersResponse.DescribeDBClustersResult.DBClusters.DBCluster.DBActivityStreamStatus
Issue-Key: docdb|DescribeDBClusters|2xx->2xx|$.DescribeDBClustersResponse.DescribeDBClustersResult.DBClusters.DBCluster.DocdbAnalyticsEnabled
Issue-Key: docdb|CreateDBInstance|2xx->2xx|$.CreateDBInstanceResponse.CreateDBInstanceResult.DBInstance.HttpEndpointEnabled
Issue-Key: docdb|DescribeDBInstances|2xx->2xx|$.DescribeDBInstancesResponse.DescribeDBInstancesResult.DBInstances.DBInstance.HttpEndpointEnabled
Issue-Related: 20261126T061759Z-docdb-3-net-new-causes-describedbengineversions-serves-none.md
Issue-Commit: 90f9f455c74c19f4ebca3817571f7e89bfda61cc

# DocDB cluster and instance records omit response elements AWS always serializes (DocdbAnalyticsEnabled, CustomDataGroupPresent, DBActivityStreamStatus, HttpEndpointEnabled)

> _Note: this issue was identified against the code base at commit `90f9f455c74c19f4ebca3817571f7e89bfda61cc`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateDBCluster, DescribeDBClusters, CreateDBInstance, DescribeDBInstances

## Description
FOUR net-new wire divergences in the docdb control plane, all one shared fault: the awsQuery serialization of the DBCluster and DBInstance records drops elements that the real DocumentDB front door emits on EVERY such record, so a client that reads a cluster or instance record off the wire finds those elements absent rather than present-and-false. Every status is 200 and no error is involved; the defect is purely the set of elements projected into the DBCluster / DBInstance XML. All four causes must be closed before this issue is submitted.

Shared AWS grounding: the on-disk Smithy model for this service (com.amazonaws.docdb#AmazonRDSv19, services/service-com-amazonaws-docdb-amazonrdsv19/smithy-model/com-amazonaws-docdb-amazonrdsv19.json) models DBCluster and DBInstance WITHOUT these four members — smithy_query query=shape shape=DBCluster,DBInstance lists neither DocdbAnalyticsEnabled, CustomDataGroupPresent nor DBActivityStreamStatus on DBCluster, and no HttpEndpointEnabled on DBInstance. So for all four members the requirement is RECORDED BEHAVIOR ONLY: DocumentDB is served by the shared Amazon RDS front door, and the recorded AWS responses carry these extra elements inside the same DBCluster / DBInstance element the modeled members are serialized into. Because the model does not declare them, a fixer cannot add them by filling in a generated struct field; they must be emitted by the DBCluster/DBInstance serialization path as additional elements, driven by emulator state (there is no modeled field to set). The VALUES are not per-run values: each is a fixed-domain flag or status that follows from the cluster/instance configuration — a cluster created with no analytics and no custom data group reports 'false' for both, and a cluster with no database activity stream started reports the activity-stream status 'stopped'; an instance of an engine that has no HTTP (Data API) endpoint reports 'false'. Hypothesis: these elements are unconditional on the RDS front door and are therefore reported for DocumentDB resources too, with the engine-fixed values the recording shows.

=== Cause 1 of 4: CreateDBCluster does not serialize DocdbAnalyticsEnabled or CustomDataGroupPresent on the created cluster (fixture docdb-cluster-and-instance-endpoint-discovery, step task#7) ===
AWS: recorded behavior only (neither member is in the docdb Smithy DBCluster shape). The recorded CreateDBCluster response serializes, inside $.CreateDBClusterResponse.CreateDBClusterResult.DBCluster, both DocdbAnalyticsEnabled and CustomDataGroupPresent, each 'false' for a cluster created without analytics and without a custom data group. Status 200, no error.
Emulator: status 200, but both elements are absent from the DBCluster element — replay reports '$.CreateDBClusterResponse.CreateDBClusterResult.DBCluster.DocdbAnalyticsEnabled: missing (expected "false", got None)' and '$.CreateDBClusterResponse.CreateDBClusterResult.DBCluster.CustomDataGroupPresent: missing (expected "false", got None)'.
Why: a client that reads a boolean capability flag off the create response gets absence where AWS gives an explicit false. An SDK deserializes the member as null/None rather than Some(false), so code that branches on it (or that round-trips a create response into a cached cluster record and later compares it against a describe) sees an unset field, and a client cannot distinguish 'this cluster has no analytics' from 'the service did not tell me'.
Fix: the DBCluster projection/serializer for this service — crate::state::cluster_to_shape in services/service-com-amazonaws-docdb-amazonrdsv19/src/state.rs (the DBCluster construction ending at line 1752) and the awsQuery DBCluster element writer the CreateDBCluster handler serializes through; the two flags must be emitted for every cluster record, with the value the cluster's own configuration implies.

=== Cause 2 of 4: DescribeDBClusters does not serialize DBActivityStreamStatus, DocdbAnalyticsEnabled or CustomDataGroupPresent on a described cluster (fixture docdb-cluster-and-instance-endpoint-discovery, step task#10) ===
AWS: recorded behavior only (none of the three is in the docdb Smithy DBCluster shape). The recorded DescribeDBClusters response serializes, inside $.DescribeDBClustersResponse.DescribeDBClustersResult.DBClusters.DBCluster, DBActivityStreamStatus = 'stopped' (a cluster on which no database activity stream has been started), DocdbAnalyticsEnabled = 'false' and CustomDataGroupPresent = 'false'. Status 200, no error.
Emulator: status 200, but all three are absent — replay reports 'DBActivityStreamStatus: missing (expected "stopped", got None)', 'DocdbAnalyticsEnabled: missing (expected "false", got None)' and 'CustomDataGroupPresent: missing (expected "false", got None)'. The same cluster record is served without them on the describe path as on the create path, which is why this is one fault with cause 1 rather than a second defect.
Why: DescribeDBClusters is the read a client polls while a cluster settles and the read that console/CDK/`aws docdb describe-db-clusters` output is built from. A client that keys off the activity-stream status to decide whether to start or stop an activity stream sees no status at all instead of 'stopped', and any client that diffs a described cluster against a created one sees fields appear and disappear between calls.
Fix: the same DBCluster projection and element writer as cause 1 (crate::state::cluster_to_shape + the DBCluster serializer), read by the DescribeDBClusters handler; the activity-stream status must come from the cluster's own activity-stream state, defaulting to 'stopped' for a cluster that has never started one.

=== Cause 3 of 4: CreateDBInstance does not serialize HttpEndpointEnabled on the created instance (fixture docdb-cluster-and-instance-endpoint-discovery, step task#8) ===
AWS: recorded behavior only (HttpEndpointEnabled is not in the docdb Smithy DBInstance shape; the sibling catalog shape OrderableDBInstanceOption does publish SupportsHttpEndpoint = 'false' for this engine, which is the same fact). The recorded CreateDBInstance response serializes $.CreateDBInstanceResponse.CreateDBInstanceResult.DBInstance.HttpEndpointEnabled = 'false' — DocumentDB instances have no HTTP/Data API endpoint, so the element is present and false. Status 200, no error.
Emulator: status 200, but the element is absent — replay reports '$.CreateDBInstanceResponse.CreateDBInstanceResult.DBInstance.HttpEndpointEnabled: missing (expected "false", got None)'.
Why: a client that checks whether it may use an HTTP/Data API against the instance reads an unset field rather than an explicit 'no', so it cannot tell an engine that does not offer the endpoint from a response that omitted the answer.
Fix: the DBInstance projection/serializer — crate::state::instance_to_shape in services/service-com-amazonaws-docdb-amazonrdsv19/src/state.rs (lines 1766-1823) and the awsQuery DBInstance element writer; HttpEndpointEnabled must be emitted for every instance record, false for this engine, in the same place the engine's other fixed facts (e.g. PubliclyAccessible via INSTANCE_PUBLICLY_ACCESSIBLE at state.rs:1805) are projected.

=== Cause 4 of 4: DescribeDBInstances does not serialize HttpEndpointEnabled on a described instance (fixture docdb-cluster-and-instance-endpoint-discovery, step task#9) ===
AWS: recorded behavior only, as in cause 3. The recorded DescribeDBInstances response serializes $.DescribeDBInstancesResponse.DescribeDBInstancesResult.DBInstances.DBInstance.HttpEndpointEnabled = 'false'. Status 200, no error.
Emulator: status 200, but the element is absent — replay reports 'HttpEndpointEnabled: missing (expected "false", got None)' on the described instance.
Why: same as cause 3, on the read path a client actually polls; the instance record a client caches from DescribeDBInstances is missing a flag the real service always supplies.
Fix: the same DBInstance projection and element writer as cause 3, read by the DescribeDBInstances handler.

Relation to already-filed issues: this same replay step (task#9) ALSO reports DBInstance.Endpoint.Port as the emulator's internal listener port instead of the cluster's configured port (27017). That port cause is NOT part of this issue — it is already filed and carries its own replay key in open issue 20261126T061759Z-docdb-3-net-new-causes-describedbengineversions-serves-none.md (its cause 3, Issue-Key docdb|DescribeDBInstances|2xx->2xx|$...Endpoint.Port). Open issue 20261109T120625Z-docdb-cluster-instance-endpoints-are-published-as-real.md covers the endpoint ADDRESS being an unreachable *.docdb.amazonaws.com host. Neither of those issues mentions any of the four missing elements above, so none of this issue's four causes is covered by them.

Traces: docdb-cluster-and-instance-endpoint-discovery#task#7 (cause 1, also docdb-cluster-lifecycle#task#7); docdb-cluster-and-instance-endpoint-discovery#task#10 (cause 2, also docdb-cluster-lifecycle#task#8); docdb-cluster-and-instance-endpoint-discovery#task#8 (cause 3); docdb-cluster-and-instance-endpoint-discovery#task#9 (cause 4).

## Evidence
Cause 1 — fixture docdb-cluster-and-instance-endpoint-discovery, step task#7, CreateDBCluster, expected status 200 / actual 200 (cluster also affects docdb-cluster-lifecycle#task#7).
Expected (AWS, recorded): $.CreateDBClusterResponse.CreateDBClusterResult.DBCluster.DocdbAnalyticsEnabled = 'false'; $...DBCluster.CustomDataGroupPresent = 'false'.
Actual (emulator): DocdbAnalyticsEnabled: missing (expected 'false', got None); CustomDataGroupPresent: missing (expected 'false', got None).

Cause 2 — fixture docdb-cluster-and-instance-endpoint-discovery, step task#10, DescribeDBClusters, expected status 200 / actual 200 (cluster also affects docdb-cluster-lifecycle#task#8).
Expected (AWS, recorded): $.DescribeDBClustersResponse.DescribeDBClustersResult.DBClusters.DBCluster.DBActivityStreamStatus = 'stopped'; $...DBCluster.DocdbAnalyticsEnabled = 'false'; $...DBCluster.CustomDataGroupPresent = 'false'.
Actual (emulator): DBActivityStreamStatus: missing (expected 'stopped', got None); DocdbAnalyticsEnabled: missing (expected 'false', got None); CustomDataGroupPresent: missing (expected 'false', got None).

Cause 3 — fixture docdb-cluster-and-instance-endpoint-discovery, step task#8, CreateDBInstance, expected status 200 / actual 200.
Expected (AWS, recorded): $.CreateDBInstanceResponse.CreateDBInstanceResult.DBInstance.HttpEndpointEnabled = 'false'.
Actual (emulator): HttpEndpointEnabled: missing (expected 'false', got None).

Cause 4 — fixture docdb-cluster-and-instance-endpoint-discovery, step task#9, DescribeDBInstances, expected status 200 / actual 200.
Expected (AWS, recorded): $.DescribeDBInstancesResponse.DescribeDBInstancesResult.DBInstances.DBInstance.HttpEndpointEnabled = 'false'.
Actual (emulator): HttpEndpointEnabled: missing (expected 'false', got None). (The same replay line also reports Endpoint.Port 27017 vs 41083; that cause is already owned by open issue 20261126T061759Z-docdb-3-net-new-causes-describedbengineversions-serves-none.md and is deliberately not part of this issue.)

Model check used for all four: smithy_query(query='shape', shape='DBCluster,DBInstance', model_path='services/service-com-amazonaws-docdb-amazonrdsv19/smithy-model/com-amazonaws-docdb-amazonrdsv19.json') returns DBCluster without DocdbAnalyticsEnabled/CustomDataGroupPresent/DBActivityStreamStatus and DBInstance without HttpEndpointEnabled — the four elements are recorded-behavior requirements of the shared RDS front door, not modeled members, so they must be added to the serialization path rather than to a generated struct field.

Source of the omission: services/service-com-amazonaws-docdb-amazonrdsv19/src/state.rs — cluster_to_shape (DBCluster literal ending line 1752) and instance_to_shape (lines 1766-1823) enumerate exactly the modeled members and nothing else, so no handler on either the create or the describe path can emit the four elements.

## Steps to Reproduce
1. git clone the repo and boot the emulator built from this checkout.
2. Replay fixture docdb-cluster-and-instance-endpoint-discovery, steps task#1..task#10: create a VPC/subnets and a DB subnet group, then CreateDBCluster (Engine='docdb', no Port), CreateDBInstance into it, then DescribeDBInstances and DescribeDBClusters for them.
3. Cause 1 — read the CreateDBCluster response (step task#7). Observed: the DBCluster element carries neither DocdbAnalyticsEnabled nor CustomDataGroupPresent. Expected: both present with value 'false'.
4. Cause 3 — read the CreateDBInstance response (step task#8). Observed: no HttpEndpointEnabled element. Expected: HttpEndpointEnabled = 'false'.
5. Cause 4 — read the DescribeDBInstances response (step task#9). Observed: no HttpEndpointEnabled element on the DBInstance. Expected: HttpEndpointEnabled = 'false'.
6. Cause 2 — read the DescribeDBClusters response (step task#10). Observed: no DBActivityStreamStatus, DocdbAnalyticsEnabled or CustomDataGroupPresent on the DBCluster. Expected: DBActivityStreamStatus = 'stopped' (no activity stream started) and both flags 'false'.
7. The same two cluster-record causes reproduce on fixture docdb-cluster-lifecycle (CreateDBCluster at task#7, DescribeDBClusters at task#8).
8. Equivalently, replay the whole simparity-wire-aws-v1 corpus and read the four docdb divergence clusters for CreateDBCluster, CreateDBInstance, DescribeDBInstances and DescribeDBClusters.
