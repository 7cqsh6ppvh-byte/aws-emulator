Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: elasticache.e2e-cluster-snapshot-restore-data-persists elasticache.e2e-user-group-access-revocation-flow
Issue-Shape-Id: com.amazonaws.elasticache#AmazonElastiCacheV9
Issue-Key: elasticache.e2e-cluster-snapshot-restore-data-persists|_poll_until#22|Timeout|time.sleep(interval_s)
Issue-Key: elasticache.e2e-user-group-access-revocation-flow|_poll_until#28|Timeout|return last
Issue-Commit: 1d325755acd9d8bf489e265f2dcfc84ab07a574a

# ElastiCache: 2 net-new causes — the snapshot/restore round trip and the user-group revocation flow both reach no verdict, their lifecycles never settling inside the replay cap

> _Note: this issue was identified against the code base at commit `1d325755acd9d8bf489e265f2dcfc84ab07a574a`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateCacheCluster

## Description
Two net-new root causes, grounded in the only two failing elasticache checks of this run that the replay report marks neither ALREADY FILED nor OWNED (no open issue carries either check's replay key). Both are elasticache state-machine/data-plane lifecycles that produce no gradable observation at all: each is killed at the harness ceiling with `Error: Check timed out after 60.0s`, no assertion reached and no traceback. The open 20261119T112538Z-elasticache-3-net-new-causes-the-served-cache.md (missing engine command families, DeleteCacheCluster creating-state refusal) and 20261207T053413Z-elasticache-2-net-new-causes-a-replication-group.md (endpoint published on an unserved host, transit-encryption/SG enforcement) touch neighbouring ground but carry neither replay key and so cover neither cause here; this filing is grounded in the two check ids above and must be closed against them.

Cause 1 of 2: the create -> write -> snapshot -> delete -> restore round trip of a single-node redis cache cluster never settles, so neither the snapshot lifecycle nor the restored cluster's data is ever observable. Failing check id: elasticache.e2e-cluster-snapshot-restore-data-persists.
AWS: elasticache:CreateCacheCluster (Smithy: CreateCacheClusterMessage, required CacheClusterId; output CacheCluster) accepts the cluster and returns it in a transient state; DescribeCacheClusters must advance CacheClusterStatus from 'creating' to 'available' and publish, with ShowCacheNodeInfo=true, a CacheNodes[].Endpoint {Address, Port} that actually serves RESP inside the VPC. elasticache:CreateSnapshot (Smithy: CreateSnapshotMessage, required SnapshotName, optional CacheClusterId; output Snapshot; modeled refusals CacheClusterNotFoundFault/CacheClusterNotFound 404, InvalidCacheClusterStateFault/InvalidCacheClusterState 400, SnapshotAlreadyExistsFault 400) accepts the snapshot and DescribeSnapshots must advance SnapshotStatus from 'creating' to 'available'. DeleteCacheCluster must take the cluster through 'deleting' to gone, after which DescribeCacheClusters refuses with CacheClusterNotFound (404). CreateCacheCluster with SnapshotName must then restore a new cluster whose keyspace contains the data written before the snapshot. The happy path of every one of these calls is a 200, so there is no diverging HTTP status, error code or error message to quote for this cause — the divergence is that no terminal state, and hence no verdict, is ever produced. Snapshot content preservation across delete+restore is recorded behavior only (the recording writes one key over RESP2 with SET and reads it back with GET on the restored cluster, expecting the identical value).
Emulator: the check's entire replay output is `Error: Check timed out after 60.0s`. Nothing in create -> available -> SET -> CreateSnapshot -> snapshot available -> DeleteCacheCluster -> gone -> restore -> available -> GET advances far enough to assert, within a window in which the check's own per-poll budgets (900 s, 20 s interval) make only a few polls. The check is not impatient: its own deadlines are an order of magnitude larger than the cap it was cut at.
Why: a client that snapshots a cache and restores it blocks on DescribeCacheClusters reporting 'available' and on DescribeSnapshots reporting 'available' before it can proceed. Against this emulator both waits hang, so backup/restore is unusable: the client can never learn that its snapshot completed, never observe the source cluster disappear, and never read its data back from the restored cluster.
Fix: the ElastiCache cache-cluster lifecycle state machine (creating -> available, deleting -> gone) and the snapshot lifecycle state machine (creating -> available) in the cache-cluster/snapshot state component, plus the restore path of CreateCacheCluster(SnapshotName=...) which must seed the new cluster's served keyspace from the named snapshot. Each settle must terminate deterministically and well inside a client's wait while remaining readable in its intermediate state.
Traces: elasticache.e2e-cluster-snapshot-restore-data-persists.

Cause 2 of 2: the user-group access-revocation flow over a transit-encryption-enabled replication group never settles, so the engine-side effect of attaching, removing from and restoring to a user group is never observable. Failing check id: elasticache.e2e-user-group-access-revocation-flow.
AWS: elasticache:CreateUser / CreateUserGroup create the RBAC principals; CreateReplicationGroup (Smithy: CreateReplicationGroupMessage, required ReplicationGroupId and ReplicationGroupDescription, TransitEncryptionEnabled, UserGroupIds @length min 1; output ReplicationGroup; modeled refusals include InvalidUserGroupStateFault/InvalidUserGroupState 400 and UserGroupNotFoundFault/UserGroupNotFound 404) accepts the group, and DescribeReplicationGroups must advance Status from 'creating' to 'available' and publish NodeGroups[].PrimaryEndpoint {Address, Port}. ModifyReplicationGroup(UserGroupIdsToAdd=[...], ApplyImmediately=true) must make the group appear in DescribeReplicationGroups' UserGroupIds with Status back to 'available'. ModifyUserGroup (Smithy: ModifyUserGroupMessage, required UserGroupId, UserIdsToAdd/UserIdsToRemove @length min 1; output UserGroup with Status and UserIds; modeled refusals DefaultUserRequired 400, InvalidUserGroupStateFault 400, UserGroupNotFoundFault 404, UserNotFoundFault 404) must take the group through 'modifying' back to 'active' with the membership changed, and the running engine must then honour it: a user removed from the group has its AUTH refused, and the identical AUTH succeeds again once the user is added back. Every call in this flow is a 200 happy path, so this cause has no diverging HTTP status, error code or error message; the AUTH refusal the engine must return on the data plane is recorded behavior only (a RESP error reply to AUTH <user> <password>).
Emulator: the check's entire replay output is `Error: Check timed out after 60.0s` — killed at the harness ceiling with no assertion reached and no traceback, so not one of the replication-group settle, the user-group attach, the membership removal, the engine-side AUTH refusal or the restore was graded. The check's own budgets (900 s for the create settle, 600 s for each modify settle) are far larger than the cap it was cut at.
Why: a client using ElastiCache RBAC relies on DescribeReplicationGroups and DescribeUserGroups converging ('available', 'active') to know a membership change has been applied, and then on the engine enforcing it. Against this emulator those waits hang, so revoking a user's access can neither be completed nor verified — an application cannot tell whether a revoked credential still works.
Fix: the ElastiCache replication-group lifecycle state machine (creating -> available, and modifying -> available after ModifyReplicationGroup with UserGroupIdsToAdd) and the user-group lifecycle state machine (modifying -> active after ModifyUserGroup) in the replication-group / user-group state component, together with propagation of user-group membership into the served engine's authentication so AUTH for a removed user is refused and accepted again when restored.
Traces: elasticache.e2e-user-group-access-revocation-flow.

## Evidence
Behavioral suite replay against the booted emulator (simparity-behavioral-aws-v1): total 176/198 passed (88.9%); mismatched 17, errored 5, skipped 0, unloadable 0. Service elasticache: 156/165 (95%), 9 failed — of those 9, seven carry an OWNED-by line and are skipped; the two below carry neither an OWNED-by nor an ALREADY-FILED line, so no filed issue holds their replay keys.

Failing checks, verbatim from the report:

  #### [mismatch] elasticache.e2e-cluster-snapshot-restore-data-persists
  Error: Check timed out after 60.0s

  #### [mismatch] elasticache.e2e-user-group-access-revocation-flow
  Error: Check timed out after 60.0s

Neither entry carries a traceback or assertion text: both were killed before any assertion ran, so nothing was graded.

Cause 1 — from the replayed source of e2e-cluster-snapshot-restore-data-persists (GROUP = 'state-machine', SERVICES = ['elasticache'], tags axis:happy-path, concern:data-plane, dp:native, plane:data). Sequence: CreateCacheSubnetGroup; ec2 CreateSecurityGroup + AuthorizeSecurityGroupIngress admitting only the in-VPC probe's group on 6379; CreateCacheCluster(Engine='redis', CacheNodeType='cache.t3.micro', NumCacheNodes=1); poll DescribeCacheClusters(ShowCacheNodeInfo=True) until CacheClusterStatus == 'available' (timeout_s=900, interval_s=20); SET <key> <value> over RESP2 against CacheNodes[0].Endpoint; CreateSnapshot(CacheClusterId, SnapshotName); poll DescribeSnapshots until SnapshotStatus == 'available' (timeout_s=900); DeleteCacheCluster and poll until DescribeCacheClusters answers CacheClusterNotFound/CacheClusterNotFoundFault; CreateCacheCluster(SnapshotName=<snap>) for the restored id; poll until 'available'; GET <key> and assert the reply is the written value.
Expected (AWS): each poll converges and the restored cluster returns the value written before the snapshot.
Actual (emulator): no observation at all — `Check timed out after 60.0s`; no terminal cluster or snapshot status is produced inside the replay window.

Cause 2 — from the replayed source of e2e-user-group-access-revocation-flow (GROUP = 'server-side', SERVICES = ['elasticache'], tags axis:rejection, concern:data-plane, concern:negative-classes, dp:native, plane:data). Sequence: CreateCacheSubnetGroup; probe security group on 6379; CreateUser(Engine='redis', Passwords=[pw], AccessString='on ~* +@all'); CreateUserGroup(Engine='redis', UserIds=['default', <user>]); CreateReplicationGroup(Engine='redis', CacheNodeType='cache.t3.micro', NumCacheClusters=1, TransitEncryptionEnabled=True); poll DescribeReplicationGroups until Status == 'available' (timeout_s=900, interval_s=20); ModifyReplicationGroup(UserGroupIdsToAdd=[<group>], ApplyImmediately=True); poll until Status == 'available' and <group> in UserGroupIds (timeout_s=600); positive control AUTH <user> <pw> on NodeGroups[0].PrimaryEndpoint must succeed; ModifyUserGroup(UserIdsToRemove=[<user>]); poll DescribeUserGroups until <user> not in UserIds and Status == 'active' (timeout_s=600) and the replication group back to 'available'; the identical AUTH must now be refused; ModifyUserGroup(UserIdsToAdd=[<user>]); poll back to 'active'/'available'; the identical AUTH must succeed again.
Expected (AWS): every poll converges and the engine's AUTH verdict flips with the group membership.
Actual (emulator): no observation at all — `Check timed out after 60.0s`; neither the replication-group settle nor any user-group settle completes inside the replay window.

## Steps to Reproduce
Boot the emulator and point botocore elasticache (and ec2) clients at it.

Cause 1 — snapshot/restore round trip:
1. elasticache:CreateCacheSubnetGroup over the run's subnets; ec2:CreateSecurityGroup + AuthorizeSecurityGroupIngress admitting tcp/6379 from an in-VPC client's group.
2. elasticache:CreateCacheCluster(CacheClusterId=<src>, Engine='redis', CacheNodeType='cache.t3.micro', NumCacheNodes=1, CacheSubnetGroupName=<sng>, SecurityGroupIds=[<sg>]).
3. Poll elasticache:DescribeCacheClusters(CacheClusterId=<src>, ShowCacheNodeInfo=True) for CacheClusterStatus == 'available', bounding the wait at a client-realistic ceiling (the replay's whole-check ceiling is 60 s wall clock; the check's own per-poll deadline is 900 s). Expected: it leaves 'creating' for 'available'. Observed: the flow is cut at the cap with nothing graded.
4. SET a key over RESP2 at CacheNodes[0].Endpoint {Address, Port} from inside the VPC; expect '+OK'.
5. elasticache:CreateSnapshot(CacheClusterId=<src>, SnapshotName=<snap>), then poll DescribeSnapshots(SnapshotName=<snap>) for SnapshotStatus == 'available'.
6. elasticache:DeleteCacheCluster(CacheClusterId=<src>) and poll DescribeCacheClusters until it refuses with CacheClusterNotFound (404).
7. elasticache:CreateCacheCluster(CacheClusterId=<rst>, SnapshotName=<snap>, same engine/node type/subnet group/security group), poll to 'available', then GET the key at the restored cluster's node endpoint and confirm the value written in step 4 comes back.
8. Re-replay elasticache.e2e-cluster-snapshot-restore-data-persists to confirm.

Cause 2 — user-group access revocation:
1. elasticache:CreateCacheSubnetGroup and the probe security group as above.
2. elasticache:CreateUser(UserId=<u>, UserName=<u>, Engine='redis', Passwords=[<pw>], AccessString='on ~* +@all') and CreateUserGroup(UserGroupId=<g>, Engine='redis', UserIds=['default', <u>]).
3. elasticache:CreateReplicationGroup(ReplicationGroupId=<rg>, ReplicationGroupDescription=..., Engine='redis', CacheNodeType='cache.t3.micro', NumCacheClusters=1, TransitEncryptionEnabled=True, CacheSubnetGroupName=<sng>, SecurityGroupIds=[<sg>]).
4. Poll elasticache:DescribeReplicationGroups(ReplicationGroupId=<rg>) for Status == 'available'. Expected: it settles; observed: the run is cut at the cap with nothing graded.
5. elasticache:ModifyReplicationGroup(ReplicationGroupId=<rg>, UserGroupIdsToAdd=[<g>], ApplyImmediately=True) and poll until Status == 'available' and <g> is in UserGroupIds.
6. AUTH <u> <pw> over RESP against NodeGroups[0].PrimaryEndpoint from inside the VPC; expect success.
7. elasticache:ModifyUserGroup(UserGroupId=<g>, UserIdsToRemove=[<u>]); poll DescribeUserGroups(UserGroupId=<g>) until <u> is absent from UserIds and Status == 'active', and the replication group is back to 'available'. Then repeat the identical AUTH; expect it to be refused by the engine.
8. elasticache:ModifyUserGroup(UserGroupId=<g>, UserIdsToAdd=[<u>]); poll back to 'active'/'available' and repeat the identical AUTH; expect success again.
9. Re-replay elasticache.e2e-user-group-access-revocation-flow to confirm.
