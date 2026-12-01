Issue-Source: trace-sweep-divergence
Issue-Trace: docdb-cluster-and-instance-endpoint-discovery
Issue-Step: task#7
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: docdb-cluster-and-instance-endpoint-discovery docdb-cluster-lifecycle
Issue-Shape-Id: com.amazonaws.docdb#AmazonRDSv19
Issue-Key: docdb|CreateDBCluster|2xx->2xx|$.CreateDBClusterResponse.CreateDBClusterResult.DBCluster.Endpoint
Issue-Key: docdb|CreateDBCluster|2xx->2xx|$.CreateDBClusterResponse.CreateDBClusterResult.DBCluster.ReaderEndpoint
Issue-Key: docdb|DescribeDBClusters|2xx->2xx|$.DescribeDBClustersResponse.DescribeDBClustersResult.DBClusters.DBCluster.Endpoint
Issue-Key: docdb|DescribeDBClusters|2xx->2xx|$.DescribeDBClustersResponse.DescribeDBClustersResult.DBClusters.DBCluster.ReaderEndpoint
Issue-Key: docdb|DescribeDBInstances|2xx->2xx|$.DescribeDBInstancesResponse.DescribeDBInstancesResult.DBInstances.DBInstance.Endpoint.Port
Issue-Related: 20261129T145819Z-docdb-cluster-and-instance-records-omit-response-elements.md
Issue-Commit: 743fb76da21a302763cfc3f74f31e15ca25f077c

# DocDB publishes cluster and instance endpoint addresses the emulator does not answer on

> _Note: this issue was identified against the code base at commit `743fb76da21a302763cfc3f74f31e15ca25f077c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateDBCluster, DescribeDBClusters, DescribeDBInstances

## Description
THREE net-new wire divergences in the docdb control plane, one shared fault: the address pair the control plane PUBLISHES for a cluster and for its member instance is not the address this emulator answers the cluster's document wire at. A cluster's two endpoint members fall back to a templated DNS name in Amazon DocumentDB's own zone shape, and the instance's Endpoint.Port reports the port the core assigned the instance's socket instead of the port the cluster's engine is configured to listen on. Every status is 200 and no error is involved; the defect is the VALUE of the published endpoint members. All three causes must be closed before this issue is submitted.

Shared AWS grounding: Smithy (com.amazonaws.docdb#AmazonRDSv19) models DBCluster$Endpoint as "Specifies the connection endpoint for the primary instance of the cluster", DBCluster$ReaderEndpoint as the load-balanced reader endpoint, DBCluster$Port / Endpoint$Port as "Specifies the port that the database engine is listening on", Endpoint$Address as "Specifies the DNS address of the instance", and the Endpoint structure itself as "Network information for accessing a cluster or instance. Client programs must specify a valid endpoint to access these Amazon DocumentDB resources." So the contract is not that SOME string is emitted: the published host:port is the address at which the engine answers the MongoDB wire for the caller that was handed it. The host's AWS-side spelling is an environment value and not a requirement — which is exactly how the recording asserts it, as '<shaped-not-asserted>' plus the rule that the host must be one of the serving emulator's own hosts. The PORT is a requirement and not a per-run value: it is the port the cluster was created with, which for a create that names no Port is this engine's default 27017 (crate::state::DEFAULT_PORT, documented as the port `aws docdb create-db-cluster` reports back for a cluster created without one).

=== Cause 1 of 3: CreateDBCluster publishes Endpoint and ReaderEndpoint as a templated *.docdb.<zone> name the emulator serves nothing at (fixture docdb-cluster-and-instance-endpoint-discovery, step task#7) ===
AWS: Smithy DBCluster$Endpoint / $ReaderEndpoint (see shared grounding) — the published host must be the host the cluster's endpoint is reachable at; the recording asserts the host shape only ('<shaped-not-asserted>') together with the own-host rule.
Emulator: status 200, but replay reports '$.CreateDBClusterResponse.CreateDBClusterResult.DBCluster.Endpoint: host_not_own (expected "<shaped-not-asserted>", got "<cluster-id>.cluster-<token>.<region>.docdb.localhost")' and the same verdict for ReaderEndpoint with the 'cluster-ro-' label. The host is a name built by a format! template over the cluster's identifier and its stored endpoint suffix, not an address of the emulator's; the replay harness refuses it because it is not one of the emulator's own hosts.
Why: a client that does what the model documents — read DBCluster.Endpoint/ReaderEndpoint with DBCluster.Port and open a MongoDB session — dials a name that resolves to nothing locally (or to real AWS). The whole DocumentDB data plane behind a freshly created cluster is unreachable, and the client cannot tell a broken cluster from a DNS problem of its own.
Fix: the DBCluster endpoint projection — DbClusterRecord::endpoint() / reader_endpoint() in services/service-com-amazonaws-docdb-amazonrdsv19/src/state.rs (lines 510-530), whose `served_endpoint` is None on this path, so the templated fallback is taken — together with the cluster plane opener that is supposed to fill it, state/cluster_data_plane.rs serve_cluster (lines 641-691) / open_endpoint_data_plane (lines 434-511). Either the cluster's own plane must be opened so the record publishes the socket's own host, or the fallback must publish an own host rather than a name in DocumentDB's DNS zone shape. Hypothesis: serve_cluster returns None (or its published-port registration fails) for this cluster while serve_instance succeeds for its member, which is why only the CLUSTER's two members fall back.

=== Cause 2 of 3: DescribeDBClusters publishes the same unreachable templated Endpoint and ReaderEndpoint on the read path (fixture docdb-cluster-and-instance-endpoint-discovery, step task#10) ===
AWS: as cause 1; DescribeDBClusters serves the same DBCluster record a client polls while the cluster settles and caches afterwards.
Emulator: status 200, with '$.DescribeDBClustersResponse.DescribeDBClustersResult.DBClusters.DBCluster.Endpoint: host_not_own' and the same for ReaderEndpoint, carrying the identical templated '*.docdb.localhost' host as the create. One record projection feeds both paths, which is why this is one fault with cause 1 rather than a separate defect.
Why: the read a client actually uses to discover where to connect hands back an address nothing answers at, so no polling or re-discovery recovers; every DocumentDB workflow that resolves its endpoint from a describe is dead.
Fix: the same projection and opener as cause 1, read by the DescribeDBClusters handler (cluster_to_shape at state.rs:1685-1686 projects record.endpoint()/record.reader_endpoint()).
Note: the same replay step ALSO reports DBActivityStreamStatus/DocdbAnalyticsEnabled/CustomDataGroupPresent as missing; that member-omission cause is NOT part of this issue — it is described by open issue 20261129T145819Z-docdb-cluster-and-instance-records-omit-response-elements.md, which carries its own replay keys. The endpoint cause above is named in no open issue: open issue 20261109T120625Z-docdb-cluster-instance-endpoints-are-published-as-real.md is a BEHAVIORAL issue about *.docdb.amazonaws.com hosts and carries no wire replay key for these steps, and the emulator now publishes a different (still not-own) host.

=== Cause 3 of 3: DescribeDBInstances publishes Endpoint.Port as the emulator's assigned listener port instead of the cluster's configured engine port (fixture docdb-cluster-and-instance-endpoint-discovery, step task#9) ===
AWS: Smithy Endpoint$Port — "Specifies the port that the database engine is listening on" — which for a DocumentDB instance is the port of the cluster it is a member of, i.e. the Port the cluster was created with and 27017 for a create that named none. The recording asserts the literal 27017 for a cluster created without a Port; the value is the engine default, not a per-run value.
Emulator: status 200, but replay reports '$.DescribeDBInstancesResponse.DescribeDBInstancesResult.DBInstances.DBInstance.Endpoint.Port: value_mismatch (expected "27017", got "<core-assigned listener port>")' — the ephemeral port the core bound the instance's socket on is published instead of the engine port. The instance's Endpoint.Address passes the own-host check, so the host is right and only the port is wrong: the pair published is therefore neither AWS's pair nor a pair a client can compose from the documented members.
Why: a client that builds a connection string from Endpoint.Address plus Endpoint.Port, or that compares the instance's port against the cluster's Port (which the cluster correctly publishes as 27017), reads two different ports for one cluster and cannot tell which the engine listens on; a client that pins the documented engine port connects to nothing.
Fix: the DBInstance endpoint projection — DbInstanceRecord::endpoint_port(), projected by crate::state::instance_to_shape in services/service-com-amazonaws-docdb-amazonrdsv19/src/state.rs (lines 1775-1778) — must publish the cluster's configured port (state.rs DEFAULT_PORT when the cluster names none), with the socket's own address registered as an answering address for that pair the way state/cluster_data_plane.rs open_endpoint_data_plane (`published_port`, lines 422-495) already does for the cluster's endpoints.
Note: the same replay step also reports DBInstance.HttpEndpointEnabled as missing; that cause belongs to open issue 20261129T145819Z-docdb-cluster-and-instance-records-omit-response-elements.md and is deliberately not part of this issue.

Traces: docdb-cluster-and-instance-endpoint-discovery#task#7 (cause 1; the cluster also affects docdb-cluster-lifecycle#task#7); docdb-cluster-and-instance-endpoint-discovery#task#10 (cause 2; also docdb-cluster-lifecycle#task#8); docdb-cluster-and-instance-endpoint-discovery#task#9 (cause 3).

## Evidence
Cause 1 — fixture docdb-cluster-and-instance-endpoint-discovery, step task#7, CreateDBCluster, expected status 200 / actual 200 (cluster also affects docdb-cluster-lifecycle#task#7).
Expected (AWS, recorded): DBCluster.Endpoint and DBCluster.ReaderEndpoint are hosts the serving endpoint answers at (asserted as '<shaped-not-asserted>' plus the own-host rule).
Actual (emulator): '$.CreateDBClusterResponse.CreateDBClusterResult.DBCluster.Endpoint: host_not_own (expected "<shaped-not-asserted>", got "sim2real-probe-docdbep-326dc08c.cluster-73y4sokjzp1h.us-west-2.docdb.localhost")'; '$...DBCluster.ReaderEndpoint: host_not_own (... got "sim2real-probe-docdbep-326dc08c.cluster-ro-73y4sokjzp1h.us-west-2.docdb.localhost")'. The cluster identifier, resource token and region in those strings are per-run values; what is reportable is that the host is a templated name in DocumentDB's DNS-zone shape rather than an own host.

Cause 2 — fixture docdb-cluster-and-instance-endpoint-discovery, step task#10, DescribeDBClusters, expected status 200 / actual 200 (cluster also affects docdb-cluster-lifecycle#task#8).
Actual (emulator): '$.DescribeDBClustersResponse.DescribeDBClustersResult.DBClusters.DBCluster.Endpoint: host_not_own' and '$...DBCluster.ReaderEndpoint: host_not_own', with the same two templated '*.docdb.localhost' hosts as the create.

Cause 3 — fixture docdb-cluster-and-instance-endpoint-discovery, step task#9, DescribeDBInstances, expected status 200 / actual 200.
Expected (AWS, recorded): '$.DescribeDBInstancesResponse.DescribeDBInstancesResult.DBInstances.DBInstance.Endpoint.Port' = '27017' (the engine port of a cluster created without a Port).
Actual (emulator): 'Endpoint.Port: value_mismatch (expected "27017", got "40979")' — 40979 is the core-assigned listener port of this run and is itself a per-run value; the requirement is the cluster's configured engine port.

Code read for all three causes: state.rs DbClusterRecord::endpoint()/reader_endpoint() (lines 510-530) fall back to format!("{identifier}.cluster-{suffix}") whenever `served_endpoint` is None, and the suffix is documented at state.rs:430-432 as '<token>.<region>.docdb.amazonaws.com'; cluster_to_shape projects those two at state.rs:1685-1686; instance_to_shape projects Endpoint.Port from the instance's own socket at state.rs:1775-1778; state/cluster_data_plane.rs documents at lines 422-495 that an endpoint with no port member of its own is published with the CONFIGURED port and that pair registered as an answering address.

## Steps to Reproduce
1. git clone the repo and boot the emulator built from this checkout.
2. Replay fixture docdb-cluster-and-instance-endpoint-discovery, steps task#1..task#10: ec2 CreateVpc + subnets in several AZs, docdb CreateDBSubnetGroup, a security group, then CreateDBCluster(Engine='docdb', no Port) and CreateDBInstance into it, then DescribeDBInstances and DescribeDBClusters.
3. Cause 1 — read the CreateDBCluster response (task#7): DBCluster.Endpoint and DBCluster.ReaderEndpoint are '<cluster>.cluster[-ro]-<token>.<region>.docdb.localhost'. Expected: hosts the emulator itself answers the cluster's endpoint on.
4. Cause 3 — read the DescribeDBInstances response (task#9): DBInstance.Endpoint.Address is an own host but Endpoint.Port is the per-run listener port. Expected: 27017, the engine port the cluster was created with (DBCluster.Port in the same corpus reports 27017).
5. Cause 2 — read the DescribeDBClusters response (task#10): the same two templated, unserved hosts come back on the read path.
6. The cluster-endpoint causes reproduce on fixture docdb-cluster-lifecycle too (CreateDBCluster at task#7, DescribeDBClusters at task#8).
7. Equivalently, replay the whole simparity-wire-aws-v1 corpus and read the docdb divergence clusters for CreateDBCluster, DescribeDBClusters and DescribeDBInstances.
