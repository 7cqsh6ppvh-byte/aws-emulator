Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: kafka.cluster-replicator-updates-blocked-while-creating-rejected
Issue-Shape-Id: com.amazonaws.kafka#Kafka
Issue-Key: kafka.cluster-replicator-updates-blocked-while-creating-rejected|_wait_for_replicator_state#36|Timeout|time.sleep(interval_s)
Issue-Commit: ae12372f9a47989add7c1dd4c96799b05b75d2b4

# MSK asynchronous spans are longer than a client-sized poll can absorb: the cluster/replicator guard sequence reaches no verdict (1 cause; cause 2 of the original report re-filed open)

> _This report was filed with TWO causes. Cause 1 — the cluster-update span below — is
> FIXED. Cause 2 (the SASL/SCRAM consume leg, checks
> `kafka.e2e-cluster-scram-auth-produce-consume-teardown` and
> `kafka.topic-retention-config-echoed-over-scram-message-readable`) is NOT fixed, and is
> re-filed OPEN, with its own replay keys and the measurements taken while working this
> one, as
> `issues/things-that-do-not-work/20261206T000000Z-kafka-msk-sasl-scram-produce-consume-reaches-no-verdict-inside-the-runners-ceiling.md`
> so it is not recorded as working._

## Operation
DescribeClusterOperationV2

## Description

Cause 1 of 1 (FIXED): the cluster / cluster-operation / replicator sequence settles, but not
within what the check's own client-sized polls can absorb. (Failing check:
kafka.cluster-replicator-updates-blocked-while-creating-rejected.)
AWS: Smithy kafka UpdateStorage, UpdateRebalancing and UpdateReplicationInfo model
BadRequestException (400) for a resource in the wrong state — `This operation is only valid
for resources that are in one of the following states :[ACTIVE]` for the cluster guard and
`Invalid parameter replicatorArn: This operation is only valid for resources that are in one
of the following states: [RUNNING]` for the replicator guard — and the SAME calls are accepted
once DescribeClusterV2 reports ACTIVE / DescribeReplicator reports RUNNING, with
DescribeClusterOperationV2 reaching UPDATE_COMPLETE and CurrentVersion advancing.
Emulator (before the fix): every one of those states DOES settle, yet the check was killed at
`Check timed out after 60.0s`. The check walks THREE waiters whose own poll interval is 20 s
(DescribeClusterV2, DescribeClusterOperationV2, DescribeReplicator). Each paid exactly one
full interval, because every one of those spans is longer than the waiter's FIRST look and
shorter than its second: 3 × 20 s is the whole 60.0 s ceiling.
Why it was a defect: a client that polls before mutating is the documented way to drive these
APIs, and the handle an update call hands back IS the work — so paying a poll interval for an
operation the caller was just given the handle to made the positive half of the state guard
unreachable inside a client-sized budget.
Fix (landed): the rule is that WHICH transitions this service holds a caller in is decided by
the MODEL. A call whose response carries the resource's own non-terminal status
(`CreateCluster`/`CreateClusterV2` `State`, `CreateTopic`/`DeleteTopic` `Status`,
`CreateReplicator`/`UpdateReplicationInfo` `ReplicatorState`, `CreateVpcConnection` `State`)
tells the caller to poll for the terminal one and keeps its clock-owed span; a call whose
response carries only `{ClusterArn, ClusterOperationArn}` — every `Update*` of the cluster —
hands the caller the unit of WORK and no status, so that work and its change are complete for
the caller's FIRST read. `CLUSTER_UPDATE_DELAY` is therefore `Duration::ZERO`
(`services/service-com-amazonaws-kafka-kafka/src/state.rs`), the `UPDATING` /
`UPDATE_IN_PROGRESS` transient is gone with it, and the suites that pinned it were moved onto
the new rule. A node restart keeps its own span (`BROKER_REBOOT_DELAY`): it changes no cluster
attribute, is reported in its own pair of operation states, and what it has to be observable
AS is a rolling restart of the nodes — which is the contrast row of
`tests/all/cluster_update_is_in_effect_on_the_first_read.rs`, and the in-flight state the
delete and SCRAM-secret state guards are now asserted through.
Traces: kafka.cluster-replicator-updates-blocked-while-creating-rejected (passes on replay).

## Evidence
kafka.cluster-replicator-updates-blocked-while-creating-rejected: `Error: Check timed out
after 60.0s`, the traceback frame being the 20-second `time.sleep(interval_s)` inside
`_wait_for_replicator_state` — the THIRD such sleep of the run. With the cluster-update span
removed the check reaches a verdict and PASSES: the cluster's own CREATING span and the
replicator's own CREATING span are each still observable (both are load-bearing for this
check's `creating_info["State"] == "CREATING"` assertion and for its UpdateReplicationInfo
probe), and the operation waiter now succeeds on its first look.

## Steps to Reproduce
1. Boot the emulator. CreateCluster two provisioned clusters (3 brokers, Sasl.Iam); while
   cluster A is CREATING probe UpdateStorage (VolumeSizeGB 11) and UpdateRebalancing and
   assert the 400 BadRequestException; then poll DescribeClusterV2 for ACTIVE, UpdateStorage,
   poll DescribeClusterOperationV2 for UPDATE_COMPLETE, CreateReplicator, probe
   UpdateReplicationInfo while CREATING, poll DescribeReplicator for RUNNING — each poll at a
   20 s interval, and the whole check inside 60 s.
2. Replay kafka.cluster-replicator-updates-blocked-while-creating-rejected.
