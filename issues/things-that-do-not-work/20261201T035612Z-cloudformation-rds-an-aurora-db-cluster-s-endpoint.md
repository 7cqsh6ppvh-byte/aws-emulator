Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__rds.cfn-aurora-cluster-endpoint-outputs-reach-the-cluster
Issue-Key: cloudformation__rds.cfn-aurora-cluster-endpoint-outputs-reach-the-cluster|run#14|PublishedUrlRejected|host, port = ctx.endpoint_host(out["Address"], int(out["Port"]))
Issue-Commit: b62be638b4c53dfa96eb24ee2bd0bc15fb9ea30f

# cloudformation + rds: an Aurora DB cluster's endpoint is published on a *.rds.localhost host the emulator does not serve, so no client can connect to the endpoint the stack outputs

> _Note: this issue was identified against the code base at commit `b62be638b4c53dfa96eb24ee2bd0bc15fb9ea30f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeDBClusters

## Description
ONE net-new root cause for this service heading.

Cause 1 of 1: the Aurora cluster endpoint the emulator publishes (through DescribeDBClusters and the stack's Fn::GetAtt Endpoint.Address output) names a host that is not one of the emulator's own hosts, so the address a caller is told to connect to is not the address the emulator is reachable on.
Failing check: cloudformation__rds.cfn-aurora-cluster-endpoint-outputs-reach-the-cluster (1 check).

AWS: Smithy (rds, awsQuery, com.amazonaws.rds): DBCluster.Endpoint is documented as "The connection endpoint for the primary instance of the DB cluster" — the value is what a client opens a connection to, and an AWS::RDS::DBCluster's Fn::GetAtt Endpoint.Address/Endpoint.Port carry the same host and port. The requirement is not a particular spelling: whatever host the service publishes must be a host that resolves to, and is served by, the endpoint the caller is already talking to (for an emulator: its own announced host, a documented own host, or a loopback address for a loopback endpoint).
Emulator: the published endpoint is a per-run name under the suffix `.rds.localhost` with a port, e.g. `<stack>-cluster-<id>.cluster-<id>.<region>.rds.localhost:<port>`. That host is none of the emulator's own hosts, so the published-address gate refuses it before a connection is attempted: `endpoint_host was given <host>:<port> (published by the emulator or built by the check): its host is not one of the emulator's own hosts; a customer of the emulator needs an own host[:port]`. The generated cluster id, region label and port are per-run values; the defect is the announced host family, not any one value.
Why: a client relying on AWS's behavior reads the stack output or DescribeDBClusters and connects to it. Here that address cannot be resolved or served, so an Aurora cluster the stack reports CREATE_COMPLETE is unusable: every data-plane step after the deploy (connect, create the database, round-trip a row) is unreachable, and the failure surfaces as a DNS/connection error far from its cause.
Fix: the RDS cluster-endpoint minting in the DB-cluster state/serializer — the host put into DBCluster.Endpoint (and ReaderEndpoint, the DBClusterEndpoint resources and the corresponding AWS::RDS::DBCluster Fn::GetAtt values) must be an address the emulator itself serves on the port it publishes.
Traces: cloudformation__rds.cfn-aurora-cluster-endpoint-outputs-reach-the-cluster.

## Evidence
One replay of simparity-behavioral-aws-v1 against the emulator built from this checkout: 1492/2813 passed (53.0%), 765 mismatched, 556 errored, 0 skipped, bootstrap_signal false. cloudformation and rds both answer; this is the only net-new failure under the cloudformation__rds heading.

[mismatch] cloudformation__rds.cfn-aurora-cluster-endpoint-outputs-reach-the-cluster
  context.py:772 in endpoint_host -> context.py:724 in _published_target
  simparity.published.PublishedUrlRejected: endpoint_host was given sim2real-behav-stk-<id>-cluster-<id>.cluster-<id>.us-west-2.rds.localhost:<port> (published by the emulator or built by the check): its host is not one of the emulator's own hosts; a customer of the emulator needs an own host[:port]: the endpoint host, a documented own host or, for a loopback endpoint, a loopback address

Expected (AWS): the cluster's published endpoint host is the address clients connect to — for this emulator, its own announced host (or a loopback address for a loopback endpoint) on the published port, so a connection to Endpoint.Address:Endpoint.Port reaches the cluster.
Actual (emulator): a `*.rds.localhost` host that is not one of the emulator's own hosts, so the address is refused before any connection is attempted. The stack name, generated cluster id, region label and port are per-run values and are not part of the requirement; the announced host not being an own host is the defect.

Model grounding — smithy_query on services/service-com-amazonaws-rds-amazonrdsv19/smithy-model/com-amazonaws-rds-amazonrdsv19.json: DBCluster member Endpoint is documented 'The connection endpoint for the primary instance of the DB cluster.' No wire constraint fixes the hostname, so the requirement is reachability, not spelling.

## Steps to Reproduce
1. git_clone the repo, build and boot the emulator from the checkout, then replay simparity-behavioral-aws-v1.
2. CreateStack with an AWS::RDS::DBCluster (Aurora, with a subnet group and credentials) plus Outputs for Fn::GetAtt <Cluster>.Endpoint.Address and .Endpoint.Port; wait for CREATE_COMPLETE.
3. Read the published endpoint both ways: DescribeStacks -> Outputs, and rds.DescribeDBClusters(DBClusterIdentifier=<id>) -> DBClusters[0].Endpoint / Port.
   Expected: a host the emulator serves on that port (its own announced host, a documented own host, or a loopback address for a loopback endpoint), so a TCP connection to host:port reaches the cluster.
   Observed: '<stack>-cluster-<id>.cluster-<id>.<region>.rds.localhost' with a port — a host that is not one of the emulator's own hosts; the suite's published-address gate refuses it with PublishedUrlRejected and no connection is attempted.
4. Re-replay cloudformation__rds.cfn-aurora-cluster-endpoint-outputs-reach-the-cluster; its data-plane steps (connect, create database 'simparitydb', round-trip a row) have never run, so they may reveal further findings once the endpoint is reachable.
