Issue-Source: trace-sweep-divergence
Issue-Trace: eks-cluster-provider-explicit-off-switches-logging-update-tags-and-node-group-held-at-zero
Issue-Step: task#9
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: eks-cluster-provider-explicit-off-switches-logging-update-tags-and-node-group-held-at-zero
Issue-Shape-Id: com.amazonaws.eks#AWSWesleyFrontend
Issue-Key: eks|CreateCluster|2xx->2xx|$.cluster.kubernetesNetworkConfig.serviceIpv4Cidr
Issue-Key: eks|DescribeCluster|2xx->2xx|$.cluster.kubernetesNetworkConfig.serviceIpv4Cidr
Issue-Key: eks|DeleteCluster|2xx->2xx|$.cluster.kubernetesNetworkConfig.serviceIpv4Cidr
Issue-Commit: 40a18db47a25beb156e41a3a88717412175f8ec1

# eks cluster kubernetesNetworkConfig.serviceIpv4Cidr default is hard-coded instead of chosen against the cluster VPC (3 causes)

> _Note: this issue was identified against the code base at commit `40a18db47a25beb156e41a3a88717412175f8ec1`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateCluster

## Description
THREE net-new divergence clusters in the eks service, all found by replaying the wire fixture corpus (trace set simparity-wire-aws-v1) against the emulator built from this checkout, and all reported unowned by the replay (owned_by empty, stub_path empty). They share one fault: when CreateCluster omits kubernetesNetworkConfig.serviceIpv4Cidr the emulator assigns a FIXED service CIDR block instead of selecting the block EKS would assign for that cluster's VPC, and the stored wrong value is then echoed by every later read of the cluster record. Each cause below is a SEPARATE divergence cluster with its own fixture/step and must be re-replayed and closed individually.

Adjacent issue named so a fixer does not close these as duplicates: 20261121T211322Z-eks-createcluster-defaults-kubernetesnetworkconfig-serviceipv4cidr-to-172-20.md is RESOLVED (a resolved issue covers nothing) and it reported the SAME member diverging in the OPPOSITE direction (emulator 172.20.0.0/16 where the recording wanted 10.100.0.0/16). The emulator now answers 10.100.0.0/16 unconditionally, which is why this fixture — whose recording shows 172.20.0.0/16 — diverges. The defect is therefore not 'the constant is the wrong one of the two' but 'the default is a constant at all': it must be derived from the cluster's VPC CIDR blocks so that both recordings are reproduced by the same rule. The other resolved issue on this member is 20261117T163844Z-eks-cluster-plane-responses-diverge-default-serviceipv4cidr-oidc.md.

Cause 1 of 3: CreateCluster response carries the wrong default service CIDR.
  AWS: Smithy (services/service-com-amazonaws-eks-awswesleyfrontend/smithy-model/com-amazonaws-eks-awswesleyfrontend.json): CreateCluster is POST /clusters, 200, output cluster : Cluster; input member kubernetesNetworkConfig targets KubernetesNetworkConfigRequest, whose serviceIpv4Cidr documentation states 'If you don't specify a block, Kubernetes assigns addresses from either the 10.100.0.0/16 or 172.20.0.0/16 CIDR blocks', and requires that the block 'Doesn't overlap with any CIDR block assigned to the VPC that you selected for VPC'. KubernetesNetworkConfigResponse.serviceIpv4Cidr repeats the same rule and adds that the value is fixed at creation and cannot be changed. So the modelled requirement is a CHOICE between the two reserved blocks, constrained by the cluster VPC's CIDRs — not a constant. The recording for this cluster (created with no serviceIpv4Cidr) shows the chosen block at $.cluster.kubernetesNetworkConfig.serviceIpv4Cidr on the 200 response as 172.20.0.0/16, while the recording behind the resolved issue above shows 10.100.0.0/16 for a different cluster's VPC. Hypothesis: EKS picks one reserved block and falls back to the other when the first overlaps a CIDR assigned to the cluster's VPC; the two recordings establish that BOTH outcomes occur, not which block is preferred.
  Emulator: answers 200 with $.cluster.kubernetesNetworkConfig.serviceIpv4Cidr = 10.100.0.0/16 for this request (value_mismatch, expected 172.20.0.0/16). Every other member of the response matched, so only the default-selection is at fault.
  Why: the service CIDR is what a client derives cluster-internal addresses from — the cluster DNS service address (the .10 of the service range) used to configure kubelet/CoreDNS, and any route, security-group or VPC-peering plan that must avoid the cluster's service range. A client that reads the emulator's cluster configures addresses out of a range the cluster does not use on AWS, and (worse, given the overlap rule) a range that may collide with the VPC's own addresses.
  Fix: the CreateCluster handler's default assignment for kubernetesNetworkConfig and the cluster record it writes to state — the block must be selected against the CIDRs of the VPC named in resourcesVpcConfig rather than emitted as a constant; the stored value, not only the response projection, must change.
  Traces: eks-cluster-provider-explicit-off-switches-logging-update-tags-and-node-group-held-at-zero#task#9 (1 affected step).

Cause 2 of 3: DescribeCluster echoes the wrong default service CIDR from stored state.
  AWS: Smithy: DescribeCluster is GET /clusters/{name}, 200, output cluster : Cluster, so the read projects the cluster record including kubernetesNetworkConfig.serviceIpv4Cidr, which the response shape documents as immutable after creation. The recording shows the same block CreateCluster assigned for this cluster (172.20.0.0/16).
  Emulator: answers 200 with $.cluster.kubernetesNetworkConfig.serviceIpv4Cidr = 10.100.0.0/16 (value_mismatch), on both the post-create read and a later read of the same cluster in the same trajectory.
  Why: a client that discovers an existing cluster's service range (rather than reading the create response) gets the same wrong range, so node bootstrap and network planning performed from a describe are equally wrong.
  Fix: same component as Cause 1 — the cluster record written at CreateCluster; the DescribeCluster projection is faithful to whatever state holds and becomes correct once the stored default does. Listed separately because it is a separately recorded step that must be re-replayed.
  Traces: eks-cluster-provider-explicit-off-switches-logging-update-tags-and-node-group-held-at-zero#task#10 (representative; 2 affected steps, the other being ...#task#20 of the same fixture).

Cause 3 of 3: DeleteCluster echoes the wrong default service CIDR.
  AWS: Smithy: DeleteCluster is DELETE /clusters/{name}, 200, output cluster : Cluster, so the deletion response projects the cluster record including kubernetesNetworkConfig.serviceIpv4Cidr; the recording shows the block the cluster was created with (172.20.0.0/16).
  Emulator: answers 200 with $.cluster.kubernetesNetworkConfig.serviceIpv4Cidr = 10.100.0.0/16 (value_mismatch).
  Why: the terminal read of the cluster reports a service range the cluster never had on AWS, so a client that records or audits the cluster's network configuration at teardown captures the wrong range.
  Fix: same component as Cause 1; separately recorded step, so separately re-replayed.
  Traces: eks-cluster-provider-explicit-off-switches-logging-update-tags-and-node-group-held-at-zero#task#28 (1 affected step).

Note on recorded values: 172.20.0.0/16 and 10.100.0.0/16 are the two blocks the model names; which of them a given cluster gets is the behaviour under test, and this fixture's literal value is cited only to identify the diverging member, not as a new constant to hard-code.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout: emulator_up true (/__admin/health 200, data listener accepting), bootstrap_signal false, 58 fixtures replayed, 486 steps, 392 passed, 93 mismatched, 1 errored, 0 blocked, score 80.7%, 10 divergence clusters. The three clusters below are reported with owned_by empty and stub_path empty.

Cause 1 — fixture eks-cluster-provider-explicit-off-switches-logging-update-tags-and-node-group-held-at-zero, step task#9, operation CreateCluster, verdict mismatch, expected_status 200 / actual_status 200, divergence key "service=eks|CreateCluster|status=200->200|keys=$.cluster.kubernetesNetworkConfig.serviceIpv4Cidr", affected_count 1. Replay detail: "$.cluster.kubernetesNetworkConfig.serviceIpv4Cidr: value_mismatch (expected '172.20.0.0/16', got '10.100.0.0/16')".

Cause 2 — same fixture, step task#10, operation DescribeCluster, mismatch, 200 -> 200, key "service=eks|DescribeCluster|status=200->200|keys=$.cluster.kubernetesNetworkConfig.serviceIpv4Cidr", affected_count 2 (task#10 and task#20). Same detail: expected '172.20.0.0/16', got '10.100.0.0/16'.

Cause 3 — same fixture, step task#28, operation DeleteCluster, mismatch, 200 -> 200, key "service=eks|DeleteCluster|status=200->200|keys=$.cluster.kubernetesNetworkConfig.serviceIpv4Cidr", affected_count 1. Same detail: expected '172.20.0.0/16', got '10.100.0.0/16'.

Smithy model consulted: services/service-com-amazonaws-eks-awswesleyfrontend/smithy-model/com-amazonaws-eks-awswesleyfrontend.json — CreateCluster (POST /clusters, 200, kubernetesNetworkConfig : KubernetesNetworkConfigRequest, resourcesVpcConfig required), DescribeCluster (GET /clusters/{name}, 200), DeleteCluster (DELETE /clusters/{name}, 200), and shapes KubernetesNetworkConfigRequest.serviceIpv4Cidr ('If you don't specify a block, Kubernetes assigns addresses from either the 10.100.0.0/16 or 172.20.0.0/16 CIDR blocks ... Doesn't overlap with any CIDR block assigned to the VPC that you selected for VPC') and KubernetesNetworkConfigResponse.serviceIpv4Cidr (same two blocks; immutable after creation).

Expected (AWS, recorded): the service CIDR EKS assigned for this cluster's VPC, 172.20.0.0/16, on create, on both describes and on delete. Actual (emulator): 10.100.0.0/16 on all four steps. No status or error class is at stake — all four responses are 200 and every other member matched.

## Steps to Reproduce
1. git clone the project repository and build the emulator from this checkout.
2. Replay the wire fixture corpus (trace set simparity-wire-aws-v1) against it.
3. Representative divergence: fixture eks-cluster-provider-explicit-off-switches-logging-update-tags-and-node-group-held-at-zero, step task#9 (CreateCluster). The other TWO causes are separate clusters and must each be re-replayed before this issue is closed: ...#task#10 (Cause 2, DescribeCluster; also ...#task#20) and ...#task#28 (Cause 3, DeleteCluster).
4. Manually, against the emulator's data listener: POST /clusters with resourcesVpcConfig naming the fixture's VPC/subnets and with kubernetesNetworkConfig.serviceIpv4Cidr OMITTED. Read cluster.kubernetesNetworkConfig.serviceIpv4Cidr on the 200 response: the emulator returns 10.100.0.0/16 where the recording for this VPC shows 172.20.0.0/16.
5. GET /clusters/<name> and then DELETE /clusters/<name> and read the same member on each 200 response: the same constant is echoed from stored state.
6. Repeat step 4 for a cluster whose VPC does NOT collide with the first reserved block (the trajectory behind the resolved issue 20261121T211322Z-...-serviceipv4cidr-to-172-20.md recorded 10.100.0.0/16 there): a correct fix must reproduce BOTH recordings from the VPC's CIDRs, not satisfy one by flipping the constant.
