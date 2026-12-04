Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: neptune.cluster-port-survives-modify-then-blocks-duplicate-and-busy-delete neptune.create-cluster-port-outside-valid-range-rejected neptune.instance-endpoint-port-inherits-cluster-custom-port neptune.modify-cluster-port-outside-valid-range-rejected neptune.modify-cluster-port-propagates-to-member-and-new-member-port-is-cluster-scoped
Issue-Shape-Id: com.amazonaws.neptune#AmazonRDSv19
Issue-Key: neptune.cluster-port-survives-modify-then-blocks-duplicate-and-busy-delete|run#10|AssertionError|assert created["Port"] == _PORT, f"cluster Port was {created['Port']!r}, expected {_PORT}"
Issue-Key: neptune.create-cluster-port-outside-valid-range-rejected|run#15|AssertionError|assert created["Port"] == _MIN_PORT, created
Issue-Key: neptune.instance-endpoint-port-inherits-cluster-custom-port|run#10|AssertionError|assert created_cluster["Port"] == _CUSTOM_PORT, created_cluster
Issue-Key: neptune.modify-cluster-port-outside-valid-range-rejected|run#9|AssertionError|assert created["Port"] == _STARTING_PORT, created
Issue-Key: neptune.modify-cluster-port-propagates-to-member-and-new-member-port-is-cluster-scoped|run#11|AssertionError|assert created_cluster["Port"] == _INITIAL_PORT, created_cluster
Issue-Commit: 973925b793e140d687eb47771c58d3b162cfb59d

# Neptune CreateDBCluster discards the requested Port: the cluster is created on a random ephemeral port instead of the port the request named (or the 8182 engine default)

> _Note: this issue was identified against the code base at commit `973925b793e140d687eb47771c58d3b162cfb59d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateDBCluster

## Description
All five net-new behavioral failures in the `neptune` service share ONE root cause. THIS ISSUE HAS 1 CAUSE.

Cause 1 of 1: CreateDBCluster ignores the request's `Port` member and stores/publishes an arbitrary per-call ephemeral port instead.

AWS: Smithy (services/service-com-amazonaws-neptune-amazonrdsv19/smithy-model/com-amazonaws-neptune-amazonrdsv19.json) models `CreateDBClusterMessage.Port` (IntegerOptional) with doc "The port number on which the instances in the DB cluster accept connections. Default: 8182", and `DBCluster.Port` with doc "Specifies the port that the database engine is listening on". So the port is a CLIENT-CHOSEN, CLUSTER-SCOPED configuration value: when the request names `Port=N` and N is inside the accepted 1150-65535 endpoint-port range, the created cluster's `CreateDBClusterResult.DBCluster.Port` is exactly N, every subsequent `DescribeDBClusters` reports N, a member instance created into the cluster reports `Endpoint.Port == N`, an unrelated `ModifyDBCluster`/`ModifyDBInstance` (e.g. PreferredMaintenanceWindow only) leaves it at N, and `ModifyDBCluster(Port=M, ApplyImmediately=true)` moves it to M and only to M. When the request names no `Port` at all, the value is the engine default 8182. The value is never chosen by the serving process, and it is stable across reads and across restarts.

Emulator: the requested `Port` is accepted (HTTP 200, no error) but discarded. The cluster comes back with a random high port that matches neither the request nor the engine default, and a different value on every create. Observed: a create with Port=8191 returned Port=34135; a create with Port=1150 returned Port=41503; a create with Port=8182 returned Port=40095; a create with Port=8183 returned Port=42971; a create with the custom port of `instance-endpoint-port-inherits-cluster-custom-port` returned Port=38591. (Those particular numbers are per-run values, not requirements — the requirement is `DBCluster.Port == the request's Port`, or 8182 when the request omits it.) The rest of each cluster projection is otherwise well-formed, so this is purely the Port member being sourced from somewhere other than the create request. Because the very first assertion after create trips, these five checks never get to exercise what they were written for: port survival across unrelated modifies, instance `Endpoint.Port` inheritance from the cluster, `ModifyDBCluster(Port)` propagation to an existing member, and the `InvalidParameterCombination` refusal of a per-member Port. Those downstream behaviors are UNVERIFIED here, not reported as passing.

Note on an existing issue that is NOT this one and does not carry these checks' replay keys: open issue 20261116T010226Z-neptune-dbcluster-projection-publishes-the-emulator-s-listener.md (wire corpus) reports the adjacent symptom that `DBCluster.Port` is the emulator's own data-listener port rather than the engine default 8182 when the create names NO port, and its appended notes argue that the published port must stay the address the emulator actually answers the data plane on, while asserting that "the port the create configured stays on the cluster record: ModifyDBCluster moves it and the endpoint-port range refusal reads it". These five behavioral checks show that second half does NOT hold: the port the create configured is not on the record that CreateDBCluster/DescribeDBClusters return, and the value served is not the emulator's single stable listener port either — it differs per cluster and per call, so it cannot be a deliberate "address we serve on" projection of one bound socket. Whatever the resolution of the published-vs-served-port argument, a cluster created with `Port=8191` must not report 34135 while another created in the same boot reports 38591.

Why: `DBCluster.Port` is the documented way a client learns where the Gremlin/openCypher/SPARQL engine listens, and a client that names a non-default port does so because its security groups, service discovery, connection strings and client config are pinned to that port. Against this emulator every such client is handed a port it never asked for, a different one per cluster, so connection strings and any infrastructure keyed on the configured port are wrong; a client that round-trips its own desired state against DescribeDBClusters never converges, and a client that reconciles ("the cluster's port drifted — modify it back") loops forever.

Fix: the CreateDBCluster handler's input handling and the cluster state it writes — the created cluster record must persist the request's `Port` (defaulting to the Neptune engine constant 8182 when absent) and the shared DBCluster projection must render `Port` from that stored value, not from a per-call or per-process generated number. The member-instance `Endpoint.Port` projection and `ModifyDBCluster(Port)` must read the same stored value so the cluster, not the instance and not the host process, owns the port.

Traces (failing behavioral checks, all service `neptune`): neptune.cluster-port-survives-modify-then-blocks-duplicate-and-busy-delete, neptune.create-cluster-port-outside-valid-range-rejected, neptune.instance-endpoint-port-inherits-cluster-custom-port, neptune.modify-cluster-port-outside-valid-range-rejected, neptune.modify-cluster-port-propagates-to-member-and-new-member-port-is-cluster-scoped.

## Evidence
Replay of simparity-behavioral-aws-v1 against the emulator built from this checkout: 10/21 passed, bootstrap_signal=false, so the emulator was serving. Service `neptune`: 4/9 passed, 5 failed — all five with verdict `mismatch` on the first post-create Port assertion.

1. neptune.cluster-port-survives-modify-then-blocks-duplicate-and-busy-delete — CreateDBCluster(Engine=neptune, Port=8191, DBSubnetGroupName=<sng>, DeletionProtection=false), then DescribeDBClusters once Status==available:
   AssertionError: cluster Port was 34135, expected 8191
   (check line 149: `assert created["Port"] == _PORT`)

2. neptune.create-cluster-port-outside-valid-range-rejected — the NEGATIVE half passed: CreateDBCluster with Port=1149 was correctly refused with Code `InvalidParameterValue` / Message `Invalid endpoint port 1149. Valid range is: 1150-65535 ` and left no cluster behind (DescribeDBClusters -> `DBClusterNotFoundFault` / `DBCluster <id> not found.`). The POSITIVE neighbour then failed: CreateDBCluster(Port=1150) returned 200 with a DBCluster whose `'Port': 41503`.
   AssertionError at check line 101: `assert created["Port"] == _MIN_PORT` (1150)
   Full served DBCluster: {'AllocatedStorage': 1, 'DBClusterIdentifier': 'sim2real-neptune-portmin-...', 'DBClusterParameterGroup': 'default.neptune1.4', 'Status': 'creating', 'Engine': 'neptune', 'EngineVersion': '1.4.8.0', 'Port': 41503, ...}

3. neptune.instance-endpoint-port-inherits-cluster-custom-port — CreateDBCluster with the check's custom port returned `'Port': 38591`.
   AssertionError at check line 51: `assert created_cluster["Port"] == _CUSTOM_PORT`

4. neptune.modify-cluster-port-outside-valid-range-rejected — CreateDBCluster(Port=8182, the engine default) returned `'Port': 40095`.
   AssertionError at check line 83: `assert created["Port"] == _STARTING_PORT` (8182)

5. neptune.modify-cluster-port-propagates-to-member-and-new-member-port-is-cluster-scoped — CreateDBCluster(Port=8183) returned `'Port': 42971`.
   AssertionError at check line 57: `assert created_cluster["Port"] == _INITIAL_PORT` (8183)

Five creates in one replay returned five unrelated ports (34135, 41503, 40095, 42971, 38591), none equal to the requested port and none equal to each other, so the served value is generated per call rather than echoed from the request or taken from one fixed engine/listener constant.

Model evidence (smithy_query, model services/service-com-amazonaws-neptune-amazonrdsv19/smithy-model/com-amazonaws-neptune-amazonrdsv19.json): CreateDBClusterMessage.Port doc = "The port number on which the instances in the DB cluster accept connections. Default: 8182". The 1150-65535 range the emulator already enforces on the reject path is the same range AWS accepts, which confirms the handler reads the member — it just does not store it.

Not claimed as requirements: the generated cluster identifiers, DbClusterResourceId, ClusterCreateTime, the 127.0.0.1 Endpoint/ReaderEndpoint hosts, and the specific wrong port numbers above. The requirement is the relation `DBCluster.Port == CreateDBClusterMessage.Port` (else 8182).

## Steps to Reproduce
1. Clone the repo, build and boot the emulator from the checkout, and replay the simparity-behavioral-aws-v1 suite (bootstrap_signal must be false — the neptune front door answers).
2. Minimal reproduction of the cause:
   a. neptune.create_db_subnet_group(DBSubnetGroupName=<sng>, DBSubnetGroupDescription=..., SubnetIds=<subnets>)
   b. resp = neptune.create_db_cluster(DBClusterIdentifier=<id>, Engine="neptune", Port=8191, DBSubnetGroupName=<sng>, DeletionProtection=False)
   c. Assert resp["DBCluster"]["Port"] == 8191. It currently comes back an unrelated high port (e.g. 34135).
   d. Assert neptune.describe_db_clusters(DBClusterIdentifier=<id>)["DBClusters"][0]["Port"] == 8191 — the read-back must agree with the request, and must not change between calls or between emulator restarts.
   e. Repeat (b) for a second cluster in the same boot with Port=8183: the two clusters must report 8191 and 8183 respectively, not two freshly generated numbers.
   f. Omit Port entirely on a third create: the cluster must report the Neptune engine default 8182.
3. Re-replay exactly these five checks to confirm the fix: neptune.cluster-port-survives-modify-then-blocks-duplicate-and-busy-delete, neptune.create-cluster-port-outside-valid-range-rejected, neptune.instance-endpoint-port-inherits-cluster-custom-port, neptune.modify-cluster-port-outside-valid-range-rejected, neptune.modify-cluster-port-propagates-to-member-and-new-member-port-is-cluster-scoped.
4. Note that each of those five trips on its FIRST post-create assertion, so fixing the stored port will expose the behaviors they were written to verify and which are currently unexercised: port survival across an unrelated ModifyDBCluster/ModifyDBInstance, a member instance's Endpoint.Port inheriting the cluster port, ModifyDBCluster(Port, ApplyImmediately=True) propagating to an existing member, the per-member explicit-Port refusal (InvalidParameterCombination / "The requested DB Instance will be a member of a DB Cluster. Set database endpoint port number for the DB Cluster."), and the ModifyDBCluster out-of-range refusal (InvalidParameterValue / "Invalid endpoint port 1149. Valid range is: 1150-65535 "). Expect follow-on failures there to be reported separately.
5. Do NOT treat open issue 20261116T010226Z-neptune-dbcluster-projection-publishes-the-emulator-s-listener.md as covering this: it is a wire-corpus report about the no-Port create publishing the listener port, it does not carry these five checks' replay keys, and its own notes assert the configured port stays on the cluster record — which these checks disprove.
