Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: elasticache.e2e-cluster-snapshot-restore-data-persists elasticache.e2e-user-group-access-revocation-flow
Issue-Shape-Id: com.amazonaws.elasticache#AmazonElastiCacheV9
Issue-Key: elasticache.e2e-cluster-snapshot-restore-data-persists|_poll_until#22|Timeout|time.sleep(interval_s)
Issue-Key: elasticache.e2e-user-group-access-revocation-flow|_poll_until#28|Timeout|return last
Issue-Commit: 690f58edf65f95da08a4cb9eeda0cddac3492761

# ElastiCache: 2 net-new causes — the snapshot→restore data-persistence round trip and the user-group AUTH revocation flow both reach no verdict, cut at the 60 s ceiling with nothing graded

> _Note: this issue was identified against the code base at commit `690f58edf65f95da08a4cb9eeda0cddac3492761`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateSnapshot (cause 1); ModifyUserGroup (cause 2)

## Description
2 net-new root causes, both in the elasticache service, grounded in the only two failing elasticache checks of this replay that the report marked neither ALREADY FILED nor OWNED by an open issue. Both are end-to-end scenarios that drive the ElastiCache control plane and then verify the effect on the real cache data plane over RESP from inside the VPC, and in both the replay produced the single line 'Error: Check timed out after 60.0s' — no stack frame, no assertion, no HTTP status, no AWS error code. The causes are kept separate because they are different code paths (snapshot/restore persistence vs. user-group authorization propagation to the running engine) and a fixer must close both.

Related open issues, named because they look similar and do NOT cover these two checks (neither carries either check id as its replay key): 20261127T121403Z-elasticache-2-net-new-causes-replication-group-node.md (node/reader endpoints published as the bare loopback literal 127.0.0.1 and not resolvable inside the VPC), 20261126T022331Z-elasticache-cluster-and-replication-group-reads-omit-deleteprotection.md (reads publish endpoints the emulator does not serve), and 20261119T112538Z-elasticache-3-net-new-causes-the-served-cache.md (missing engine command families; DeleteCacheCluster creating-state refusal). If those endpoint-publication causes are the mechanism here, these two scenarios are still the observations that remain ungraded and must be re-replayed.

Cause 1 of 2: the create → write → CreateSnapshot → DeleteCacheCluster → restore-from-snapshot round trip produces no graded observation; the emulator never demonstrates that data written to a cache survives a snapshot and restore.
  AWS: Smithy (services/service-com-amazonaws-elasticache-amazonelasticachev9, sdkId ElastiCache) models CreateSnapshot{CacheClusterId, SnapshotName} -> Snapshot, with Snapshot.SnapshotStatus progressing to 'available', and CreateCacheCluster$SnapshotName as the snapshot whose data seeds the new cluster (CreateCacheCluster also takes SnapshotArns for the same purpose). The modeled refusals that bound the happy path are CacheClusterNotFoundFault (awsQueryError CacheClusterNotFound, 404), InvalidCacheClusterStateFault (InvalidCacheClusterState, 400), SnapshotAlreadyExistsFault (400) and SnapshotFeatureNotSupportedFault (400) on CreateSnapshot; none of them apply to this scenario, which AWS accepts throughout. The persistence itself is recorded behavior only: with SnapshotStatus 'available' and the source cluster deleted, a new single-node redis cluster created with SnapshotName=<that snapshot> comes up 'available' serving the snapshot's keyspace, so a RESP 'GET <key>' from inside the VPC against CacheNodes[0].Endpoint returns the bulk string that 'SET <key> <value>' wrote on the source cluster before the snapshot. Fixed parts of the requirement: SnapshotStatus settles to 'available'; the deleted source cluster stops being described (CacheClusterNotFound); the restored cluster settles to CacheClusterStatus 'available'; the restored GET returns exactly the value written. Variable parts, from the request and from state: the cluster ids, snapshot name, key, value, endpoint address and port, and timestamps.
  Emulator: nothing in that chain is gradable. The complete diagnostic is 'Error: Check timed out after 60.0s'. The replay therefore confirms neither that the source cluster reaches 'available', nor that the SET is accepted on the data plane, nor that the snapshot reaches 'available', nor that the deleted cluster stops resolving, nor that a restored cluster serves the snapshot's data. Hypothesis (the mechanism cannot be read off this diagnostic): the run is sitting in one of the scenario's settle gates — DescribeCacheClusters 'available' for the source cluster, DescribeSnapshots SnapshotStatus 'available', the post-DeleteCacheCluster absence wait, or DescribeCacheClusters 'available' for the restored cluster — each of which re-polls only after a 20 s sleep, so any single gate that is not satisfied on its first observation consumes a third of the per-check budget and two of them exhaust it; alternatively the in-VPC RESP session to the published node endpoint never completes.
  Why: a client using the documented ElastiCache backup/restore path (snapshot a cluster, tear it down, re-create from the snapshot) gets no signal at all from this emulator that its data survived — not a refusal it could handle, just a hang. Disaster-recovery and blue/green rehearsals written against AWS neither pass nor fail here, and an emulator that silently restores an EMPTY cluster would be indistinguishable from one that restores correctly.
  Fix: the elasticache snapshot/restore path — CreateSnapshot's handler and the snapshot state it writes (SnapshotStatus settling), DeleteCacheCluster's state transition to gone, and CreateCacheCluster's handler where SnapshotName/SnapshotArns must seed the new cluster's served keyspace rather than be accepted and ignored — together with the node-endpoint publication those reads hand the client, which must be an address the emulator actually serves. Every status the scenario waits on must settle promptly enough for a client's first poll.
  Traces: elasticache.e2e-cluster-snapshot-restore-data-persists.

Cause 2 of 2: the user-group access-revocation flow produces no graded observation; the emulator never demonstrates that removing a user from the user group attached to a replication group is enforced by the running engine, nor that re-adding it restores access.
  AWS: Smithy models CreateUser{UserId @pattern ^[a-zA-Z][a-zA-Z0-9\-]*$, UserName, Engine @pattern ^[a-zA-Z]*$, Passwords @length min 1, AccessString @pattern \S} -> User{Status}, CreateUserGroup{UserGroupId, Engine, UserIds} -> UserGroup{Status, UserIds, PendingChanges, ReplicationGroups} with modeled refusals DefaultUserRequired (400) and UserNotFoundFault (awsQueryError UserNotFound, 404), and ModifyReplicationGroup$UserGroupIdsToAdd / $UserGroupIdsToRemove with UserGroupNotFoundFault (UserGroupNotFound, 404) and InvalidUserGroupStateFault (InvalidUserGroupState, 400). ModifyUserGroup{UserIdsToAdd, UserIdsToRemove} moves the group through Status 'modifying' and back to 'active' once the change is applied. The enforcement is recorded behavior only: on a TransitEncryptionEnabled replication group whose UserGroupIds contain the group, a TLS RESP session from inside the VPC to NodeGroups[0].PrimaryEndpoint that sends 'AUTH <user> <password>' is accepted and the following PING answers '+PONG'; after ModifyUserGroup(UserIdsToRemove=[<user>]) settles the group back to Status 'active' without that user, the IDENTICAL AUTH is refused with a RESP error reply (a '-' line) so the PING no longer answers +PONG as that user; after ModifyUserGroup(UserIdsToAdd=[<user>]) settles, the identical AUTH succeeds again. Fixed parts of the requirement: UserGroup.Status cycles modifying -> active; the replication group returns to Status 'available'; the removed user's AUTH yields a RESP error reply and the re-added user's AUTH yields an accepted AUTH plus '+PONG'. Variable parts, from the request and from state: the user id, group id, replication-group id, password, endpoint address and port. No call in this scenario is refused at the API layer, so no AWS error code or non-2xx status applies to the control-plane steps.
  Emulator: nothing is gradable. The complete diagnostic is 'Error: Check timed out after 60.0s'. So this replay confirms neither that the user group attaches (DescribeReplicationGroups reporting the group in UserGroupIds), nor that the positive-control AUTH is accepted, nor that revocation is enforced on the data plane, nor that re-adding restores access. One floor IS readable from the check body and bounds what a fix can achieve: the scenario's RESP helper retries a session that cannot CONNECT for up to 60 s before giving up, which equals the suite's per-check ceiling — so an endpoint that is not reachable on the FIRST attempt consumes the entire budget by itself and the check can never report a verdict. Hypothesis (not readable off this diagnostic): the published PrimaryEndpoint is not an address the emulator serves TLS RESP on from the probe, so that connect-retry loop runs out the clock before any assertion executes; alternatively the group/replication-group settle gates (15 s and 20 s re-poll intervals) are not satisfied on first observation.
  Why: a client relying on ElastiCache RBAC gets no evidence that revocation is real. Against AWS, removing a user from the attached group immediately stops that user authenticating; against this emulator the test of that security control neither passes nor fails, and the dangerous failure mode — credentials that keep working after revocation — is unobservable. A 'revoked access is refused' assertion of this shape is exactly what a security regression suite depends on.
  Fix: the elasticache user/user-group authorization path — CreateUser, CreateUserGroup and ModifyUserGroup's handlers and the user-group state they write (Status settling through modifying to active, UserIds membership), ModifyReplicationGroup's handler where UserGroupIdsToAdd/Remove must take effect on the group the engine enforces, and the served cache engine's AUTH handling, which must accept only users currently in an attached group and answer a RESP error otherwise — together with the replication-group primary-endpoint publication, which must be a TLS RESP address the emulator serves and accepts a connection on immediately once Status is 'available'.
  Traces: elasticache.e2e-user-group-access-revocation-flow.

## Evidence
Replay of suite simparity-behavioral-aws-v1 against this checkout. Overall 174/198 passed (87.9%); mismatched 19, errored 5, skipped 0, unloadable 0. Per-service line: 'elasticache 155/165 (94%) 10 failed'. Eight of those ten elasticache failures are marked OWNED by an open issue and were skipped; the two below are the ones no filed issue carries.

Failing checks, exactly as the report lists them:

#### [mismatch] elasticache.e2e-cluster-snapshot-restore-data-persists
Error: Check timed out after 60.0s

#### [mismatch] elasticache.e2e-user-group-access-revocation-flow
Error: Check timed out after 60.0s

That one line is the complete diagnostic for each — no stack frame, no assertion message, no HTTP status and no AWS error code — because each run was cut off before its first graded observation.

Cause 1, check body as replayed verbatim in the report (tags: axis:happy-path, cap:c2, cap:c4, concern:data-plane, dp:native, plane:data): deploy an in-VPC RESP probe (Lambda in the run's network with its own security group); CreateCacheSubnetGroup over the run's subnets; CreateSecurityGroup + AuthorizeSecurityGroupIngress admitting tcp/6379 from the probe's group only; CreateCacheCluster(Engine='redis', CacheNodeType='cache.t3.micro', NumCacheNodes=1, CacheSubnetGroupName=<group>, SecurityGroupIds=[<sg>]); poll DescribeCacheClusters(ShowCacheNodeInfo=True) for CacheClusterStatus 'available'; RESP 'SET <key> <value>' at CacheNodes[0].Endpoint expecting '+OK'; CreateSnapshot(CacheClusterId=<src>, SnapshotName=<snap>); poll DescribeSnapshots for SnapshotStatus 'available'; DeleteCacheCluster(<src>) and poll until DescribeCacheClusters answers CacheClusterNotFound; CreateCacheCluster(<restored>, SnapshotName=<snap>, ...); poll for 'available'; RESP 'GET <key>' at the restored node endpoint.
Expected (AWS): the SET replies '+OK'; the snapshot settles 'available'; the source cluster stops being described; the restored cluster settles 'available'; the GET returns the bulk string equal to the value written.
Actual (emulator): none of it is observed; killed at the 60 s ceiling with no response graded.

Cause 2, check body as replayed verbatim in the report (tags: axis:rejection, cap:c1, cap:c4, concern:data-plane, concern:negative-classes, dp:native, plane:data): deploy the in-VPC RESP probe; CreateCacheSubnetGroup; CreateSecurityGroup + ingress tcp/6379 from the probe's group; CreateUser(UserId=<u>, UserName=<u>, Engine='redis', Passwords=[<pw>], AccessString='on ~* +@all'); CreateUserGroup(UserGroupId=<g>, Engine='redis', UserIds=['default', <u>]); CreateReplicationGroup(Engine='redis', CacheNodeType='cache.t3.micro', NumCacheClusters=1, TransitEncryptionEnabled=True, ...); poll DescribeReplicationGroups for Status 'available'; ModifyReplicationGroup(UserGroupIdsToAdd=[<g>], ApplyImmediately=True) and poll until Status 'available' and <g> in UserGroupIds; TLS RESP 'AUTH <u> <pw>' + 'PING' at NodeGroups[0].PrimaryEndpoint as a positive control; ModifyUserGroup(UserIdsToRemove=[<u>]) and poll until the group is Status 'active' without <u> and the replication group is 'available'; the identical AUTH+PING, which must now carry a RESP error reply; ModifyUserGroup(UserIdsToAdd=[<u>]) and poll back to 'active'/'available'; the identical AUTH+PING, which must succeed again.
Expected (AWS): the positive-control PING answers '+PONG'; after revocation the identical AUTH is refused with a RESP '-' error reply so the PING does not answer +PONG for that user; after re-adding, '+PONG' again.
Actual (emulator): none of it is observed; killed at the 60 s ceiling with no response graded.

Harness floor, stated so the bound on cause 2 is explicit: the check's RESP helper retries a session that cannot connect for up to 60 s, which equals the suite's per-check ceiling, so the endpoint must accept a connection on the first attempt for this check to reach any verdict. The cluster/group/user ids, snapshot name, key and value, endpoint addresses and ports, timestamps and the harness's own 60 s number are per-run values and are not part of the requirement.

## Steps to Reproduce
1. Boot the emulator from this checkout.

Cause 1 — snapshot/restore persistence:
2. ec2 CreateVpc + CreateSubnet (one per AZ) + CreateSecurityGroup; elasticache CreateCacheSubnetGroup over those subnets; authorize tcp/6379 into the cache's group from the client's group.
3. elasticache CreateCacheCluster(CacheClusterId=<src>, Engine='redis', CacheNodeType='cache.t3.micro', NumCacheNodes=1, CacheSubnetGroupName=<group>, SecurityGroupIds=[<sg>]); poll DescribeCacheClusters(CacheClusterId=<src>, ShowCacheNodeInfo=true) and TIME how long CacheClusterStatus takes to reach 'available' — it must satisfy a client's first poll.
4. From inside the VPC, open a plain RESP session to CacheNodes[0].Endpoint.{Address,Port} and send 'SET <key> <value>': expect '+OK'. A connect error here is the defect, not the check's.
5. elasticache CreateSnapshot(CacheClusterId=<src>, SnapshotName=<snap>); poll DescribeSnapshots(SnapshotName=<snap>) until SnapshotStatus='available' and time it.
6. elasticache DeleteCacheCluster(CacheClusterId=<src>); poll DescribeCacheClusters(CacheClusterId=<src>) until it answers CacheClusterNotFound (HTTP 404) and time it.
7. elasticache CreateCacheCluster(CacheClusterId=<restored>, Engine='redis', CacheNodeType='cache.t3.micro', NumCacheNodes=1, SnapshotName=<snap>, CacheSubnetGroupName=<group>, SecurityGroupIds=[<sg>]); poll to 'available'; then RESP 'GET <key>' at the restored CacheNodes[0].Endpoint: it must return the bulk string written in step 4, not a nil.

Cause 2 — user-group revocation enforcement:
8. elasticache CreateUser(UserId=<u>, UserName=<u>, Engine='redis', Passwords=[<pw>], AccessString='on ~* +@all'); CreateUserGroup(UserGroupId=<g>, Engine='redis', UserIds=['default', <u>]).
9. elasticache CreateReplicationGroup(ReplicationGroupId=<rg>, Engine='redis', CacheNodeType='cache.t3.micro', NumCacheClusters=1, TransitEncryptionEnabled=true, CacheSubnetGroupName=<group>, SecurityGroupIds=[<sg>]); poll DescribeReplicationGroups to Status 'available'.
10. elasticache ModifyReplicationGroup(ReplicationGroupId=<rg>, UserGroupIdsToAdd=[<g>], ApplyImmediately=true); poll until Status='available' and <g> is in UserGroupIds; time it.
11. From inside the VPC, open a TLS RESP session to NodeGroups[0].PrimaryEndpoint.{Address,Port} — it must accept the connection on the FIRST attempt — and send 'AUTH <u> <pw>' then 'PING': expect the AUTH accepted and '+PONG'.
12. elasticache ModifyUserGroup(UserGroupId=<g>, UserIdsToRemove=[<u>]); poll DescribeUserGroups(UserGroupId=<g>) until Status='active' and <u> is absent from UserIds, and DescribeReplicationGroups(<rg>) back to 'available'. Repeat the identical session from step 11: the AUTH must now come back as a RESP error reply (a '-' line) and the PING must not answer '+PONG' for <u>.
13. elasticache ModifyUserGroup(UserGroupId=<g>, UserIdsToAdd=[<u>]); poll back to Status='active' with <u> present and <rg> 'available'. Repeat the identical session again: it must succeed with '+PONG'.
14. Re-replay elasticache.e2e-cluster-snapshot-restore-data-persists and elasticache.e2e-user-group-access-revocation-flow. Because cause 2's connect-retry window is itself 60 s — the suite's per-check ceiling — confirm that arm on the observables in steps 11-13 if the check still cannot fit inside the ceiling.

## What was confirmed, and what still diverges

Both arms were confirmed on their own observables (step 14's instruction), from the vantage point
the checks use and this tree had not covered: a Lambda function attached to the cache's own VPC,
carrying its OWN security group, which the only inbound rule of the cache's group names as its
source. `core/router/tests/all/elasticache_in_vpc_snapshot_restore_and_rbac_revocation.rs` drives
both flows end to end over the assembled router and asserts every fixed part of the requirement:

- cause 1 — the source cluster settles `available` and publishes a node endpoint the probe reaches
  in the clear (`SET` answers `+OK` for values spanning shape and size, an empty value included);
  the snapshot settles `available`; the torn-down cluster stops being described (404
  `CacheClusterNotFound`) and nothing answers at the address it published any more; a cluster
  created with `SnapshotName` settles `available` and its own node serves every key the source
  held, byte for byte, while a key the source never held is absent;
- cause 2 — the user group attaches (`UserGroupIds` reports it with the group `available`), the
  member's `AUTH` is accepted on the TLS session the primary endpoint is served on and `PING`
  answers `+PONG`, the withdrawal settles the group `active` without the member while the
  replication group stays `available`, the IDENTICAL credential is then refused `WRONGPASS` while
  the other member of the group keeps its access, and the re-add settles the group `active` with
  the member and the identical credential is accepted again.

STILL DIVERGING, recorded rather than claimed fixed, and unchanged from the previous round's
finding: both checks are still cut at the replay harness's 60 s per-check ceiling with no
assertion of their own reached. Every call of both flows is answered and the whole of either
chain runs in a few seconds of wall clock (the suite above drives both in about 11 s each,
including every status it waits out). The cost that exhausts the budget is the CLIENT's: each
transition this emulator owes is due 3 s after the call that starts it and no call sleeps for one,
so a caller acting straight after a create is answered the transient status — which other
elasticache checks and this crate's suites require — and each of the checks' waits therefore costs
the client one whole poll interval of its own (20 s for cause 1's four waits, 15-20 s for cause
2's four). Four such intervals cannot fit in 60 s whatever the emulator answers; the only way they
would is for a status to be settled before the FIRST poll, which makes the transient phase
unobservable through the reader that reports it. That remainder is the harness's poll arithmetic
against the transient phase — and the 60 s number is, as the Evidence above states, a per-run
value — not an unanswered call or an unimplemented behaviour.
