Issue-Source: trace-sweep-divergence
Issue-Trace: elasticache-replication-group-explicit-port-read-back-tags-and-not-found
Issue-Step: task#5
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: elasticache-replication-group-explicit-port-read-back-tags-and-not-found
Issue-Shape-Id: com.amazonaws.elasticache#AmazonElastiCacheV9
Issue-Key: elasticache|DescribeReplicationGroups|2xx->2xx|$.DescribeReplicationGroupsResponse.DescribeReplicationGroupsResult.ReplicationGroups.ReplicationGroup.NodeGroups.NodeGroup.NodeGroupMembers.NodeGroupMember.ReadEndpoint.Address
Issue-Key: elasticache|DescribeReplicationGroups|2xx->2xx|$.DescribeReplicationGroupsResponse.DescribeReplicationGroupsResult.ReplicationGroups.ReplicationGroup.NodeGroups.NodeGroup.NodeGroupMembers.NodeGroupMember.ReadEndpoint.Port
Issue-Key: elasticache|DescribeReplicationGroups|2xx->2xx|$.DescribeReplicationGroupsResponse.DescribeReplicationGroupsResult.ReplicationGroups.ReplicationGroup.NodeGroups.NodeGroup.PrimaryEndpoint.Address
Issue-Key: elasticache|DescribeReplicationGroups|2xx->2xx|$.DescribeReplicationGroupsResponse.DescribeReplicationGroupsResult.ReplicationGroups.ReplicationGroup.NodeGroups.NodeGroup.PrimaryEndpoint.Port
Issue-Key: elasticache|DescribeReplicationGroups|2xx->2xx|$.DescribeReplicationGroupsResponse.DescribeReplicationGroupsResult.ReplicationGroups.ReplicationGroup.NodeGroups.NodeGroup.ReaderEndpoint.Address
Issue-Key: elasticache|DescribeReplicationGroups|2xx->2xx|$.DescribeReplicationGroupsResponse.DescribeReplicationGroupsResult.ReplicationGroups.ReplicationGroup.NodeGroups.NodeGroup.ReaderEndpoint.Port
Issue-Key: elasticache|DescribeCacheClusters|2xx->2xx|$.DescribeCacheClustersResponse.DescribeCacheClustersResult.CacheClusters.CacheCluster.CacheNodes.CacheNode.Endpoint.Port
Issue-Commit: 6cecac8f9053d28fd687b228ea6bcc464f7c87ba

# ElastiCache endpoint reads publish an emulator-allocated port instead of the port the cluster was created with

> _Note: this issue was identified against the code base at commit `6cecac8f9053d28fd687b228ea6bcc464f7c87ba`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeReplicationGroups

## Description
THIS BUNDLE CARRIES 2 CAUSES (Cause 1 of 2, Cause 2 of 2). Both must be closed before submitting: they are two different read handlers projecting the same stored endpoint, and each projection is corrected on its own. Both causes answer HTTP 200 on both sides, so no HTTP status, no error code and no error message is involved — the divergence is in the 200 body.

Shared fault: the replication group in this fixture is created with an EXPLICIT Port, and every endpoint the emulator then publishes for it reports an internally allocated backend port instead of the configured one. The port is not echoed from the request/state; it is taken from whatever local port the emulator bound for that cache, so the read-back of a user-supplied setting returns a value the user never asked for.

NOT already filed. Both clusters are reported with stub_path empty and owned_by empty — no open issue carries their replay keys. Named for context: open issue 20261130T013826Z-elasticache-cluster-mode-replication-group-is-one-backend.md covers a cluster-mode group whose N shard members are all published at ONE host (shard identity collapsed onto a single backend); that is a different fault from the port read-back here, and the replay does not bind these clusters to it.

Cause 1 of 2 — DescribeReplicationGroups reports the wrong Port on all three endpoints of the node group (PrimaryEndpoint, ReaderEndpoint and the member ReadEndpoint), and publishes a non-resolvable self-named Address. Fixture elasticache-replication-group-explicit-port-read-back-tags-and-not-found, step task#5.
AWS: Smithy (services/service-com-amazonaws-elasticache-amazonelasticachev9/smithy-model/com-amazonaws-elasticache-amazonelasticachev9.json) CreateReplicationGroupMessage$Port doc: 'The port number on which each member of the replication group accepts connections.' DescribeReplicationGroups -> output ReplicationGroupMessage{Marker, ReplicationGroups}; errors ReplicationGroupNotFoundFault (404, awsQueryError ReplicationGroupNotFoundFault), InvalidParameterCombinationException (400, InvalidParameterCombination), InvalidParameterValueException (400, InvalidParameterValue) — none reached, both sides 200. Endpoint{Address 'The DNS hostname of the cache node', Port 'The port number that the cache engine is listening on'}; the shape doc adds 'Represents the information required for client programs to connect to a cache node. This value is read-only.' The requirement, stated generally: every Endpoint published for the group — NodeGroup.PrimaryEndpoint, NodeGroup.ReaderEndpoint and each NodeGroupMember.ReadEndpoint — must carry the Port the group was created with (the value of the create request's Port member, or the engine default when it was omitted), identically on all three, and an Address that is a resolvable DNS name for that endpoint. The recording's value 6379 is simply the port that request asked for; the concrete hostname in the recording is a per-environment generated name and is NOT the requirement.
Emulator: all three endpoints report Port '36071' where the request configured 6379 — a per-run internally allocated backend port (the number itself varies per run; what matters is that it is not the configured port and is not even stable across the estate). The same cluster's Addresses are reported host_not_own: the emulator publishes names under its own non-resolvable local domain ('master.<group-id>.us-west-2.cache.localhost', 'replica.<group-id>.us-west-2.cache.localhost', '<node-id>-0001.<group-id>.us-west-2.cache.localhost') where AWS publishes a resolvable endpoint hostname for the primary, a '-ro' suffixed one for the reader and a per-node one for each member.
Why: the endpoint block is the only thing a client needs to connect, and the port is the one part of it the client itself chose. A client that creates the group with Port 6379, reads the group back and connects to PrimaryEndpoint.Address:Port is sent to a port it never configured; an infrastructure tool that diffs desired state against the read-back sees permanent drift on Port and may try to 'correct' it forever.
Fix: the endpoint projection in the DescribeReplicationGroups read path (and the stored replication-group/node-group state it reads): the published Port must come from the group's configured port rather than from the locally bound backend port, and the published Address must be a name the emulator actually resolves for that endpoint.
Traces: elasticache-replication-group-explicit-port-read-back-tags-and-not-found#task#5.

Cause 2 of 2 — DescribeCacheClusters reports the same wrong Port on the cache node's Endpoint. Fixture elasticache-replication-group-explicit-port-read-back-tags-and-not-found, step task#6.
AWS: Smithy DescribeCacheClusters -> input {CacheClusterId, MaxRecords, Marker, ShowCacheNodeInfo, ShowCacheClustersNotInReplicationGroups}, output CacheClusterMessage{Marker, CacheClusters}; errors CacheClusterNotFoundFault (404, awsQueryError CacheClusterNotFound), InvalidParameterCombinationException (400), InvalidParameterValueException (400) — none reached, both sides 200. With ShowCacheNodeInfo the response carries CacheNodes, and each CacheNode.Endpoint uses the same Endpoint shape, so each node's Endpoint.Port must be the port the cluster (here: the replication group that owns the node) was created with — the same value DescribeReplicationGroups reports.
Emulator: CacheNodes.CacheNode.Endpoint.Port is '36071' where the configured port is 6379, i.e. the per-node read repeats the backend port of Cause 1 rather than the configured one.
Why: a client that enumerates nodes to build a per-node connection list (or to verify that every node listens on the configured port) gets the emulator's internal port on every node, so the per-node connection targets it derives are wrong and a consistency check between the group read and the cluster read cannot detect anything.
Fix: the CacheNode endpoint projection in the DescribeCacheClusters read path, sourced from the cluster's configured port in state, the same correction as Cause 1 applied to the per-node read.
Traces: elasticache-replication-group-explicit-port-read-back-tags-and-not-found#task#6.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout: emulator_up true (detail '/__admin/health answered 200 and the :40849 data listener accepts'), bootstrap_signal false, 35 fixtures replayed, 333 steps total, 301 passed, 31 mismatched, 1 errored, 0 blocked, 16 divergence clusters, score_pct 90.4. Both clusters below carry service 'elasticache', verdict 'mismatch', expected_status 200 / actual_status 200, stub_path '' and owned_by [].

Cause 1 — fixture elasticache-replication-group-explicit-port-read-back-tags-and-not-found, step task#5, operation DescribeReplicationGroups, affected_count 1:
- $...ReplicationGroups.ReplicationGroup.NodeGroups.NodeGroup.PrimaryEndpoint.Port: value_mismatch (expected '6379', got '36071')
- $...NodeGroups.NodeGroup.ReaderEndpoint.Port: value_mismatch (expected '6379', got '36071')
- $...NodeGroups.NodeGroup.NodeGroupMembers.NodeGroupMember.ReadEndpoint.Port: value_mismatch (expected '6379', got '36071')
- $...NodeGroups.NodeGroup.PrimaryEndpoint.Address: host_not_own (expected the group's AWS primary endpoint hostname, got 'master.<group-id>.us-west-2.cache.localhost')
- $...NodeGroups.NodeGroup.ReaderEndpoint.Address: host_not_own (expected the '-ro' reader hostname, got 'replica.<group-id>.us-west-2.cache.localhost')
- $...NodeGroupMembers.NodeGroupMember.ReadEndpoint.Address: host_not_own (expected the per-node hostname, got '<node-id>-0001.<group-id>.us-west-2.cache.localhost')
6379 is the port the fixture's create request configured, so it is a read-back of the request; 36071 is a per-run emulator-allocated port. The hostnames are per-environment generated names — quoted only to show the emulator announces a local, non-resolvable domain, not as a literal requirement.

Cause 2 — same fixture, step task#6, operation DescribeCacheClusters, affected_count 1:
- $.DescribeCacheClustersResponse.DescribeCacheClustersResult.CacheClusters.CacheCluster.CacheNodes.CacheNode.Endpoint.Port: value_mismatch (expected '6379', got '36071')

Model evidence (smithy_query, model_path services/service-com-amazonaws-elasticache-amazonelasticachev9/smithy-model/com-amazonaws-elasticache-amazonelasticachev9.json): CreateReplicationGroupMessage$Port — 'The port number on which each member of the replication group accepts connections.'; Endpoint{Address: 'The DNS hostname of the cache node.', Port: 'The port number that the cache engine is listening on.'}, shape doc 'Represents the information required for client programs to connect to a cache node. This value is read-only.'; DescribeReplicationGroups errors ReplicationGroupNotFoundFault (404, ReplicationGroupNotFoundFault), InvalidParameterCombinationException (400, InvalidParameterCombination), InvalidParameterValueException (400, InvalidParameterValue); DescribeCacheClusters errors CacheClusterNotFoundFault (404, CacheClusterNotFound), InvalidParameterCombinationException (400), InvalidParameterValueException (400). No modelled error is reached — both steps answer 200 on both sides, so the defect is the projected endpoint data.

## Steps to Reproduce
1. git clone the project repository and build/boot the emulator from that checkout.
2. Replay the wire corpus (trace set simparity-wire-aws-v1) against it.
3. Cause 1: replay fixture elasticache-replication-group-explicit-port-read-back-tags-and-not-found through step task#5 — the fixture creates a replication group passing an explicit Port (6379), then calls DescribeReplicationGroups. Inspect the 200 body: NodeGroup.PrimaryEndpoint.Port, NodeGroup.ReaderEndpoint.Port and NodeGroupMembers.NodeGroupMember.ReadEndpoint.Port all report the emulator's allocated backend port (36071 in this run) instead of the configured 6379, and the three Addresses are names under the emulator's own '.cache.localhost' domain.
4. Cause 2: continue the same fixture to step task#6 (DescribeCacheClusters with node info for the group's cluster) and inspect CacheClusters.CacheCluster.CacheNodes.CacheNode.Endpoint.Port — same allocated port instead of the configured 6379.
5. Re-run the fixture: the configured port is stable at 6379 while the port the emulator publishes is a per-run allocation, which shows the published value is the local binding rather than the cluster's configured port.
6. Both steps answer HTTP 200 in the recording and in the emulator; the divergence is entirely in the endpoint block of the body.
