Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__eks.deploy-cfn-cluster-auto-mode-compute-network-storage-config
Issue-Key: cloudformation__eks.deploy-cfn-cluster-auto-mode-compute-network-storage-config|_failed_reason#11|AssertionError|assert len(rows) == 1, f"expected one CREATE_FAILED row for {logical_id}, got {rows!r}"
Issue-Commit: b62be638b4c53dfa96eb24ee2bd0bc15fb9ea30f

# cloudformation + eks: an EKS Auto Mode cluster stack never reaches CREATE_COMPLETE and the stack records no CREATE_FAILED event for the failing resource, so no failure reason is readable

> _Note: this issue was identified against the code base at commit `b62be638b4c53dfa96eb24ee2bd0bc15fb9ea30f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateStack

## Description
ONE net-new root cause for this service heading.

Cause 1 of 1: the positive-control stack of the EKS Auto Mode check (an AWS::IAM::Role plus an AWS::EKS::Cluster with ComputeConfig.Enabled=true/NodePools=[], KubernetesNetworkConfig and StorageConfig) does not reach CREATE_COMPLETE, and when the check then reads the stack's events to learn why, there is NO CREATE_FAILED row for the logical resource at all.
Failing check: cloudformation__eks.deploy-cfn-cluster-auto-mode-compute-network-storage-config (1 check).

AWS: recorded behavior only for the event stream (no Smithy member governs stack-event text). Two requirements are at stake. (1) A stack whose AWS::EKS::Cluster declares ComputeConfig {Enabled: true, NodePools: []}, AccessConfig {AuthenticationMode: API}, ResourcesVpcConfig with EndpointPublicAccess=false/EndpointPrivateAccess=true, KubernetesNetworkConfig {ElasticLoadBalancing.Enabled: true, IpFamily: ipv4, ServiceIpv4Cidr: <cidr>} and StorageConfig {BlockStorage.Enabled: true} — and whose cluster role attaches the AWS-published policies AmazonEKSClusterPolicy, AmazonEKSComputePolicy, AmazonEKSBlockStoragePolicyV2, AmazonEKSLoadBalancingPolicy and AmazonEKSNetworkingPolicy — reaches CREATE_COMPLETE in AWS, and DescribeCluster then echoes status ACTIVE with exactly those values. (2) Whenever a stack does NOT reach CREATE_COMPLETE, CloudFormation records a CREATE_FAILED event for the resource that failed, carrying the resource-handler reason `Resource handler returned message: "<service message>" (RequestToken: <token>, HandlerErrorCode: <code>)` — that event is the only place a caller can read the cause.
Emulator: the stack settles in a non-CREATE_COMPLETE terminal status, and DescribeStackEvents for the stack contains zero CREATE_FAILED rows for the EksCluster logical resource, so the check fails on `expected one CREATE_FAILED row for EksCluster, got []`. Hypothesis: the stack rolled back on the cluster ROLE instead, because the emulator's AWS-managed-policy catalog does not carry AmazonEKSComputePolicy / AmazonEKSBlockStoragePolicyV2 / AmazonEKSLoadBalancingPolicy / AmazonEKSNetworkingPolicy — the same catalog gap open issue 20261130T123411Z-cloudformation-iam-2-causes-the-aws-managed-policy.md reports for AWSCloudFormationReadOnlyAccess (that issue carries neither this check's replay key nor these policy names, and the suite does not report this check owned, so it does not cover it). Either way the observable divergence is the same pair: the Auto Mode stack does not deploy, and the stack publishes no per-resource CREATE_FAILED reason to explain it.
Why: a client relying on AWS's behavior cannot deploy an EKS Auto Mode cluster, and gets a failed stack it cannot diagnose — the resource-level reason AWS always publishes is missing, so neither a human nor a deploy tool can tell which resource failed or why.
Fix: the AWS::EKS::Cluster / AWS::IAM::Role create path in CloudFormation's resource provisioning (and the IAM AWS-managed-policy catalog the role's ManagedPolicyArns resolve against), plus CloudFormation's stack-event writer, which must record a CREATE_FAILED event with the handler reason for every resource whose create fails before the stack leaves CREATE_IN_PROGRESS.
Traces: cloudformation__eks.deploy-cfn-cluster-auto-mode-compute-network-storage-config.

## Evidence
One replay of simparity-behavioral-aws-v1 against the emulator built from this checkout: 1492/2813 passed (53.0%), 765 mismatched, 556 errored, 0 skipped, bootstrap_signal false. cloudformation and eks both answer.

[mismatch] cloudformation__eks.deploy-cfn-cluster-auto-mode-compute-network-storage-config
  check_cloudformation__eks_deploy_cfn_cluster_auto_mode_compute_network_storage_config.py:263 in run
    reason = _failed_reason(_stack_events(cf, good_id), 'EksCluster')   # taken only when status != CREATE_COMPLETE
  check_...py:114 in _failed_reason
    assert len(rows) == 1, f"expected one CREATE_FAILED row for {logical_id}, got {rows!r}"
  AssertionError: expected one CREATE_FAILED row for EksCluster, got []

That line is reached only from the control-stack branch `if status != 'CREATE_COMPLETE': raise AssertionError(f"control stack ended {status!r}: {reason!r}")`, so two things are true at once: the control stack did NOT reach CREATE_COMPLETE, and its event stream carries no CREATE_FAILED row for the logical resource EksCluster.

Expected (AWS): stack CREATE_COMPLETE; DescribeCluster(name=<cluster>) -> status ACTIVE, resourcesVpcConfig.endpointPublicAccess=false / endpointPrivateAccess=true, computeConfig.enabled=true with nodePools=[] and no nodeRoleArn, kubernetesNetworkConfig.elasticLoadBalancing.enabled=true / ipFamily='ipv4' / serviceIpv4Cidr=<the declared cidr>, storageConfig.blockStorage.enabled=true. If instead the stack fails, exactly one CREATE_FAILED event for the failing logical resource with reason 'Resource handler returned message: "<message>" (RequestToken: <token>, HandlerErrorCode: <code>)'.
Actual (emulator): a non-CREATE_COMPLETE terminal status with no CREATE_FAILED event for EksCluster, i.e. no readable reason. Cluster and stack names are per-run; the CREATE_COMPLETE outcome and the presence of a per-resource CREATE_FAILED reason are the requirement.

The template's cluster role attaches arn:<partition>:iam::aws:policy/{AmazonEKSClusterPolicy, AmazonEKSComputePolicy, AmazonEKSBlockStoragePolicyV2, AmazonEKSLoadBalancingPolicy, AmazonEKSNetworkingPolicy}; the emulator is already known to answer 404 NoSuchEntity for at least one AWS-published managed policy (AWSCloudFormationReadOnlyAccess), which is why the role is the prime suspect for the rollback.

## Steps to Reproduce
1. git_clone the repo, build and boot the emulator from the checkout, then replay simparity-behavioral-aws-v1.
2. CreateStack(Capabilities=['CAPABILITY_IAM']) with (a) an AWS::IAM::Role trusted by eks.amazonaws.com for sts:AssumeRole+sts:TagSession whose ManagedPolicyArns are arn:aws:iam::aws:policy/AmazonEKSClusterPolicy, .../AmazonEKSComputePolicy, .../AmazonEKSBlockStoragePolicyV2, .../AmazonEKSLoadBalancingPolicy, .../AmazonEKSNetworkingPolicy, and (b) an AWS::EKS::Cluster with RoleArn=GetAtt role Arn, ResourcesVpcConfig {SubnetIds: two subnets, EndpointPublicAccess: false, EndpointPrivateAccess: true}, AccessConfig {AuthenticationMode: API}, ComputeConfig {Enabled: true, NodePools: []}, KubernetesNetworkConfig {ElasticLoadBalancing {Enabled: true}, IpFamily: ipv4, ServiceIpv4Cidr: 10.95.0.0/16}, StorageConfig {BlockStorage {Enabled: true}}.
   Expected: stack CREATE_COMPLETE and eks.DescribeCluster echoing every value above with status ACTIVE.
   Observed: the stack settles in a non-CREATE_COMPLETE terminal status.
3. Call DescribeStackEvents(StackName=<that stack>) and look for ResourceStatus=='CREATE_FAILED' rows.
   Expected: exactly one for the resource that failed, with reason 'Resource handler returned message: "<message>" (RequestToken: <token>, HandlerErrorCode: <code>)'.
   Observed: none for EksCluster — the stack failed with no readable per-resource reason.
4. Narrow the role suspicion: iam.AttachRolePolicy(RoleName=<a test role>, PolicyArn='arn:aws:iam::aws:policy/AmazonEKSComputePolicy') and repeat for AmazonEKSBlockStoragePolicyV2, AmazonEKSLoadBalancingPolicy and AmazonEKSNetworkingPolicy. Expected HTTP 200 each; a 404 NoSuchEntity identifies the catalog gap as the trigger.
5. Re-replay cloudformation__eks.deploy-cfn-cluster-auto-mode-compute-network-storage-config. Its negative half (NodeRoleArn without NodePools must be refused) has never run, so it may then reveal further assertions; those are separate findings, not this issue.
