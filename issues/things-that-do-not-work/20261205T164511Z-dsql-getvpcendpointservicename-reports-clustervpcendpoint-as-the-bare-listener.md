Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: dsql.get-vpc-endpoint-service-name-valid
Issue-Shape-Id: com.amazonaws.dsql#DSQL
Issue-Key: dsql.get-vpc-endpoint-service-name-valid|run#11|AssertionError|assert re.fullmatch(r"[A-Za-z0-9.-]+(:\d+)?", endpoint) and endpoint.startswith(f"{identifier}."), (
Issue-Commit: 9a3eb77888749681e2925be2da3f68575c4b3203

# dsql GetVpcEndpointServiceName reports clusterVpcEndpoint as the bare listener address instead of a DNS name whose leading label is the cluster identifier

> _Note: this issue was identified against the code base at commit `9a3eb77888749681e2925be2da3f68575c4b3203`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetVpcEndpointServiceName

## Description
Cause 1 of 1: GetVpcEndpointServiceName answers 200 with a well-formed `serviceName` but reports `clusterVpcEndpoint` as the raw address the emulator's PostgreSQL listener happens to be bound on (a bare loopback literal), so the member no longer names the cluster it is the VPC connection endpoint FOR. Failing check id: dsql.get-vpc-endpoint-service-name-valid.

AWS: Smithy (services/service-com-amazonaws-dsql-dsql/smithy-model/com-amazonaws-dsql-dsql.json; smithy_query query="operation" operation="GetVpcEndpointServiceName"): GET /clusters/{identifier}/vpc-endpoint-service-name -> 200, output members `serviceName` (ServiceName, required, @length(1,128), pattern ^com\.amazonaws\.[a-z0-9-]+\.dsql[a-z0-9-]*$) and `clusterVpcEndpoint` (ClusterVpcEndpoint, pattern ^[a-zA-Z0-9.-]+$), documented as "The VPC connection endpoint for the cluster." The model constrains only the character set, so the requirement is structural rather than a literal string: the value is the per-cluster DNS name a client in the VPC dials to reach THAT cluster's data plane, and on real AWS it is a hostname whose leading DNS label is the 26-character cluster identifier the request named (the same cluster-qualified name family the cluster's `endpoint` is in), followed by the service/region suffix. Two different clusters therefore get two different values, and the value can be matched back to the cluster that produced it. No error code or message is involved — this is a 200 success whose member value diverges.

Emulator: the 200 body carries `clusterVpcEndpoint` = the bare address of the listener the store holds for the cluster — observed as `127.0.0.1`, with no cluster identifier label and no region/service suffix at all. The identifier the call named (a 26-char ClusterId such as the one the check created) appears nowhere in the value, and because the value is just the process's bound address it is the SAME string for every cluster this emulator holds. The handler takes `state.cluster_planes[identifier].served_endpoint().address` verbatim and hands it to `crate::state::cluster_vpc_endpoint(ctx, ...)`, which renders the serving address rather than a name derived from the cluster.

Why: a client relying on AWS's behavior uses `clusterVpcEndpoint` as the cluster's private DNS name — it stores it per cluster, builds connection strings from it, and presigns DSQL IAM auth tokens (GenerateDbConnectAdminAuthToken / GenerateDbConnectAuthToken) for exactly that hostname. A single account-wide literal address breaks all three: the value cannot distinguish one cluster from another (two clusters are indistinguishable by their reported endpoint, so a client that keys connection config by it silently crosses clusters), it is not a name any SigV4-presigned token can be scoped to per cluster, and any client or test that validates the member names the cluster it asked about rejects the reply as malformed. This is distinct from the already-open issues about the cluster `endpoint` published by CreateCluster/GetCluster (20261109T235613Z-dsql-publishes-a-cluster-endpoint-on-a-host.md and the listener-reachability issues 20261023T121409Z / 20261107T211056Z / 20261122T190000Z): those concern the `endpoint` member and whether a listener answers it; none of them touches GetVpcEndpointServiceName's `clusterVpcEndpoint`, and none is marked as owning this check in the replay report.

Fix: the derivation of the VPC connection endpoint in the DSQL service's state — the `cluster_vpc_endpoint` helper that GetVpcEndpointServiceName's handler calls — must render a cluster-qualified host whose leading label is that cluster's identifier (the same way `vpc_endpoint_service_name` derives the service name from the cluster's stored region and endpoint-service suffix), rather than returning the listener's bound address unchanged. It must stay an address this emulator actually answers that cluster's PostgreSQL data plane at (the port may be appended as host:port), so the member remains dialable while still naming the cluster; the concrete host/port of a given deployment is environment-specific and is not the requirement. Every read path that reports a cluster's VPC endpoint must go through that one helper so two reads of one cluster cannot drift.

Traces: dsql.get-vpc-endpoint-service-name-valid (verdict mismatch) — AssertionError: expected clusterVpcEndpoint to be a well-formed host named for identifier '<26-char ClusterId>', got '127.0.0.1'; the identifier and the loopback literal are per-run/per-environment values, the invariant being violated is that the value's leading label is the cluster's identifier. File citations: services/service-com-amazonaws-dsql-dsql/src/ops/get_vpc_endpoint_service_name.rs lines 196-216 (served_plane_host read off `state.cluster_planes[...].served_endpoint().address`, then passed straight to `crate::state::cluster_vpc_endpoint`); services/service-com-amazonaws-dsql-dsql/src/state.rs `cluster_vpc_endpoint` (the helper that renders the member) and lines 1834-1847 `vpc_endpoint_service_name` (the sibling helper that does derive its value from the stored cluster).

## Evidence
Failing behavioral check under service heading `### dsql`:

  #### [mismatch] dsql.get-vpc-endpoint-service-name-valid
  File "check_dsql_get_vpc_endpoint_service_name_valid.py", line 33, in run
    assert re.fullmatch(r"[A-Za-z0-9.-]+(:\d+)?", endpoint) and endpoint.startswith(f"{identifier}."), (
  AssertionError: expected clusterVpcEndpoint to be a well-formed host named for identifier '01m93hacn8xtx3p0wr6fwq7r0x', got '127.0.0.1'

The check creates a cluster (CreateCluster with deletionProtectionEnabled=false), then calls GetVpcEndpointServiceName(identifier=<new identifier>). `serviceName` satisfied both earlier assertions (it matches ^com\.amazonaws\.[a-z0-9-]+\.dsql[a-z0-9-]*$ and contains the request region), so the sole divergence is `clusterVpcEndpoint`.

Expected (AWS): 200 whose `clusterVpcEndpoint` is a DNS host (optionally host:port) whose leading label is the 26-character cluster identifier the request named, i.e. a per-cluster name — the literal hostname is not asserted, only that it is well formed under ^[a-zA-Z0-9.-]+$ and names that cluster.
Actual (emulator): 200 whose `clusterVpcEndpoint` is the bare bound listener address (`127.0.0.1` in this environment) — no identifier label, no region/service suffix, and identical for every cluster the emulator holds. The loopback literal and the identifier shown above are per-run values; the fixed part of the divergence is that the value is the serving address verbatim instead of a name derived from the cluster.
Status/error code/message: none — no error is returned; the divergence is a member value inside a 200 success body.

## Steps to Reproduce
1. Point an AWS DSQL client at the emulator.
2. Call CreateCluster (POST /cluster) with deletionProtectionEnabled=false; note the 26-character `identifier` in the 200 response.
3. Call GetVpcEndpointServiceName(identifier=<that identifier>) (GET /clusters/{identifier}/vpc-endpoint-service-name).
4. Observe 200 with a valid `serviceName` (com.amazonaws.<region>.dsql-<suffix>) but `clusterVpcEndpoint` equal to the emulator's bare listener address (e.g. 127.0.0.1) — it does not begin with "<identifier>." and carries no region/service suffix.
5. Repeat steps 2-3 for a second cluster: the two clusters report the SAME `clusterVpcEndpoint`, so the member cannot identify which cluster it fronts.
6. Re-replay dsql.get-vpc-endpoint-service-name-valid to confirm a fix.
