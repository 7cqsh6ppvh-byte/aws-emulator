Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__rds.deploy-cfn-rds-group-resource-types-provision-and-deprovision
Issue-Key: cloudformation__rds.deploy-cfn-rds-group-resource-types-provision-and-deprovision|run#46|AssertionError|assert endpoint_label == names["global_cluster"], (
Issue-Commit: 631d3efe0a51cfb245a792593992c203bf9758fd

# RDS global cluster endpoint is minted as a bare IP address instead of a hostname derived from the cluster identifier

> _Note: this issue was identified against the code base at commit `631d3efe0a51cfb245a792593992c203bf9758fd`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateGlobalCluster

## Description
Cause 1 of 1: the endpoint RDS reports for a CloudFormation-provisioned global cluster is an address whose leading DNS label is not the cluster identifier.

AWS: a global cluster's (and its members') endpoint is a DNS name whose first label is derived from the cluster identifier the request supplied — e.g. <global-cluster-identifier>.<...>.rds.amazonaws.com — so a client can tie an endpoint back to the resource that owns it. Recorded behavior only (the endpoint string is a free-form String in the RDS model): the recording asserts the endpoint's leading label equals the global cluster identifier.

Emulator: mints the endpoint as the literal address 127.0.0.1, whose leading label is "127", for the global cluster created by the stack. The requirement is the derivation (leading label = the identifier from the request), not any one host or domain: the host/port of a local run is environment-specific, but an address with no identifier-derived label cannot satisfy it.

Why: clients that resolve or route by endpoint — connection strings built from DescribeGlobalClusters/DescribeDBClusters, failover tooling that matches endpoints to cluster ids — cannot distinguish one cluster's endpoint from another's, and every global cluster appears to live at the same address.

Fix: endpoint minting in the RDS service's global-cluster/cluster state (the component that assigns the Endpoint value at create time), so the identifier supplied in the request leads the hostname.

Traces: cloudformation__rds.deploy-cfn-rds-group-resource-types-provision-and-deprovision.

## Evidence
deploy-cfn-rds-group-resource-types-provision-and-deprovision — AssertionError: RDS minted global cluster endpoint '127.0.0.1' whose leading label '127' does not match the identifier 'sim2real-cfnrds-gc-<suffix>'

## Steps to Reproduce
1. CreateStack with the RDS group resource types including an AWS::RDS::GlobalCluster with an explicit GlobalClusterIdentifier.
2. After CREATE_COMPLETE, read the global cluster's endpoint through RDS.
3. Split the endpoint on '.': the first label must equal the GlobalClusterIdentifier; the emulator returns 127.0.0.1.
