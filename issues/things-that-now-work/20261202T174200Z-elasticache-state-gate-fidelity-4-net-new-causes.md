Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: elasticache.delete-replication-group-snapshotting-state-blocked elasticache.global-replication-group-secondary-lifecycle elasticache.replication-group-migration-lifecycle elasticache.test-failover-state-gating
Issue-Shape-Id: com.amazonaws.elasticache#AmazonElastiCacheV9
Issue-Key: elasticache.delete-replication-group-snapshotting-state-blocked|_error#14|AssertionError|raise AssertionError(f"expected a rejection, but the call SUCCEEDED and returned {result!r}")
Issue-Key: elasticache.global-replication-group-secondary-lifecycle|run#24|AssertionError|assert message in (
Issue-Key: elasticache.replication-group-migration-lifecycle|run#24|AssertionError|assert code == "InvalidReplicationGroupState", f"expected InvalidReplicationGroupState, got {code}"
Issue-Key: elasticache.test-failover-state-gating|_error#17|AssertionError|raise AssertionError("expected a ClientError but the call SUCCEEDED")
Issue-Commit: 8ead90a3d43cc32b41af9a42efdc96779148d12d

# ElastiCache state-gate fidelity: 4 net-new causes — DeleteReplicationGroup ignores an in-progress member snapshot, TestFailover accepts an unknown NodeGroupId, and the DeleteGlobalReplicationGroup and second-StartMigration refusals are the emulator's own code/prose

> _Note: this issue was identified against the code base at commit `8ead90a3d43cc32b41af9a42efdc96779148d12d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DeleteReplicationGroup

## Description
Four net-new root causes in the elasticache emulator, grounded in four failing elasticache checks of this replay that the report marked neither ALREADY FILED nor OWNED by any open issue. They are four distinct operations with four distinct refusals, so each must be closed and re-replayed on its own; a fixer must close all FOUR before submitting. (A fifth family of failures in this run — the unobservable transient lifecycle windows — is filed separately for the same service.)

Cause 1 of 4: DeleteReplicationGroup is accepted while a manual snapshot of one of the group's member cache clusters is still in progress.
  AWS: Smithy (services/service-com-amazonaws-elasticache-amazonelasticachev9) binds DeleteReplicationGroup -> output ReplicationGroup with InvalidReplicationGroupStateFault (awsQueryError code InvalidReplicationGroupState, HTTP 400) and ReplicationGroupNotFoundFault (404); CreateSnapshot binds InvalidCacheClusterStateFault/InvalidCacheClusterState 400 and returns Snapshot with a Status. Recorded behavior: with the group 'available' and a CreateSnapshot(CacheClusterId=<member>) still running, DeleteReplicationGroup(ReplicationGroupId=<rg>) is refused 400 InvalidReplicationGroupState with 'Cache cluster <member-cluster-id> is not in a valid state to be deleted.' — fixed text 'Cache cluster ' + ' is not in a valid state to be deleted.', the single variable part being the id of the member cache cluster the snapshot is running on (taken from state, for a cluster-mode-disabled group that is <ReplicationGroupId>-001) — and the group is still there afterwards. Once the snapshot reaches 'available' the identical delete is accepted.
  Emulator: the delete SUCCEEDS with HTTP 200 and answers the group with Status 'deleting' and NodeGroups[0].Status 'deleting' while the snapshot is still in progress — replay detail 'AssertionError: expected a rejection, but the call SUCCEEDED and returned {... "Status": "deleting", ... "NodeGroups": [{... "Status": "deleting" ...}]}' with HTTPStatusCode 200. No refusal, no error code.
  Why: the backup a client deliberately took before tearing a group down is destroyed mid-flight: AWS's gate is exactly what prevents deleting a group whose node is being snapshotted, and client code that retries on InvalidReplicationGroupState until the snapshot finishes never fires here. Against the emulator the unsafe sequence is rewarded; against AWS it is refused.
  Fix: DeleteReplicationGroup's state gate in the operation handler — it must consider the state of the group's member cache clusters (a member with a snapshot in progress is not deletable) and raise InvalidReplicationGroupState with the message above.
  Traces: elasticache.delete-replication-group-snapshotting-state-blocked (the create, the snapshot and the positive-control delete legs are never reached).

Cause 2 of 4: DeleteGlobalReplicationGroup's refusal while a secondary is still associated carries the emulator's own sentence instead of AWS's transitional-state message.
  AWS: Smithy binds DeleteGlobalReplicationGroup -> output GlobalReplicationGroup with InvalidGlobalReplicationGroupStateFault (awsQueryError code InvalidGlobalReplicationGroupState, HTTP 400) and GlobalReplicationGroupNotFoundFault (404). Recorded behavior: with a secondary member just associated, DeleteGlobalReplicationGroup(GlobalReplicationGroupId=<id>, RetainPrimaryReplicationGroup=True) is refused 400 InvalidGlobalReplicationGroupState and the message names the datastore's transitional state — 'Cannot delete a global replication group in creating state' or 'Cannot delete a global replication group in modifying state'. Both are wholly fixed strings except for the state word, which comes from the global datastore's own Status in state; AWS does NOT name the members in this refusal.
  Emulator: the code is right (InvalidGlobalReplicationGroupState) but the message is 'Global Replication Group <id> still has secondary members: disassociate them before deleting it.' — emulator-authored prose, interpolating the GlobalReplicationGroupId, which AWS's message does not contain at all.
  Why: a client or operator matching AWS's wording (or a retry loop keyed on 'in modifying state' meaning 'retry later') cannot classify this refusal, and the message tells it to disassociate when AWS's own answer tells it the datastore is still settling.
  Fix: the DeleteGlobalReplicationGroup handler's state gate — refuse on the global datastore's transitional Status with AWS's sentence rather than on a member-count check with its own prose.
  Traces: elasticache.global-replication-group-secondary-lifecycle (the create/associate legs and the assertion on the error code pass; only the message diverges).

Cause 3 of 4: a second StartMigration during an active migration is refused with the modeled ReplicationGroupAlreadyUnderMigrationFault instead of the code and message AWS sends on the wire.
  AWS: Smithy binds StartMigration -> {InvalidReplicationGroupStateFault: InvalidReplicationGroupState/400, ReplicationGroupAlreadyUnderMigrationFault: 400, ReplicationGroupNotFoundFault: 404, ...}. Recorded behavior: while a migration started by StartMigration is in flight, a second StartMigration(ReplicationGroupId=<rg>, CustomerNodeEndpointList=[...]) is refused 400 with Error.Code 'InvalidReplicationGroupState' — the generic state fault, NOT the dedicated already-under-migration shape — and the wholly fixed message 'Replication group must be in available or migrating status to start migration.'
  Emulator: the call is refused with Error.Code 'ReplicationGroupAlreadyUnderMigrationFault' — replay detail 'AssertionError: expected InvalidReplicationGroupState, got ReplicationGroupAlreadyUnderMigrationFault' — so the code (and with it the message the check asserts next) diverges.
  Why: a client's error handler switches on Error.Code; the code AWS actually sends for this conflict is InvalidReplicationGroupState, and a handler written against AWS falls through to its unknown-error branch here (while a handler written against the emulator breaks on AWS).
  Fix: StartMigration's in-migration gate in the operation handler — raise InvalidReplicationGroupStateFault with AWS's sentence for a group already migrating, rather than the ReplicationGroupAlreadyUnderMigration shape.
  Traces: elasticache.replication-group-migration-lifecycle (the CompleteMigration-before-StartMigration refusal and the delete-during-migration refusal, including its message, pass).

Cause 4 of 4: TestFailover on a NodeGroupId the replication group does not have is ACCEPTED instead of being refused NodeGroupNotFound.
  AWS: Smithy binds TestFailover(ReplicationGroupId required, NodeGroupId required, @length 1-4, @pattern '^\\d+$') -> output ReplicationGroup with NodeGroupNotFoundFault (awsQueryError code NodeGroupNotFoundFault, HTTP 404), TestFailoverNotAvailableFault (400), InvalidReplicationGroupStateFault (InvalidReplicationGroupState/400) and InvalidCacheClusterStateFault (400). Recorded behavior: TestFailover(ReplicationGroupId=<rg>, NodeGroupId=<id-not-on-the-group>) is refused with code NodeGroupNotFoundFault and the message 'Node group <NodeGroupId> was not found for replication group <ReplicationGroupId>' — fixed text 'Node group ' + ' was not found for replication group ', the two variable parts being the request's NodeGroupId and ReplicationGroupId — and the group is left 'available' and untouched.
  Emulator: the call SUCCEEDS (replay detail 'AssertionError: expected a ClientError but the call SUCCEEDED', raised at the check's first _error() wrapper, which wraps exactly this unknown-node-group TestFailover on an available 2-member group). A failover is therefore accepted against a node group that does not exist.
  Why: the identifier is not validated at all, so a client that mistypes or stales a NodeGroupId gets a 200 and believes a failover was triggered on a shard that does not exist; nothing in the response distinguishes it from a real failover, and the AWS 404 path a client handles is never taken.
  Fix: the TestFailover handler's node-group lookup — resolve NodeGroupId against the group's NodeGroups before doing anything and raise NodeGroupNotFoundFault (404) with the message above when it is absent.
  Traces: elasticache.test-failover-state-gating (the create and the 2-member assertions pass; the check never reaches its later TestFailoverNotAvailable leg).

## Evidence
Replay of suite simparity-behavioral-aws-v1 against this checkout. Overall 165/198 passed (83.3%); per-service line 'elasticache 146/165 (88%) 19 failed'. Of those 19, 12 are marked OWNED by an open issue and were skipped; the four below carry no pointer and none of them is covered by an open issue.

1) Cause 1 — [mismatch] elasticache.delete-replication-group-snapshotting-state-blocked
Error: File "check_elasticache_delete_replication_group_snapshotting_state_blocked.py", line 108, in _assert_error -> line 103, in _error
AssertionError: expected a rejection, but the call SUCCEEDED and returned {'ReplicationGroup': {'ReplicationGroupId': '<rg>', 'Description': 'sim2real behavioral check: delete-while-snapshotting', 'Status': 'deleting', 'MemberClusters': ['<rg>-001'], 'NodeGroups': [{'NodeGroupId': '0001', 'Status': 'deleting', ...}], 'ClusterEnabled': False, 'CacheNodeType': 'cache.t3.micro', ...}, 'ResponseMetadata': {'HTTPStatusCode': 200, ...}}
The check reached this point after the group was 'available', CreateSnapshot(CacheClusterId=<rg>-001, SnapshotName=<snap>) had been accepted and DescribeSnapshots reported the snapshot with a status (i.e. in progress).
Expected (AWS): HTTP 400, Error.Code 'InvalidReplicationGroupState', Error.Message 'Cache cluster <rg>-001 is not in a valid state to be deleted.', and DescribeReplicationGroups still returning exactly one group.
Actual (emulator): HTTP 200 with the group in Status 'deleting'.

2) Cause 2 — [mismatch] elasticache.global-replication-group-secondary-lifecycle
Error: File "check_elasticache_global_replication_group_secondary_lifecycle.py", line 113, in run / assert message in (
AssertionError: unexpected refusal message deleting <global-id>: 'Global Replication Group <global-id> still has secondary members: disassociate them before deleting it.'
The preceding assertion — Error.Code == 'InvalidGlobalReplicationGroupState' — passed, and the two members were confirmed PRIMARY/SECONDARY first.
Expected (AWS), 400 InvalidGlobalReplicationGroupState: 'Cannot delete a global replication group in creating state' or 'Cannot delete a global replication group in modifying state' (fixed text; the state word comes from the datastore's own Status).
Actual (emulator): the emulator-authored sentence above, which interpolates the GlobalReplicationGroupId AWS never puts in this message.

3) Cause 3 — [mismatch] elasticache.replication-group-migration-lifecycle
Error: File "check_elasticache_replication_group_migration_lifecycle.py", line 94, in run / assert code == "InvalidReplicationGroupState"
AssertionError: expected InvalidReplicationGroupState, got ReplicationGroupAlreadyUnderMigrationFault
This is the SECOND StartMigration, issued while the first migration is in flight; the earlier legs pass (CompleteMigration before any StartMigration -> 400 InvalidParameterValue 'The replication group must be in migrating state to complete the migration. Please retry later.', and DeleteReplicationGroup during the migration -> 400 InvalidReplicationGroupState 'Replication group <rg> has status modifying which is not valid for deletion.').
Expected (AWS), 400: Error.Code 'InvalidReplicationGroupState', Error.Message 'Replication group must be in available or migrating status to start migration.'
Actual (emulator): Error.Code 'ReplicationGroupAlreadyUnderMigrationFault'.

4) Cause 4 — [mismatch] elasticache.test-failover-state-gating
Error: File "check_elasticache_test_failover_state_gating.py", line 68, in run / code, message = _error( -> line 105 / AssertionError: expected a ClientError but the call SUCCEEDED
Line 68 is the first _error() in the body: TestFailover(ReplicationGroupId=<rg>, NodeGroupId='9999') against a group that is 'available' with exactly two NodeGroupMembers (asserted immediately before).
Expected (AWS): HTTP 404, Error.Code 'NodeGroupNotFoundFault', Error.Message 'Node group 9999 was not found for replication group <rg>' ('9999' and <rg> are the request's values filling the template), with the group left 'available'.
Actual (emulator): the call succeeds — a failover is accepted on a node group the group does not have.

Model evidence (services/service-com-amazonaws-elasticache-amazonelasticachev9/smithy-model/com-amazonaws-elasticache-amazonelasticachev9.json): DeleteReplicationGroup -> output ReplicationGroup, errors {InvalidReplicationGroupStateFault: InvalidReplicationGroupState/400, ReplicationGroupNotFoundFault: 404, SnapshotAlreadyExistsFault/SnapshotFeatureNotSupportedFault/SnapshotQuotaExceededFault: 400, ...}; DeleteGlobalReplicationGroup(GlobalReplicationGroupId required, RetainPrimaryReplicationGroup required) -> output GlobalReplicationGroup, errors {InvalidGlobalReplicationGroupStateFault: InvalidGlobalReplicationGroupState/400, GlobalReplicationGroupNotFoundFault: 404, InvalidParameterValueException: InvalidParameterValue/400}; StartMigration -> errors {InvalidReplicationGroupStateFault: InvalidReplicationGroupState/400, ReplicationGroupAlreadyUnderMigrationFault: 400, MigrationHealthFault: 400, ReplicationGroupNotFoundFault: 404, ...}; TestFailover(NodeGroupId @length 1-4 @pattern ^\\d+$) -> errors {NodeGroupNotFoundFault: NodeGroupNotFoundFault/404, TestFailoverNotAvailableFault: 400, InvalidReplicationGroupStateFault: InvalidReplicationGroupState/400, InvalidCacheClusterStateFault: 400, ...}.

In all four, the group/datastore/cluster/snapshot ids, endpoints, ports, AZs, ARN accounts, request ids and timestamps in the recorded bodies are per-run values and are not part of the requirement; the HTTP statuses, the error codes, the message templates and whether the call is refused at all are.

## Steps to Reproduce
Boot the emulator from this checkout and replay suite simparity-behavioral-aws-v1, then:

Cause 1 (elasticache.delete-replication-group-snapshotting-state-blocked): CreateCacheSubnetGroup over a throwaway VPC/subnet; CreateReplicationGroup(ReplicationGroupId=<rg>, Engine='redis', CacheNodeType='cache.t3.micro', NumCacheClusters=1, CacheSubnetGroupName=<sng>); wait Status 'available'; take <member> = ReplicationGroups[0].MemberClusters[0]; CreateSnapshot(CacheClusterId=<member>, SnapshotName=<snap>) and wait until DescribeSnapshots reports it (in progress). Now DeleteReplicationGroup(ReplicationGroupId=<rg>): expect HTTP 400 / InvalidReplicationGroupState / 'Cache cluster <member> is not in a valid state to be deleted.' and DescribeReplicationGroups(<rg>) still returning one group. Then wait for the snapshot to reach 'available' and confirm the identical delete is accepted.

Cause 2 (elasticache.global-replication-group-secondary-lifecycle): create a primary replication group (cache.m5.large, EngineVersion 7.1, AutomaticFailoverEnabled) in region A, CreateGlobalReplicationGroup from it, then CreateReplicationGroup in region B with GlobalReplicationGroupId=<global-id> as the secondary; confirm DescribeGlobalReplicationGroups(ShowMemberInfo=True) lists both with Roles PRIMARY/SECONDARY. Call DeleteGlobalReplicationGroup(GlobalReplicationGroupId=<global-id>, RetainPrimaryReplicationGroup=True): expect HTTP 400 / InvalidGlobalReplicationGroupState with message 'Cannot delete a global replication group in creating state' or '... in modifying state'; observe the emulator's 'Global Replication Group <global-id> still has secondary members: disassociate them before deleting it.'

Cause 3 (elasticache.replication-group-migration-lifecycle): CreateReplicationGroup(<rg>, Engine='redis', NumCacheClusters=2, AutomaticFailoverEnabled=True, CacheNodeType='cache.t3.micro'); wait 'available'; StartMigration(ReplicationGroupId=<rg>, CustomerNodeEndpointList=[{'Address':'203.0.113.10','Port':6379}]); then call StartMigration again with a different endpoint: expect HTTP 400 / Error.Code 'InvalidReplicationGroupState' / 'Replication group must be in available or migrating status to start migration.'; observe Error.Code 'ReplicationGroupAlreadyUnderMigrationFault'.

Cause 4 (elasticache.test-failover-state-gating): CreateReplicationGroup(<rg>, Engine='redis', NumCacheClusters=2, AutomaticFailoverEnabled=True); wait 'available' with 2 NodeGroupMembers; call TestFailover(ReplicationGroupId=<rg>, NodeGroupId='9999'): expect HTTP 404 / NodeGroupNotFoundFault / 'Node group 9999 was not found for replication group <rg>' and the group still 'available'; observe a 200. Then confirm the real TestFailover on the group's own NodeGroupId is accepted and an immediate second one is refused TestFailoverNotAvailableFault 'Test failover already in progress'.

Re-replay: elasticache.delete-replication-group-snapshotting-state-blocked, elasticache.global-replication-group-secondary-lifecycle, elasticache.replication-group-migration-lifecycle, elasticache.test-failover-state-gating.
