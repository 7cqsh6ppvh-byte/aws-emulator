Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: rds__secretsmanager.refarch-aur-reader-endpoint-exists-with-zero-reader-instances
Issue-Key: rds__secretsmanager.refarch-aur-reader-endpoint-exists-with-zero-reader-instances|run#14|AssertionError|assert reader_host.startswith(f"{name}.cluster-ro-"), (
Issue-Commit: 20d0052a053b06cafefa31efe640521ba35597d6

# rds: an Aurora cluster's ReaderEndpoint is published as a bare 'host:port' listener literal instead of a '<id>.cluster-ro-…' hostname

> _Note: this issue was identified against the code base at commit `20d0052a053b06cafefa31efe640521ba35597d6`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeDBClusters

## Description
Cause 1 of 1: the Aurora DB-cluster projection now publishes a ReaderEndpoint that differs from the writer Endpoint, but the value it publishes is not a DNS name at all — it is the emulator's listener authority as a combined 'host:port' literal, with no component derived from DBClusterIdentifier and no 'cluster-ro-' infix. Failing check: rds__secretsmanager.refarch-aur-reader-endpoint-exists-with-zero-reader-instances (assertion at check line 61).

AWS: Smithy (com.amazonaws.rds#AmazonRDSv19) models DBCluster$ReaderEndpoint as "The reader endpoint for the DB cluster. The reader endpoint for a DB cluster load-balances connections across the Aurora Replicas that are available in a DB cluster..." and DBCluster$Endpoint as the connection endpoint for the cluster's primary instance; the port is a SEPARATE member, DBCluster$Port (an integer), so neither endpoint member ever carries a ':<port>' suffix. AWS mints both names from the cluster itself: the writer as <DBClusterIdentifier>.cluster-<cluster hash>.<region>.rds.amazonaws.com and the reader as <DBClusterIdentifier>.cluster-ro-<cluster hash>.<region>.rds.amazonaws.com. The fixed parts of that form are the '.cluster-' and '.cluster-ro-' infixes and the shared regional DNS suffix; the identifier comes from the request and the hash/region from service state. Both names are minted by the CLUSTER, not by any member instance, so they are reported as soon as the cluster is 'available' even with DBClusterMembers == [] — the recorded behavior this check encodes — and they share the cluster's single Port and one HostedZoneId. No modeled error and no non-2xx is involved: CreateDBCluster, the availability poll and DescribeDBClusters all answer 200, so the requirement is purely on the reported values.

Emulator: CreateDBCluster (Engine=aurora-postgresql, ServerlessV2ScalingConfiguration, zero instances) and DescribeDBClusters answer 200, Status reaches 'available', DBClusterMembers and ReadReplicaIdentifiers are correctly empty, and ReaderEndpoint is now distinct from Endpoint — but ReaderEndpoint comes back as the emulator's bind address with the listener port appended in the SAME field: replay output "AssertionError: the reader endpoint is derived from the cluster identifier with a 'cluster-ro-' infix; got '127.0.0.1:35223' for cluster 'sim2real-aur-f2c8f62bd48c'". The particular address, port and generated cluster id are per-run values and are not themselves the defect; the defect is structural and twofold: (a) the reader endpoint is not derived from DBClusterIdentifier and carries no 'cluster-ro-' infix, and (b) an endpoint member is serialized as 'host:port' when AWS serializes a host only and reports the port under DBCluster.Port. The check's later assertions on the writer's 'cluster-' infix, the shared DNS suffix, HostedZoneId and Port are never reached.

Why: a client that reads ReaderEndpoint to open its read path gets a value it cannot use as a hostname — anything that resolves it, appends the port from DBCluster.Port, or validates an Aurora estate by the '.cluster-ro-' form of the reader name mis-handles it (a driver fed 'host:port' as a host plus a separate port produces a doubled port or a resolution failure). Tooling that distinguishes writer from reader by the 'cluster-'/'cluster-ro-' infix cannot classify either endpoint, and a production-readiness audit deriving read-path isolation from the endpoint names reaches no conclusion.

Fix: the RDS DB-cluster endpoint planning and the cluster-record -> DBCluster projection read by DescribeDBClusters. Both cluster-owned authorities must be minted as hostnames derived from DBClusterIdentifier (a 'cluster-' writer name and a 'cluster-ro-' reader name, sharing one DNS suffix and HostedZoneId) with the port reported only under DBCluster.Port, for every available cluster regardless of member count — and each announced name must be one the emulator actually answers on, so the previously closed unreachable-published-host defects are not regressed.

Related open issues, none of which carries this check's current replay key: 20261201T200921Z-rds-secretsmanager-rds-an-aurora-db-cluster-publishes-the-same.md (same check, but keyed on the EARLIER assertion 'reader_host != writer_host'; that half now holds and the check fails one assertion later, on the endpoint's form), 20261123T041052Z-rds-4-net-new-endpoint-publication-causes-a.md and 20261129T033020Z-rds-db-cluster-and-cluster-snapshot-envelopes-drop.md (writer-side/bare-literal and port-publication families), 20261127T014232Z-rds-the-aurora-mysql-reader-endpoint-read-only.md (reader-endpoint data-plane routing).

Traces: rds__secretsmanager.refarch-aur-reader-endpoint-exists-with-zero-reader-instances. Components: services/service-com-amazonaws-rds-amazonrdsv19/src/ops/create_db_cluster.rs (endpoint planning on create) and services/service-com-amazonaws-rds-amazonrdsv19/src/state.rs (DBCluster projection).

## Evidence
Expected (AWS / Smithy DBCluster$ReaderEndpoint, DBCluster$Endpoint, DBCluster$Port): an 'available' Aurora cluster created with zero instances reports DBClusterMembers=[] and ReadReplicaIdentifiers=[] and exposes a reader endpoint that is a HOSTNAME beginning '<DBClusterIdentifier>.cluster-ro-' and a writer endpoint beginning '<DBClusterIdentifier>.cluster-' (never the 'cluster-ro-' one), the two sharing a non-empty DNS suffix and one HostedZoneId, with the connection port reported separately as the integer DBCluster.Port — no endpoint member contains a ':<port>' suffix.

Actual: DescribeDBClusters answers 200 (no error code, no non-2xx anywhere in the flow) with ReaderEndpoint set to the emulator's listener authority including the port in the same string:
  - rds__secretsmanager.refarch-aur-reader-endpoint-exists-with-zero-reader-instances:
    AssertionError: the reader endpoint is derived from the cluster identifier with a 'cluster-ro-' infix; got '127.0.0.1:35223' for cluster 'sim2real-aur-f2c8f62bd48c'
    (raised at check line 61, after the assertions on DBClusterMembers == [], ReadReplicaIdentifiers == [] and ReaderEndpoint != Endpoint all passed)

In that message the fixed text is the sentence about the 'cluster-ro-' infix; the variable parts are the published endpoint value and the generated cluster identifier. '127.0.0.1', the port 35223 and the per-run identifier are environment values and are NOT part of the requirement; the requirement is that the reader endpoint be a hostname derived from DBClusterIdentifier carrying the 'cluster-ro-' infix, with the port carried only by DBCluster.Port.

## Steps to Reproduce
1. Boot the emulator and point an rds client at it.
2. Pick the newest aurora-postgresql 16.x EngineVersion via DescribeDBEngineVersions and create a DB subnet group over the run's private subnets.
3. CreateDBCluster(DBClusterIdentifier=<id>, Engine='aurora-postgresql', EngineVersion=<that version>, MasterUsername='dbadmin', MasterUserPassword=<legal>, ServerlessV2ScalingConfiguration={MinCapacity:0.5, MaxCapacity:1.0}, DBSubnetGroupName=<group>); create NO DB instances.
4. Poll DescribeDBClusters(DBClusterIdentifier=<id>) until Status == 'available'.
5. Read DBCluster.ReaderEndpoint: today it is the emulator's '<host>:<port>' listener literal. Expected a hostname starting '<id>.cluster-ro-'; likewise DBCluster.Endpoint must start '<id>.cluster-' and not '<id>.cluster-ro-', both sharing a DNS suffix and HostedZoneId, with the port only in DBCluster.Port.
6. Re-replay rds__secretsmanager.refarch-aur-reader-endpoint-exists-with-zero-reader-instances.
