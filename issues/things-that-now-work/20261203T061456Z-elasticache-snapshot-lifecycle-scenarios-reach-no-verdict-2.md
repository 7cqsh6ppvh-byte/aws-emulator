Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: elasticache.e2e-cluster-snapshot-restore-data-persists elasticache.snapshot-of-a-single-node-cluster-copies-and-deletes
Issue-Shape-Id: com.amazonaws.elasticache#AmazonElastiCacheV9
Issue-Key: elasticache.e2e-cluster-snapshot-restore-data-persists|_poll_until#22|Timeout|time.sleep(interval_s)
Issue-Key: elasticache.snapshot-of-a-single-node-cluster-copies-and-deletes|_poll#31|Timeout|return last
Issue-Commit: de695604456ea39f6c25ba2d99943fb92a84ad7b

# ElastiCache snapshot lifecycle scenarios reach no verdict (2 causes): the snapshot/restore round trip and the CopySnapshot/DeleteSnapshot round trip are both cut at the 60 s replay ceiling with nothing graded

> _Note: this issue was identified against the code base at commit `de695604456ea39f6c25ba2d99943fb92a84ad7b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateSnapshot

## Description
Two net-new root causes for ONE service (elasticache), grounded in the two failing elasticache checks of this replay that the report marks neither ALREADY FILED nor OWNED. A fixer must close and re-replay BOTH. Both are manual-snapshot (SnapshotSource 'manual') flows over a single-node Redis cluster that make no gradable progress inside a client's budget: each is killed by the harness's 60 s ceiling with no assertion reached, so every claim about the snapshot's own lifecycle is unobservable.

No open issue carries either check id: 20261202T174200Z-elasticache-transient-lifecycle-windows-are-still-unobservable-7.md lists seven cluster/group/user-group/serverless status windows (all seven of its checks pass in this run) and names neither of these checks, and 20261202T174200Z-elasticache-state-gate-fidelity-4-net-new-causes.md covers DeleteReplicationGroup-vs-member-snapshot gating, not the snapshot record's own creating -> available -> gone progression. Neither covers this.

Cause 1 of 2: the create -> write -> snapshot -> delete -> restore round trip never completes, so neither 'the manual snapshot becomes available' nor 'a cluster created with SnapshotName comes up serving the snapshot's keyspace' is ever observed. Failing check id: elasticache.e2e-cluster-snapshot-restore-data-persists.
  AWS: Smithy (services/service-com-amazonaws-elasticache-amazonelasticachev9/smithy-model/com-amazonaws-elasticache-amazonelasticachev9.json) models CreateSnapshot(CacheClusterId, SnapshotName required, Tags) -> CreateSnapshotResult$Snapshot with errors CacheClusterNotFoundFault (awsQueryError CacheClusterNotFound, 404), InvalidCacheClusterStateFault (InvalidCacheClusterState, 400), SnapshotAlreadyExistsFault (400), SnapshotFeatureNotSupportedFault (400), SnapshotQuotaExceededFault (400); DescribeSnapshots(SnapshotName, ReplicationGroupId, CacheClusterId, SnapshotSource, Marker, MaxRecords, ShowNodeGroupConfig) -> {Snapshots, Marker} with SnapshotNotFoundFault (404); CreateCacheCluster carries SnapshotName (and SnapshotArns) as the restore source and binds CacheClusterAlreadyExistsFault (CacheClusterAlreadyExists, 400), CacheSubnetGroupNotFoundFault (400), InvalidParameterValueException (InvalidParameterValue, 400); DeleteCacheCluster binds CacheClusterNotFoundFault (CacheClusterNotFound, 404). Smithy documents Snapshot$SnapshotStatus as 'Valid values: creating | available | restoring | copying | deleting'. For the progression itself this is recorded behavior only: a manual CreateSnapshot of an available single-node redis cluster is accepted and the snapshot is first readable as 'creating', then settles 'available' and stays readable under DescribeSnapshots(SnapshotName=<name>); a CreateCacheCluster(SnapshotName=<name>) then reaches CacheClusterStatus 'available' and its node endpoint serves the snapshotted keyspace, so a key SET before the snapshot is returned verbatim by GET after the restore (RESP bulk-string reply '$<value>'). Nothing in this cause is a refusal: every call in the flow is expected to succeed.
  Emulator: the replay output for this check is exactly `Error: Check timed out after 60.0s` — no frame, no assertion text, no HTTP status and no error code, because nothing was graded. The flow's unbounded waits are the cluster-available poll (interval 20 s, bound 900 s), the snapshot-available poll (interval 20 s, bound 900 s), the source-cluster-gone poll and the restored-cluster-available poll (same shape). Hypothesis: because this emulator settles cluster status before a client's first read (see the lifecycle-window issue above), the cluster legs cannot be what blocks; the first poll that can spin is the DescribeSnapshots wait for SnapshotStatus == 'available', i.e. the snapshot record never leaves 'creating' (or is not readable by SnapshotName at all), and the restore leg behind it is consequently never exercised.
  Why: a client that backs a cache up and restores it — the documented disaster-recovery and clone path, and what every SDK waiter on a snapshot does — gets no answer at all: a poll for the snapshot to become available hangs, so the client can neither decide that the backup is usable nor proceed to CreateCacheCluster(SnapshotName=...). Worse, because nothing is gradable, a restore that silently comes up EMPTY is indistinguishable from one that preserved the data set.
  Fix: the CreateSnapshot handler and the snapshot state it writes in the elasticache crate (the snapshot record's status progression and its DescribeSnapshots read path), plus the restore branch of the CreateCacheCluster handler that must seed the new cluster's keyspace from the named snapshot, and the data plane that then serves it. Every status a client polls must converge inside a client-realistic wait.
  Traces: elasticache.e2e-cluster-snapshot-restore-data-persists.

Cause 2 of 2: the pure control-plane snapshot copy/delete round trip never completes, so CopySnapshot's independence from its source and the snapshot delete contract are unobservable. Failing check id: elasticache.snapshot-of-a-single-node-cluster-copies-and-deletes.
  AWS: Smithy models CopySnapshot(SourceSnapshotName required, TargetSnapshotName required, TargetBucket, KmsKeyId, Tags) -> CopySnapshotResult$Snapshot with errors SnapshotNotFoundFault (404), SnapshotAlreadyExistsFault (400), InvalidSnapshotStateFault (awsQueryError InvalidSnapshotState, 400), SnapshotQuotaExceededFault (400), InvalidParameterValueException (InvalidParameterValue, 400); DeleteSnapshot(SnapshotName required) -> DeleteSnapshotResult$Snapshot with SnapshotNotFoundFault (404) and InvalidSnapshotStateFault (400); Snapshot carries SnapshotName, CacheClusterId ('the user-supplied identifier of the source cluster'), SnapshotStatus, SnapshotSource, NumCacheNodes and NodeSnapshots (NodeSnapshot: CacheClusterId, NodeGroupId, CacheNodeId, CacheSize, CacheNodeCreateTime, SnapshotCreateTime). Recorded behavior for the progression: a manual snapshot of a single-node cluster settles SnapshotStatus 'available' with CacheClusterId equal to the source cluster id and exactly ONE NodeSnapshot; CopySnapshot answers the new snapshot in 'creating'/'copying' (occasionally already 'available'), it then settles 'available' carrying the ORIGINAL source cluster id and one NodeSnapshot of its own; both snapshots are readable at the same time; DeleteSnapshot of the source removes it (DescribeSnapshots(SnapshotName=<source>) thereafter answers 404 SnapshotNotFoundFault) while the copy remains 'available', proving the copy is independent of its source; deleting the copy then removes it too, and DeleteCacheCluster removes the cluster, after which the id answers 404 CacheClusterNotFound. Again no refusal is expected anywhere in this flow.
  Emulator: the replay output is exactly `Error: Check timed out after 60.0s`, with no frame and no assertion. The waits in this body are, in order: cluster available (interval 15 s), snapshot available (interval 15 s), copy available (interval 15 s), source snapshot gone (interval 15 s), copy gone (interval 15 s), cluster gone (interval 15 s) — each probes BEFORE it sleeps, so if every state settled promptly the whole body would finish in a few seconds. Hypothesis: one of the snapshot polls never converges — the snapshot never reports 'available', the copy stays in 'creating'/'copying', or a deleted snapshot keeps resolving under DescribeSnapshots — and the ceiling is reached with the copy/delete assertions unreached.
  Why: a client that keeps a retained copy of a backup before expiring the original cannot verify any part of that workflow here: it cannot tell when a snapshot is restorable, cannot tell when a copy finished, and cannot tell whether deleting the source destroyed the copy as well. A teardown loop that polls a deleted snapshot out of existence hangs forever.
  Fix: the CopySnapshot, DeleteSnapshot and DescribeSnapshots handlers and the snapshot state they share in the elasticache crate — the copy must be a record independent of its source that settles 'available' while carrying the source cluster's id and its own single NodeSnapshot, and a deleted snapshot must stop resolving so a status poll terminates.
  Traces: elasticache.snapshot-of-a-single-node-cluster-copies-and-deletes.

Shared mechanism (not a third cause): both causes block on the same thing a client cannot work around — the snapshot record's own status progression (creating -> available, copying -> available, and deleting -> gone) is never observed to converge, so no snapshot-based workflow reaches a verdict. Per-run values in these flows (cluster ids, snapshot names, subnet and security-group ids, hosts, ports, timestamps) are not part of the requirement; the status progression, the terminal statuses, the NodeSnapshots cardinality, the CacheClusterId attribution of a copy and the 404 SnapshotNotFoundFault after a delete are.

## Evidence
Behavioral suite replay against the booted emulator (simparity-behavioral-aws-v1): total 173/198 passed (87.4%); mismatched 20, errored 5, skipped 0, unloadable 0. Per-service line: 'elasticache 154/165 (93%) 11 failed'. Of those 11, nine are marked OWNED by an open issue and were skipped; the two below carry no OWNED-by and no ALREADY-FILED marker, so no filed issue carries their replay key.

1) Verbatim from the report:

  #### [mismatch] elasticache.e2e-cluster-snapshot-restore-data-persists
  Error: Check timed out after 60.0s

What the check does, in order (from the replayed source): CreateCacheSubnetGroup over the run's subnets; CreateSecurityGroup + AuthorizeSecurityGroupIngress admitting tcp 6379 from the in-VPC probe's group; CreateCacheCluster(CacheClusterId=<src>, Engine='redis', CacheNodeType='cache.t3.micro', NumCacheNodes=1, CacheSubnetGroupName=<sng>, SecurityGroupIds=[<sg>]); poll DescribeCacheClusters(ShowCacheNodeInfo=True) for CacheClusterStatus 'available' (interval 20 s, bound 900 s); over RESP from inside the VPC, SET <key> <value> expecting '+OK'; CreateSnapshot(CacheClusterId=<src>, SnapshotName=<snap>); poll DescribeSnapshots(SnapshotName=<snap>) for SnapshotStatus 'available' (interval 20 s, bound 900 s); DeleteCacheCluster(<src>) and poll until the id stops resolving (CacheClusterNotFound/CacheClusterNotFoundFault); CreateCacheCluster(CacheClusterId=<rst>, Engine='redis', NumCacheNodes=1, SnapshotName=<snap>, ...); poll it to 'available'; GET <key> on the restored node endpoint and require the bulk reply '$<value>'.
Expected (AWS): every step above succeeds and the final GET returns the value written before the snapshot.
Actual (emulator): no observation at all — the check is cut at the 60 s ceiling, so not even 'the snapshot became available' is ever evaluated.

2) Verbatim from the report:

  #### [mismatch] elasticache.snapshot-of-a-single-node-cluster-copies-and-deletes
  Error: Check timed out after 60.0s

What the check does, in order: CreateCacheSubnetGroup over the run's subnets; CreateCacheCluster(CacheClusterId=<id>, Engine='redis', CacheNodeType='cache.t4g.micro', NumCacheNodes=1, SnapshotRetentionLimit=0, CacheSubnetGroupName=<sng>); wait CacheClusterStatus 'available' (interval 15 s, bound 1500 s); CreateSnapshot(CacheClusterId=<id>, SnapshotName=<src>); wait SnapshotStatus 'available' (interval 15 s, bound 900 s) and assert Snapshot.CacheClusterId == <id> and len(NodeSnapshots) == 1; CopySnapshot(SourceSnapshotName=<src>, TargetSnapshotName=<cpy>) and assert the returned SnapshotStatus is one of creating/copying/available; wait <cpy> to 'available' and assert its CacheClusterId is the original <id> with len(NodeSnapshots) == 1; assert both snapshots resolve simultaneously; DeleteSnapshot(<src>) and wait until it no longer resolves (bound 600 s), then assert the copy still resolves with SnapshotStatus 'available'; DeleteSnapshot(<cpy>) and wait it gone; DeleteCacheCluster(<id>) and wait the id gone (bound 1200 s).
Expected (AWS): all of the above holds — notably one NodeSnapshot per single-node snapshot, the copy attributed to the original source cluster, and the copy surviving the deletion of its source.
Actual (emulator): no observation at all — `Check timed out after 60.0s`, so the copy's independence and the delete contract are ungraded.

Each check's own internal budgets (900-1500 s) far exceed the replay's 60 s wall-clock cap, and every poll probes before it sleeps; a flow whose states settle promptly therefore finishes in seconds. Reaching the cap means at least one snapshot status poll never converged. No traceback accompanies either entry because the kill happens outside any assertion.

Model evidence (services/service-com-amazonaws-elasticache-amazonelasticachev9/smithy-model/com-amazonaws-elasticache-amazonelasticachev9.json): CreateSnapshot -> CreateSnapshotResult$Snapshot, errors {CacheClusterNotFoundFault: CacheClusterNotFound/404, InvalidCacheClusterStateFault: InvalidCacheClusterState/400, SnapshotAlreadyExistsFault: 400, SnapshotFeatureNotSupportedFault: 400, SnapshotQuotaExceededFault: 400, InvalidParameterValueException: InvalidParameterValue/400}; CopySnapshot(SourceSnapshotName, TargetSnapshotName required) -> CopySnapshotResult$Snapshot, errors {SnapshotNotFoundFault: 404, SnapshotAlreadyExistsFault: 400, InvalidSnapshotStateFault: InvalidSnapshotState/400, SnapshotQuotaExceededFault: 400}; DeleteSnapshot(SnapshotName required) -> DeleteSnapshotResult$Snapshot, errors {SnapshotNotFoundFault: 404, InvalidSnapshotStateFault: 400}; DescribeSnapshots -> {Snapshots, Marker} paginated on Marker/MaxRecords, errors {SnapshotNotFoundFault: 404, CacheClusterNotFoundFault: 404}; Snapshot$SnapshotStatus documented 'creating | available | restoring | copying | deleting'; Snapshot$CacheClusterId 'the user-supplied identifier of the source cluster'; Snapshot$NodeSnapshots 'a list of the cache nodes in the source cluster'; CreateCacheCluster accepts SnapshotName/SnapshotArns as the restore source.

## Steps to Reproduce
Boot the emulator from this checkout and point a botocore elasticache client (plus ec2 for the network legs) at it.

Cause 1 (elasticache.e2e-cluster-snapshot-restore-data-persists):
1. CreateCacheSubnetGroup(CacheSubnetGroupName=<sng>, SubnetIds=[...]); CreateSecurityGroup in the same VPC and AuthorizeSecurityGroupIngress for tcp 6379 from the in-VPC probe's group.
2. CreateCacheCluster(CacheClusterId=<src>, Engine='redis', CacheNodeType='cache.t3.micro', NumCacheNodes=1, CacheSubnetGroupName=<sng>, SecurityGroupIds=[<sg>]); poll DescribeCacheClusters(CacheClusterId=<src>, ShowCacheNodeInfo=True) to CacheClusterStatus 'available'.
3. From inside the VPC, over RESP to CacheNodes[0].Endpoint: SET <key> <value> -> '+OK'.
4. CreateSnapshot(CacheClusterId=<src>, SnapshotName=<snap>), then poll DescribeSnapshots(SnapshotName=<snap>) for SnapshotStatus 'available', bounding the wait at a client-realistic ceiling (the replay's is 60 s wall clock for the whole check).
   Observed: the flow never reaches a verdict — the check is cut at the cap with nothing graded.
   Expected: the snapshot is readable as 'creating' and then settles 'available'.
5. DeleteCacheCluster(<src>) and poll until the id answers 404 CacheClusterNotFound.
6. CreateCacheCluster(CacheClusterId=<rst>, Engine='redis', NumCacheNodes=1, SnapshotName=<snap>, CacheSubnetGroupName=<sng>, SecurityGroupIds=[<sg>]); poll to 'available'.
7. GET <key> on the restored node endpoint.
   Expected: the RESP bulk reply carries exactly the value written in step 3.

Cause 2 (elasticache.snapshot-of-a-single-node-cluster-copies-and-deletes):
1. CreateCacheSubnetGroup(<sng>); CreateCacheCluster(CacheClusterId=<id>, Engine='redis', CacheNodeType='cache.t4g.micro', NumCacheNodes=1, SnapshotRetentionLimit=0, CacheSubnetGroupName=<sng>); wait CacheClusterStatus 'available'.
2. CreateSnapshot(CacheClusterId=<id>, SnapshotName=<src>); poll DescribeSnapshots(SnapshotName=<src>) to SnapshotStatus 'available'.
   Expected: Snapshot.CacheClusterId == <id> and exactly one NodeSnapshot.
3. CopySnapshot(SourceSnapshotName=<src>, TargetSnapshotName=<cpy>).
   Expected: the returned SnapshotStatus is 'creating', 'copying' or 'available'; polling DescribeSnapshots(SnapshotName=<cpy>) settles it 'available' with CacheClusterId == <id> (the ORIGINAL source cluster) and one NodeSnapshot.
4. Confirm both <src> and <cpy> resolve at the same time.
5. DeleteSnapshot(SnapshotName=<src>) and poll until DescribeSnapshots(SnapshotName=<src>) answers 404 SnapshotNotFoundFault.
   Expected: the poll terminates, and <cpy> still resolves with SnapshotStatus 'available'.
6. DeleteSnapshot(SnapshotName=<cpy>) and poll it gone; DeleteCacheCluster(<id>) and poll until the id answers 404 CacheClusterNotFound.
   Observed today: the check never reaches any of steps 2-6's assertions — `Check timed out after 60.0s`.

Re-replay both checks in trace_ids to confirm: elasticache.e2e-cluster-snapshot-restore-data-persists and elasticache.snapshot-of-a-single-node-cluster-copies-and-deletes.

## Resolution (Cause 2 fixed; Cause 1 declined — the poll cadence of three REQUIRED windows, not a withheld answer)

Cause 2 is fixed and the check now PASSES on re-replay. A snapshot change this service has
already carried out when its call returns — a COPY of a stored snapshot, and the REMOVAL a
`DeleteSnapshot` begins — is now owed its settled state from that call: the call still answers
`creating` / `deleting`, and the very next call reports the record as it then stands, so the
copy and the two delete stages cost a polling client no interval at all. The snapshot being
TAKEN keeps the service's transition span, because its source cluster is `snapshotting` for
exactly that span and that status is what a delete of the cluster (and of the replication
group it belongs to) is refused in; settling the snapshot ahead of its source would hand a
client that polled the snapshot to `available` a cluster that then refuses the delete.

Cause 1 is declined. No call in its flow is refused or unimplemented, and every property it
would assert is already served and pinned by
`tests/all/snapshot_restore_round_trip_convergence_bound.rs`, which drives the same recorded
flow — a key written over RESP at the published endpoint, a snapshot taken, the cluster torn
down until it stops resolving, a cluster created with `SnapshotName` and the key read back —
and bounds every stage at ONE read past its due instant. What remains is the replayed client's
cadence: that check waits on THREE cache-cluster windows (a create, a teardown, a second
create) at `interval_s=20`, and each window is one AWS records and other checks of this suite
assert (see `20261202T174200Z-elasticache-transient-lifecycle-windows-are-still-unobservable-7.md`:
the read after a create must report `creating`, the read after a delete `deleting`). A window a
client's first read must observe costs that client one whole poll interval, so those three
legs cost 60 s whatever this emulator answers, against a 60 s per-check ceiling. The model
states no timing, so no budget is a modelled requirement; the modelled statuses are.
