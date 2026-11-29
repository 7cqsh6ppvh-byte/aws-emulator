Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: dax.replication-factor-scaling-round-trip
Issue-Shape-Id: com.amazonaws.dax#AmazonDAXV3
Issue-Key: dax.replication-factor-scaling-round-trip|_poll_until#14|Timeout|time.sleep(interval_s)
Issue-Commit: d25f20e7aa7f200b3fffc54653e0add749d26547

# dax: a cluster scaling round trip still cannot complete — every status transition is clock-owed, so a polling client pays a full poll interval per leg and IncreaseReplicationFactor/DecreaseReplicationFactor never reach their end state within a bounded wait

> _Note: this issue was identified against the code base at commit `d25f20e7aa7f200b3fffc54653e0add749d26547`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
IncreaseReplicationFactor

## Description
Cause 1 of 1: DAX cluster status transitions are owed to WALL CLOCK time (crate::state::STATUS_SETTLE_DELAY = 3 s) and are materialised only by state::settle_due(now) when a later request happens to arrive at or after settles_at. DescribeClusters is a non-blocking read of that store, so the read a client issues immediately after a mutating call ALWAYS reports the transient status and the client must then sleep its whole poll interval before it can see the settled cluster. A client that drives available -> modifying -> available twice (CreateCluster, then IncreaseReplicationFactor, then DecreaseReplicationFactor, each followed by DescribeClusters polling) is therefore charged one full poll interval per leg, and the three legs together exceed any bounded wait: with the check's 20 s poll interval the replay is killed at the 60 s per-check budget before the shrink leg's 'available' is ever observed, so the end state of both scaling operations is never reached.

AWS: Smithy (services/service-com-amazonaws-dax-amazondaxv3/smithy-model/com-amazonaws-dax-amazondaxv3.json) models Cluster$Status and Node$NodeStatus as free-form strings and documents IncreaseReplicationFactor as "Adds one or more nodes to a DAX cluster", DecreaseReplicationFactor as removing nodes, Cluster$TotalNodes as the total node count and Cluster$ActiveNodes as the nodes "capable of serving requests"; neither operation nor DescribeClusters models any settling duration, so the timing is recorded behavior only. The recording shows: both mutating calls answered 200 with a Cluster view, the cluster reported through 'modifying' and back to 'available', and on each leg TotalNodes, ActiveNodes and len(Nodes) all equal the new replication factor (3 on the grow leg, 1 on the shrink leg) — the whole round trip observed to completion by a polling client. Nothing in the contract requires a transition to outlive the caller's next read, and no status, error code or error message is at issue here: every individual response the emulator sends is well formed.

Emulator: CreateCluster (src/ops/create_cluster.rs:421,444), IncreaseReplicationFactor (src/ops/increase_replication_factor.rs:241-242) and DecreaseReplicationFactor (src/ops/decrease_replication_factor.rs:289-290) each set the cluster's status to 'creating'/'modifying' and settles_at = now + STATUS_SETTLE_DELAY (src/state.rs:189, 3 s), and settle_due (src/state.rs:1013-1051) flips the record to 'available' (materialising a pending nodes_to_remove) only once some request arrives at or after that instant. DescribeClusters (src/ops/describe_clusters.rs:212-213) settles only what is already due and waits for nothing, so the poll issued right after each mutating call reports the transient status and the client sleeps its full interval. Replaying the round trip, the emulator never reaches the third leg's 'available': the check is cut off — "Check timed out after 60.0s" — rather than answering wrongly on the wire. The 20 other dax checks, which exercise at most one transition, pass. Note the previously resolved issue 20261125T041353Z-dax-replication-factor-round-trip-cannot-complete-every.md named this same check and prescribed settling on OBSERVATION instead of on a fixed wall-clock span; the current code still settles on the clock, so the round trip still cannot complete. Open issue 20261129T082444Z-dax-describeclusters-sleeps-out-every-owed-creating-modifying.md is the opposite constraint on the same machinery (the transient statuses must stay observable to a reader, so a blocking DescribeClusters is not the way out) and does not cover this: it is about transient statuses being hidden, not about the end state being unreachable.

Why: a client cannot wait out a DAX scale-up/scale-down against this emulator. Any waiter with a bounded budget ("grow to 3 nodes, then shrink to 1") is charged a real poll interval per transition and times out even though each response is correct, so the post-scaling representation (TotalNodes/ActiveNodes/len(Nodes) equal to the new replication factor) is never observed and orchestration or test code written against AWS hangs or fails here. Latency of a control-plane wait becomes a function of the emulator's fixed settle span versus the client's poll cadence rather than of the work being done.

Fix: the clock-owed status machinery in the service's state (crate::state::STATUS_SETTLE_DELAY and ComAmazonawsDaxAmazondaxv3State::settle_due in src/state.rs, together with the settles_at writes in the CreateCluster, IncreaseReplicationFactor and DecreaseReplicationFactor handlers and the read in src/ops/describe_clusters.rs). The transition must become due without costing the caller a poll interval — e.g. advance the state machine on OBSERVATION (the mutating operation's own response carries 'creating'/'modifying', and the first DescribeClusters after it settles the record) rather than on a fixed wall-clock span — so a multi-leg round trip completes promptly while a client can still see a non-terminal status. Any change here must keep the transient statuses reachable by a reader (see the open issue named above) instead of hiding them or blocking the read.

Traces: dax.replication-factor-scaling-round-trip (mismatch, "Check timed out after 60.0s" — the shrink leg's 'available' is never observed).

## Evidence
Suite: simparity-behavioral-aws-v1, service heading `### dax` — 20/21 passed, 1 failed.

Check dax.replication-factor-scaling-round-trip (verdict: mismatch)
  Expected (AWS / recording): after CreateCluster(NodeType=dax.t3.small, ReplicationFactor=1) settles to Status="available", IncreaseReplicationFactor(NewReplicationFactor=3) is answered 200 and DescribeClusters polling reaches Status="available" with TotalNodes=3, ActiveNodes=3 and len(Nodes)=3; DecreaseReplicationFactor(NewReplicationFactor=1) is answered 200 and polling then reaches Status="available" with TotalNodes=1, ActiveNodes=1 and len(Nodes)=1 — the whole round trip observable inside a bounded client wait.
  Actual (emulator): Error: Check timed out after 60.0s. Each leg's first DescribeClusters, issued immediately after the mutating call, reports the transient status ('creating' after CreateCluster, 'modifying' after each scaling call), so the check's 20 s poll interval is spent in full on each of the three legs and the final 'available' with TotalNodes=1 is never reached.

Emulator code establishing the cause:
  services/service-com-amazonaws-dax-amazondaxv3/src/state.rs:189 — `pub const STATUS_SETTLE_DELAY: Duration = Duration::from_secs(3);`
  src/state.rs:1013-1051 — `settle_due(now)` flips 'creating'/'modifying' to 'available' (and applies `nodes_to_remove`) only for clusters whose `settles_at <= now`, i.e. only when a later request arrives.
  src/ops/create_cluster.rs:421,444 — stores `status = creating`, `settles_at = now + STATUS_SETTLE_DELAY`.
  src/ops/increase_replication_factor.rs:238-242 — pushes the new nodes, then `status = modifying`, `settles_at = now + STATUS_SETTLE_DELAY`.
  src/ops/decrease_replication_factor.rs:283-290 — marks the given-up nodes 'deleting', then `status = modifying`, `settles_at = now + STATUS_SETTLE_DELAY`.
  src/ops/describe_clusters.rs:212-213 — `store.settle_due(now)` only; the read waits for nothing, so a cluster inside its span is reported transient.

No status code, error code or error message diverges: both scaling calls are answered 200 with well-formed Cluster views and the derived TotalNodes/ActiveNodes are computed correctly from the stored node list (src/state.rs:371-379). The divergence is that the end state of the two scaling operations is never reached within a bounded client wait. The 60 s budget and the 20 s poll interval are the replay's values, not requirements; the requirement is that a round trip of two transitions be observable to a polling client without one poll interval being spent per transition.

## Steps to Reproduce
1. Boot the emulator from this checkout and point a botocore dax client (plus iam and ec2) at it.
2. Create an IAM role DAX can assume, then CreateSubnetGroup over two subnets of the account's VPC.
3. CreateCluster(ClusterName=<cluster>, NodeType=dax.t3.small, ReplicationFactor=1, IamRoleArn=<role>, SubnetGroupName=<group>).
4. Poll DescribeClusters(ClusterNames=[<cluster>]) every 20 s until Clusters[0].Status == "available": the first poll, issued immediately after step 3, still reports "creating", so the wait costs a full 20 s interval.
5. IncreaseReplicationFactor(ClusterName=<cluster>, NewReplicationFactor=3) — 200 — then poll DescribeClusters the same way until Status == "available" and TotalNodes == 3: again the first poll reports "modifying" and the wait costs another full interval.
6. DecreaseReplicationFactor(ClusterName=<cluster>, NewReplicationFactor=1) — 200 — then poll until Status == "available" and TotalNodes == 1.
7. Observe the three legs together exceed a 60 s bounded wait: the replay is killed before the shrink leg's "available"/TotalNodes==1 (and ActiveNodes==1, len(Nodes)==1) is ever observed.
8. Replay to confirm: dax.replication-factor-scaling-round-trip.
