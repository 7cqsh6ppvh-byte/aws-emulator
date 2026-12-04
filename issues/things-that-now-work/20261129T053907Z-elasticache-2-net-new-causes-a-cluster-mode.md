Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: elasticache.elasticache-cluster-mode-slot-routing-moved-and-crossslot elasticache.e2e-user-group-access-revocation-flow
Issue-Shape-Id: com.amazonaws.elasticache#AmazonElastiCacheV9
Issue-Key: elasticache.elasticache-cluster-mode-slot-routing-moved-and-crossslot|_error_code_and_message#12|AssertionError|raise AssertionError(
Issue-Key: elasticache.e2e-user-group-access-revocation-flow|_poll_until#28|Timeout|return last
Issue-Commit: 0b3d41ab20c0e9cafa7ef09e70dc3e94492eb3cb

# elasticache: 2 net-new causes — a cluster-mode replication group deleted with DeleteReplicationGroup stays readable in 'deleting' forever instead of becoming ReplicationGroupNotFound, and the RBAC user-group access-revocation flow reaches no verdict

> _Note: this issue was identified against the code base at commit `0b3d41ab20c0e9cafa7ef09e70dc3e94492eb3cb`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DeleteReplicationGroup

## Description
Two net-new root causes in the elasticache emulator, grounded in the only two failing elasticache checks in this replay that the report marked neither ALREADY FILED nor OWNED by an open issue. They are separate observable behaviors (one is a terminal read after a delete, one is a multi-step RBAC flow), so each must be closed and re-replayed on its own.

Cause 1 of 2: DeleteReplicationGroup on a cluster-mode (multi-shard) replication group is accepted and reports Status 'deleting', but the deletion never finalizes: DescribeReplicationGroups keeps answering 200 with the group (Status 'deleting', every NodeGroups[].Status 'deleting') instead of eventually refusing the id.
  AWS: Smithy (services/service-com-amazonaws-elasticache-amazonelasticachev9/smithy-model/com-amazonaws-elasticache-amazonelasticachev9.json): DeleteReplicationGroup takes ReplicationGroupId (required) and RetainPrimaryCluster, returns ReplicationGroup, and models InvalidReplicationGroupStateFault (awsQueryError InvalidReplicationGroupState, HTTP 400) and ReplicationGroupNotFoundFault (awsQueryError ReplicationGroupNotFoundFault, HTTP 404); DescribeReplicationGroups returns ReplicationGroups (paginated on Marker) and models the same ReplicationGroupNotFoundFault at HTTP 404. Recorded behavior: the delete of an available group answers 200 with that group's Status 'deleting', the group then remains readable in 'deleting' only while its member cache clusters are torn down, and once the teardown completes DescribeReplicationGroups(ReplicationGroupId=<id>) answers HTTP 404 with error code ReplicationGroupNotFound and the message 'ReplicationGroup <id> not found.' — fixed text 'ReplicationGroup ' + ' not found.', the single variable part being the ReplicationGroupId from the request. 'deleting' is a transient state, never a terminal one.
  Emulator: after DeleteReplicationGroup reported Status 'deleting' and a bounded wait for the id to stop resolving, DescribeReplicationGroups(ReplicationGroupId=<id>) still SUCCEEDS, returning the group with Status 'deleting', MemberClusters still listing all three member cache clusters and all three NodeGroups (Slots 0-5461 / 5462-10922 / 10923-16383) each with Status 'deleting'. The replay detail is 'AssertionError: the call was expected to be rejected but SUCCEEDED, returning {..."Status": "deleting", ... "NodeGroups": [{... "Status": "deleting" ...}]}'. No 404 and no ReplicationGroupNotFound is ever produced. Hypothesis: the multi-shard delete marks the group and its node groups 'deleting' but never schedules/falls due on the removal of the group record and its member clusters, so the transient state becomes terminal (contrast the serverless path, where the read carries the pending removal through — see open issue 20261114T131431Z-elasticache-transient-lifecycle-windows-are-not-observable-creating.md, Cause 5, which describes the OPPOSITE direction on a different resource and carries neither of this issue's check ids).
  Why: a client cannot ever conclude that a cluster-mode replication group is gone. Every SDK waiter and every teardown loop written for AWS polls DescribeReplicationGroups until it answers ReplicationGroupNotFound; here it answers 200 'deleting' forever, so the loop never terminates, the id can never be reused, and 'still deleting' is indistinguishable from 'leaked, still billing its shards'. Automation that deletes a group as a cleanup step hangs.
  Fix: the elasticache crate's DeleteReplicationGroup handler and the replication-group lifecycle state behind DescribeReplicationGroups — the delete must drive the group and its member cache clusters to removal so that, after the transient 'deleting' span, the id is refused 404 ReplicationGroupNotFound with the message above, for cluster-mode (multi-node-group) groups as well as single-shard ones.
  Traces: elasticache.elasticache-cluster-mode-slot-routing-moved-and-crossslot (the check's data-plane arms — MOVED redirects and CROSSSLOT — completed; only the post-delete terminal read diverged).

Cause 2 of 2: the RBAC user-group access-revocation flow reaches no gradable observation at all — the check is killed at the replay's 60 s bound with no stack frame and no assertion reached.
  AWS: Smithy models CreateUser/CreateUserGroup, ModifyUserGroup (input UserGroupId required, UserIdsToAdd/UserIdsToRemove with @length min 1; output UserGroup carrying Status, UserIds, PendingChanges; errors DefaultUserRequired, InvalidUserGroupStateFault/InvalidUserGroupState 400, UserGroupNotFoundFault/UserGroupNotFound 404, UserNotFoundFault/UserNotFound 404), DescribeUserGroups (paginated, returns UserGroups with Status and UserIds), and ModifyReplicationGroup (UserGroupIdsToAdd/UserGroupIdsToRemove, ApplyImmediately; output ReplicationGroup; errors include InvalidUserGroupStateFault and InvalidReplicationGroupStateFault). Recorded behavior: every one of those calls answers 200 immediately and the status members advance monotonically to a terminal value a polling client observes — a created replication group goes 'creating' then 'available'; ModifyReplicationGroup(UserGroupIdsToAdd=[<ug>], ApplyImmediately=True) leaves the group 'modifying' then 'available' with <ug> present in ReplicationGroups[].UserGroupIds; ModifyUserGroup goes 'modifying' then back to Status 'active' with the requested UserIds membership. The data-plane consequence is recorded behavior only: with TransitEncryptionEnabled the group's NodeGroups[0].PrimaryEndpoint accepts a TLS RESP connection, AUTH <user> <password> succeeds while the user is in an attached user group, is refused by the engine once the user is removed from that group, and succeeds again once the user is added back. This is a success path, so no AWS error code or non-2xx status applies to the control-plane calls.
  Emulator: nothing in the sequence is gradable. The replay's complete diagnostic is 'Error: Check timed out after 60.0s' — no frame, no assertion, so the emulator never produced a terminal ReplicationGroups[].Status, never reported the attached <ug> in UserGroupIds, never returned the user group to Status 'active' after ModifyUserGroup, and never answered an AUTH on the published primary endpoint. Hypothesis: one of the three waits (replication group to 'available' after create with TransitEncryptionEnabled=True; group 'available' with the user group attached after ModifyReplicationGroup; user group back to 'active' after ModifyUserGroup) never reaches its terminal value, or each poll costs the client a full interval, so the control-plane waits alone exhaust the client's budget before the data-plane arm starts.
  Why: a client that models ElastiCache RBAC — attach a user group to a replication group, then grant and revoke a user's access by editing group membership — can never confirm that any step took effect, and can never observe the revocation on the engine. 'still modifying', 'applied' and 'the change was dropped' are indistinguishable, which is exactly the distinction the revoke/restore arms rest on, and any automation gated on a user group returning to 'active' stalls indefinitely.
  Fix: the elasticache crate's CreateReplicationGroup / ModifyReplicationGroup / ModifyUserGroup handlers and the replication-group and user-group lifecycle state behind DescribeReplicationGroups and DescribeUserGroups — these statuses must advance to their terminal values promptly, UserGroupIds must reflect an accepted attach, and the served engine must bind AUTH to the user-group membership the control plane records.
  Traces: elasticache.e2e-user-group-access-revocation-flow.

Related OPEN issues that do NOT cover either cause (neither check is marked OWNED by them in this replay, so none of their replay keys matches these signatures; they should be read together with this issue): 20261114T131431Z-elasticache-transient-lifecycle-windows-are-not-observable-creating.md (transient creating/modifying/deleting windows settle before a client's first read, on other resources and other check ids), 20261111T005655Z-elasticache-data-plane-still-unreachable-and-multi-wait.md, 20261124T014448Z-elasticache-cache-node-endpoint-answers-no-resp-ping.md (a non-TLS single-node cache node answering no RESP PING), 20261121T103935Z-ec2-elasticache-elasticache-deletereplicationgroup-is-accepted-while-the-group-is.md (DeleteReplicationGroup's creating-state gate, not the post-delete terminal read).

## Evidence
Replay of suite simparity-behavioral-aws-v1 against this checkout. Overall: 168/198 passed (84.8%); per-service line 'elasticache 149/165 (90%) 16 failed'. Of those 16, 14 are marked OWNED by an open issue; the two below are not.

1) Cause 1 — failing check as the report lists it:

#### [mismatch] elasticache.elasticache-cluster-mode-slot-routing-moved-and-crossslot
Error: File "check_elasticache_elasticache_cluster_mode_slot_routing_moved_and_crossslot.py", line 1450, in run
  got = _error_code_and_message(lambda: ec.describe_replication_groups(
  File "...", line 507, in _error_code_and_message
  raise AssertionError(
AssertionError: the call was expected to be rejected but SUCCEEDED, returning {'ReplicationGroups': [{'ReplicationGroupId': '<rg>', 'Description': 'sim2real cluster-mode slot routing check', 'GlobalReplicationGroupInfo': {}, 'Status': 'deleting', 'PendingModifiedValues': {}, 'MemberClusters': ['<rg>-0001-001', '<rg>-0002-001', '<rg>-0003-001'], 'NodeGroups': [{'NodeGroupId': '0001', 'Status': 'deleting', 'Slots': '0-5461', ...}, {'NodeGroupId': '0002', 'Status': 'deleting', 'Slots': '5462-10922', ...}, {'NodeGroupId': '0003', 'Status': 'deleting', 'Slots': '10923-16383', ...}], 'AutomaticFailover': 'enabled', 'ClusterEnabled': True, ...}]}

The check reached this point only after DeleteReplicationGroup(RetainPrimaryCluster=False) had answered Status 'deleting' (asserted immediately before) and after a bounded poll of DescribeReplicationGroups waiting for the id to stop resolving.
Expected (AWS): DescribeReplicationGroups(ReplicationGroupId=<rg>) answers HTTP 404, Error.Code ReplicationGroupNotFound (modeled awsQueryError ReplicationGroupNotFoundFault, httpError 404), Error.Message 'ReplicationGroup <rg> not found.' — fixed text 'ReplicationGroup ' + ' not found.' with the request's ReplicationGroupId interpolated.
Actual (emulator): HTTP 200 with the full group envelope, Status 'deleting' and all three node groups 'deleting'; no error code and no 404 at any point.
The replication-group id, the configuration-endpoint address/port, the AZ and the ARN account in that body are per-run values and are not part of the requirement; the requirement is that the delete finalizes and the id is then refused 404 ReplicationGroupNotFound with that message.

2) Cause 2 — failing check as the report lists it:

#### [mismatch] elasticache.e2e-user-group-access-revocation-flow
Error: Check timed out after 60.0s

That one line is the complete diagnostic the replay produced: no frame, no assertion, no AWS error code and no HTTP status, because the run was cut off before the first graded observation.
Expected (AWS): CreateUser and CreateUserGroup(UserIds=['default', <user>]) answer 200; CreateReplicationGroup(Engine='redis', CacheNodeType='cache.t3.micro', NumCacheClusters=1, TransitEncryptionEnabled=True) reaches Status 'available'; ModifyReplicationGroup(UserGroupIdsToAdd=[<ug>], ApplyImmediately=True) settles with Status 'available' and <ug> in UserGroupIds; AUTH <user> <password> on NodeGroups[0].PrimaryEndpoint succeeds; ModifyUserGroup(UserIdsToRemove=[<user>]) settles with Status 'active' and <user> absent, after which the identical AUTH is refused by the engine; ModifyUserGroup(UserIdsToAdd=[<user>]) settles 'active' with <user> present and the identical AUTH succeeds again.
Actual (emulator): none of the above is observed — the check is killed at the replay budget with no response graded.
The user/user-group/replication-group names, the password, the endpoint host and port and the harness's own 60 s budget number are per-run values and are not part of the requirement; the requirement is that each control-plane status reaches its terminal enum value promptly and that engine AUTH follows the recorded user-group membership.

Model evidence (services/service-com-amazonaws-elasticache-amazonelasticachev9/smithy-model/com-amazonaws-elasticache-amazonelasticachev9.json): DeleteReplicationGroup -> output ReplicationGroup, errors {InvalidReplicationGroupStateFault: InvalidReplicationGroupState/400, ReplicationGroupNotFoundFault: 404, ...}; DescribeReplicationGroups -> ReplicationGroups, paginated on Marker, errors {ReplicationGroupNotFoundFault: 404, InvalidParameterValueException: 400, InvalidParameterCombinationException: 400}; ModifyUserGroup -> output UserGroup (Status, UserIds, PendingChanges), errors {InvalidUserGroupStateFault: InvalidUserGroupState/400, UserGroupNotFoundFault: UserGroupNotFound/404, UserNotFoundFault: UserNotFound/404, DefaultUserRequired: 400, ...}; DescribeUserGroups -> UserGroups, paginated; ModifyReplicationGroup -> ReplicationGroup with UserGroupIdsToAdd/Remove and ApplyImmediately, errors include InvalidUserGroupStateFault and InvalidReplicationGroupStateFault.

## Steps to Reproduce
Boot the emulator from this checkout and replay suite simparity-behavioral-aws-v1.

Cause 1 (check elasticache.elasticache-cluster-mode-slot-routing-moved-and-crossslot):
1. CreateCacheSubnetGroup over the run's private subnets and a security group allowing 6379 from the in-VPC probe.
2. CreateReplicationGroup with Engine 'redis', CacheNodeType 'cache.t3.micro', NumNodeGroups=3, ReplicasPerNodeGroup=0, AutomaticFailoverEnabled=True (cluster mode enabled); wait for Status 'available' with three NodeGroups covering slots 0-5461 / 5462-10922 / 10923-16383.
3. Exercise the data plane (slot routing, MOVED, CROSSSLOT) — this part already passes.
4. Call DeleteReplicationGroup(ReplicationGroupId=<rg>, RetainPrimaryCluster=False) and confirm it answers ReplicationGroup.Status 'deleting'.
5. Poll DescribeReplicationGroups(ReplicationGroupId=<rg>) until the id stops resolving. Observe that it keeps answering HTTP 200 with the group in Status 'deleting' and all three NodeGroups in Status 'deleting'.
6. Call DescribeReplicationGroups(ReplicationGroupId=<rg>) once more: it must answer HTTP 404 with code ReplicationGroupNotFound and message 'ReplicationGroup <rg> not found.' Today it succeeds instead.

Cause 2 (check elasticache.e2e-user-group-access-revocation-flow):
1. CreateUser(UserId=<user>, UserName=<user>, Engine='redis', Passwords=[<pw>], AccessString='on ~* +@all') and CreateUserGroup(UserGroupId=<ug>, Engine='redis', UserIds=['default', <user>]).
2. CreateCacheSubnetGroup and a security group permitting 6379 from the in-VPC probe, then CreateReplicationGroup(ReplicationGroupId=<rg>, Engine='redis', CacheNodeType='cache.t3.micro', NumCacheClusters=1, TransitEncryptionEnabled=True) and poll DescribeReplicationGroups until Status 'available'.
3. ModifyReplicationGroup(ReplicationGroupId=<rg>, UserGroupIdsToAdd=[<ug>], ApplyImmediately=True) and poll until Status 'available' AND <ug> is present in ReplicationGroups[0].UserGroupIds.
4. Open a TLS RESP connection to NodeGroups[0].PrimaryEndpoint and confirm AUTH <user> <pw> succeeds.
5. ModifyUserGroup(UserGroupId=<ug>, UserIdsToRemove=[<user>]) and poll DescribeUserGroups until Status 'active' with <user> absent, and DescribeReplicationGroups until Status 'available'. Confirm the identical AUTH is now refused by the engine.
6. ModifyUserGroup(UserGroupId=<ug>, UserIdsToAdd=[<user>]); poll until Status 'active' with <user> present and the group 'available'; confirm the identical AUTH succeeds again.
7. Re-replay both checks: they must reach and grade these assertions instead of timing out or succeeding where AWS refuses.

## What was fixed, and what still diverges

Cause 1's filed symptom is no longer produced on this checkout: the teardown a
`DeleteReplicationGroup` begins ends on the service's own clock — the group, its member cache
clusters and the sockets they were served on all go, after which `DescribeReplicationGroups` for
that id answers HTTP 404 `ReplicationGroupNotFound` with `ReplicationGroup <id> not found.` and the
identifier is free again. `tests/all/replication_group_teardown_completes.rs` pins that over one,
two and three node groups, in and out of the account's VPC, with and without
`RetainPrimaryCluster`, and over every operation that resolves a group or one of its member
clusters by identity.

What was still missing of that same rule, and is what this change fixes: a replication group whose
removal the clock had carried through was left reported by — and HOLDING — every RBAC user group it
was attached to. `DescribeUserGroups` kept listing a replication group the account no longer had in
`UserGroup$ReplicationGroups`, and `DeleteUserGroup` kept refusing it 400 `InvalidUserGroupState`
for that gone group, with no call left that could ever free it. A replication group now leaves this
store through one removal that also takes its member clusters, their data-plane sockets, its Global
datastore membership and its user-group associations, and `DeleteGlobalReplicationGroup` (which
takes a primary it is not asked to retain) goes through that same removal.
`tests/all/user_group_associations_end_with_the_resource.rs` drives it over an unpartitioned group,
a cluster-mode group of three shards, a group attached by a later `ModifyReplicationGroup`, a group
taken away with its Global datastore, and a serverless cache. And because that removal is owed by
the CLOCK rather than by a reader, the user-group surfaces materialise it themselves: a client that
polls `DescribeUserGroups`, or retries `DeleteUserGroup`, and touches no replication-group
operation at all is the first caller to resolve the torn-down resource to nothing.

Cause 2's control plane and data plane were already correct on this checkout and are pinned end to
end by `tests/all/rbac_revocation_flow.rs`: every call of the flow answers 200, each status reaches
its terminal value on the FIRST read taken once the span the clock owes has passed, an accepted
attach is reported in `ReplicationGroups[].UserGroupIds`, a user-group membership change leaves the
attached replication group `available` throughout, and on the published
`NodeGroups[0].PrimaryEndpoint` over TLS a member's `AUTH` is accepted, refused `WRONGPASS` once the
group no longer holds the member, and accepted again once it does.

STILL DIVERGING, recorded rather than claimed fixed: both checks are still killed or cut short in
the replay harness, for reasons no answer of this service changes.

* `elasticache.e2e-user-group-access-revocation-flow` ends at the harness's 60 s per-check budget.
  The check's own waits poll on 20 s, 20 s, 15 s and 15 s intervals, and a caller acting straight
  after a create or a modify is answered the transient status — which other elasticache checks and
  this crate's suites require — so the client spends about 70 s in its own sleeps whatever it is
  answered, while this service's convergence is one ~3 s span per transition and no handler sleeps
  for one. The same arithmetic was measured and recorded by
  `20261118T103812Z-elasticache-2-net-new-causes-the-snapshot-restore.md`.
* `elasticache.elasticache-cluster-mode-slot-routing-moved-and-crossslot` now aborts EARLIER than
  the post-delete read this issue was filed about: at its shard fan-out assertion
  (`assert len(by_ip) == _N_SHARDS`), because the three shard members are published at the one
  address the core's listener is bound on. That cause, and that replay key, belong to the open
  issue `20261130T013826Z-elasticache-cluster-mode-replication-group-is-one-backend.md`; nothing in
  this change touches the data-plane addressing it is about.
