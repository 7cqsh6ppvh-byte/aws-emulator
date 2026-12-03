Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: dax.delete-cluster-while-creating-rejected dax.reboot-node-state-transition
Issue-Shape-Id: com.amazonaws.dax#AmazonDAXV3
Issue-Key: dax.delete-cluster-while-creating-rejected|run#9|AssertionError|assert creating["Status"] == "creating", (
Issue-Key: dax.reboot-node-state-transition|_poll_until#14|Timeout|return last
Issue-Commit: 2d2e97df38ba8f2aabf0b44a6c2cde185405d77d

# dax: DescribeClusters sleeps out every owed creating/modifying transition, so no transient cluster or node status is ever observable

> _Note: this issue was identified against the code base at commit `2d2e97df38ba8f2aabf0b44a6c2cde185405d77d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeClusters

## Description
Cause 1 of 1: DescribeClusters is implemented as a BLOCKING read that waits out whatever part of a cluster's move into service is still owed, then re-settles the store before reporting. The consequence is that the non-terminal statuses this service models (`Cluster$Status` = `creating`/`modifying`, `Node$NodeStatus` = `creating`/`rebooting`) can never be read back by a client: every DescribeClusters answers `available`.

AWS: DescribeClusters is an ordinary, non-blocking control-plane read — it returns each cluster's status AS IT STANDS at the moment of the call, and a client discovers a transition by polling it. The model and docs pin the transient statuses that must therefore be observable: `CreateCluster` "Creates a DAX cluster" and returns the cluster before it serves (DAX node provisioning takes minutes, so the first read after CreateCluster reports `creating`); `RebootNode` — "The reboot action takes place as soon as possible. During the reboot, the node status is set to REBOOTING" (Smithy: operation doc for `com.amazonaws.dax#RebootNode`); `Node$NodeStatus` — "The current status of the node. For example: available"; `Cluster$Status` and `Node$NodeStatus` are free-form strings, so the service's own vocabulary (`creating`, `modifying`, `available`, `deleting`, `rebooting`) is what a client matches on. Smithy also models `InvalidClusterStateFault` (HTTP 400, awsQueryError code `InvalidClusterState`) on `DeleteCluster`, `RebootNode`, `UpdateCluster`, `IncreaseReplicationFactor` and `DecreaseReplicationFactor` — "The requested DAX cluster is not in the available state" — a refusal that only exists because a cluster is reachable by a client while it is NOT available. DescribeClusters models no behaviour that makes it wait for anything; its only documented special case is the opposite kind of statement ("If the cluster is in the DELETING state, only cluster level information will be displayed"), i.e. it reports a transient state rather than hiding it.

Emulator: the handler computes how much of the transition is still owed and then sleeps for it before reading. `services/service-com-amazonaws-dax-amazondaxv3/src/ops/describe_clusters.rs` lines 208-223: `let owed = { … store.in_service_owed(&requested, now) }; if let Some(left) = owed { ::tokio::time::sleep(left.min(STATUS_SETTLE_DELAY)).await; now = SystemTime::now(); } … store.settle_due(now);`. `in_service_owed` (`src/state.rs` ~1024) selects exactly the clusters whose status is `creating` or `modifying` and returns their remaining settle span, and `STATUS_SETTLE_DELAY` is 3s (`src/state.rs` ~189), so a read issued at any point inside the transition parks until the transition falls due and then reports the SETTLED cluster. The writers are correct — CreateCluster stores `status = creating` with `settles_at = now + STATUS_SETTLE_DELAY` (`src/ops/create_cluster.rs` 421/444) and RebootNode stores node `rebooting` + cluster `modifying` (`src/ops/reboot_node.rs` 189-191) — the only reader a client has is the one that refuses to show those states.

Two failing checks fall out of this single cause:
(a) `dax.delete-cluster-while-creating-rejected`: CreateCluster is followed immediately by DescribeClusters, which blocks ~3s and answers `Status='available'`. The check fails at its first assertion ("cluster left the 'creating' state before the delete-while-creating probe could run (observed status='available')"), so the state-gated refusal is never exercised at all. Note the refusal logic itself is already right in the emulator (`src/ops/delete_cluster.rs` 168-173 raises `InvalidClusterStateFault` with "Node <node-id> is not in a valid state to be deleted.", whose only variable part is the blocking node's id from state — matching AWS's wording for the node-blocked delete); it is unreachable because the preceding read hides `creating`.
(b) `dax.reboot-node-state-transition`: after RebootNode the check polls DescribeClusters every 3s for a cluster status != `available` or a node status != `available`. Every poll blocks out the remaining `modifying` span and answers `available`/`available`, so the predicate is never satisfied and the check runs until the harness kills it ("Check timed out after 60.0s").

Why: a client cannot observe the DAX state machine at all. Waiters written against AWS ("poll DescribeClusters until Status == available") are indistinguishable from waiters against a cluster that was never provisioning, so code that depends on seeing a cluster leave `available` after RebootNode, or on a cluster being `creating`, hangs or silently skips its logic; and every state-gated refusal AWS models (`InvalidClusterStateFault` on DeleteCluster/RebootNode/UpdateCluster/Increase- and DecreaseReplicationFactor) becomes unreachable through this emulator, so a client's error handling for "not in the available state" is never exercised and an overly permissive emulator accepts calls AWS refuses. The sleep also makes DescribeClusters latency depend on unrelated clusters' pending transitions.

Fix: `DescribeClusters`'s handler (`src/ops/describe_clusters.rs`) must be a non-blocking read — settle whatever the clock has ALREADY made due as of `now` and report the records as they then stand; drop the `in_service_owed`/`tokio::time::sleep` wait entirely (and, with it, `in_service_owed` in `src/state.rs` if it has no other reader). The transient window must additionally be wide enough to be observable by a client polling the way AWS clients poll, so the settle schedule in `src/state.rs` (`STATUS_SETTLE_DELAY`, and the per-node reboot/settle bookkeeping `RebootNode` writes) belongs in the same change: a transition that expires faster than one poll interval is observationally identical to no transition.

Traces: dax.delete-cluster-while-creating-rejected (mismatch at the `creating` assertion), dax.reboot-node-state-transition (timeout waiting for the node to leave `available`). Not covered by the open issue 20261125T140004Z-dax-clusternotfoundfault-message-is-a-fixed-cluster-not.md, which is about ClusterNotFoundFault wording only.

## Evidence
Check dax.delete-cluster-while-creating-rejected:
  Expected (AWS): the DescribeClusters issued immediately after CreateCluster reports Status='creating'; DeleteCluster on it is then refused 400 InvalidClusterStateFault with message "Node <cluster-name>-a is not in a valid state to be deleted." (fixed text "Node " / " is not in a valid state to be deleted."; the variable part is the blocking node's id, which for ReplicationFactor=1 is "<cluster>-a"), the cluster keeps provisioning and settles at 'available', and the same DeleteCluster then succeeds.
  Actual (emulator): AssertionError: cluster left the 'creating' state before the delete-while-creating probe could run (observed status='available'). The first DescribeClusters blocked for the remaining settle span and reported the settled cluster, so 'creating' was never visible and the InvalidClusterStateFault branch was never reached.

Check dax.reboot-node-state-transition:
  Expected (AWS): after RebootNode(ClusterName, NodeId) an independent DescribeClusters read observes the node out of 'available' ("During the reboot, the node status is set to REBOOTING") and/or the cluster out of 'available', then both settle back to 'available' with NodeCreateTime not going backwards.
  Actual (emulator): Check timed out after 60.0s. Every DescribeClusters poll (3 s interval) slept out the remaining 'modifying' span and answered cluster='available', node='available', so the predicate "left 'available'" was never satisfied.

Emulator code establishing the cause:
  src/ops/describe_clusters.rs:212-220 — `let owed = { … store.in_service_owed(&requested, now) }; if let Some(left) = owed { tokio::time::sleep(left.min(STATUS_SETTLE_DELAY)).await; now = SystemTime::now(); }` then `store.settle_due(now)` at 223.
  src/state.rs:1024-1034 — `in_service_owed` filters exactly `status == CLUSTER_CREATING || status == CLUSTER_MODIFYING` and returns the remaining span.
  src/state.rs:189 — `pub const STATUS_SETTLE_DELAY: Duration = Duration::from_secs(3);`
  src/ops/create_cluster.rs:421,444 — stores `status = creating`, `settles_at = now + STATUS_SETTLE_DELAY`.
  src/ops/reboot_node.rs:189-191 — stores node `rebooting`, cluster `modifying`, `settles_at = now + STATUS_SETTLE_DELAY`.
  src/ops/delete_cluster.rs:168-173 — correct state refusal, unreachable behind the blocking read.

## Steps to Reproduce
1. Create an IAM role DAX can assume, a VPC with two subnets and a DAX subnet group.
2. Call CreateCluster(ClusterName=<name>, NodeType=dax.t3.small, ReplicationFactor=1, IamRoleArn=<role>, SubnetGroupName=<group>). Observe the response reports Status='creating'.
3. Immediately call DescribeClusters(ClusterNames=[<name>]). Observe the call takes ~3 s and reports Status='available' — the 'creating' status reported by step 2 is never readable. On AWS this read returns promptly with Status='creating'.
4. Because of step 3, DeleteCluster(ClusterName=<name>) is accepted instead of being refused 400 InvalidClusterStateFault "Node <name>-a is not in a valid state to be deleted." (check dax.delete-cluster-while-creating-rejected).
5. Wait for the cluster to be 'available', take NodeId from DescribeClusters, then call RebootNode(ClusterName=<name>, NodeId=<node>).
6. Poll DescribeClusters(ClusterNames=[<name>]) every 3 s looking for cluster Status != 'available' or that node's NodeStatus != 'available'. Every poll answers 'available'/'available' and the condition is never observed (check dax.reboot-node-state-transition hangs until its 60 s budget expires). On AWS the node reports 'rebooting' before settling back.
