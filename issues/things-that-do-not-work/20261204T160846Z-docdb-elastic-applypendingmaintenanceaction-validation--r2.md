Issue-Severity: MEDIUM
Issue-Gap-Class: validation
Issue-Commit: 27ee59c4e1e67e5cf3abdb79f536d6b2faf999be

# ApplyPendingMaintenanceAction settles the cluster as an acting call but asks no status gate, so an opt-in is written to a STOPPED or in-flight cluster

_Filed: 2026-12-04T16:08:46Z_
_Operation: ApplyPendingMaintenanceAction | Class: validation_

> _Note: this issue was identified against the code base at commit `27ee59c4e1e67e5cf3abdb79f536d6b2faf999be`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

Every other operation of this crate that ACTS on a stored cluster does two things before it writes: it materialises the transition the clock owes the record (`ClusterRecord::settle_unless_in_flight`) and then asks that cluster's status gate — `UpdateCluster` -> `ensure_modifiable`, `CreateClusterSnapshot` -> `ensure_modifiable`, `StopCluster` -> `ensure_available`, `StartCluster` -> `ensure_startable`, `DeleteCluster` -> `ensure_deletable`.

`ApplyPendingMaintenanceAction` does the FIRST half only. Its own comment declares it an acting call ("this call acts on the cluster") and it calls `settle_unless_in_flight`, but no `ensure_*` appears anywhere in the file: the handler goes straight from the settle to `opt_in.apply_to(detail)`, which writes `optInStatus` and `currentApplyDate` onto the cluster's own record. So an opt-in is recorded on a cluster that is STOPPED, STOPPING, STARTING, CREATING or UPDATING — i.e. on a cluster whose change is still in flight, which is exactly the state the crate's whole in-flight design exists to serialise, and on a stopped cluster that this same crate refuses to update (409), snapshot (409), start (400) or delete (400).

The operation models `ConflictException` (HTTP 409, "There was an access conflict"), which is the refusal `ensure_modifiable` builds, so the error channel for the gate is already there and already worded (`state::CLUSTER_IN_USE`). This is the same defect that was filed and fixed for `CreateClusterSnapshot` (20261127T174717Z-docdb-elastic-createclustersnapshot-validation, "CreateClusterSnapshot is the only cluster-acting operation with no settle and no cluster-status gate"); that fix added both halves there and left this handler with the settle alone.

This is NOT the already-filed `applyAction`/`applyOn` value-domain gap (fixed), not the resourceArn-ordering gap (open trace issues), and not the UNDO_OPT_IN/override semantics (open): those are all about the REQUEST's members. This one is about the cluster's STATE.

## Evidence

The crate states the rule for the gate — src/state.rs:1160-1162 (doc of `ensure_modifiable`, defined at src/state.rs:1178):
```
/// Refuse an operation on a cluster whose status does not admit one, for every call that
/// ACTS on the cluster and models `ConflictException` — a modification of it
/// (`UpdateCluster`) and a snapshot taken of it (`CreateClusterSnapshot`).
```
and src/state.rs:287-293 (doc of `settle_unless_in_flight`, the half this handler DOES call):
```
    /// Materialise the transition for a call that ACTS on this cluster, once the change
    /// it carries is no longer in flight.
    ///
    /// A cluster carries one change at a time, so until then the transient status is what
    /// such a call is answered from — the state refusal [`ensure_modifiable`],
    /// [`ensure_available`], [`ensure_startable`] and [`ensure_deletable`] state
    /// ([`SETTLE_AFTER`]).
```

This handler declares itself an acting call and then asks no refusal — src/ops/apply_pending_maintenance_action.rs:317-320:
```
        // Completes the transition of the cluster being addressed once the change it was
        // carrying is no longer in flight; this call acts on the cluster, so it is the
        // status the cluster is owed that it reports and opts in on.
        record.settle_unless_in_flight();
```
and the very next state-touching line is the WRITE — src/ops/apply_pending_maintenance_action.rs:349-352:
```
        // Recorded on the action unless the action's own published dates make this
        // request a no-op; either way what this call answers is the action as it stands
        // afterwards, which is what the readers report too.
        opt_in.apply_to(detail);
```
(`grep -n "ensure_" src/ops/apply_pending_maintenance_action.rs` finds nothing.)

The five siblings pair the settle with a gate:
- src/ops/update_cluster.rs:269-275 — `record.settle_unless_in_flight();` … `state::ensure_modifiable(record).map_err(UpdateClusterErrorModeled::ConflictException)?;`
- src/ops/create_cluster_snapshot.rs:196-202 — `cluster.settle_unless_in_flight();` … `state::ensure_modifiable(cluster).map_err(CreateClusterSnapshotErrorModeled::ConflictException)?;`
- src/ops/stop_cluster.rs:165-170 — `record.settle_unless_in_flight();` … `state::ensure_available(record, "stopped")…?;`
- src/ops/start_cluster.rs:163-167 — `record.settle_unless_in_flight();` … `state::ensure_startable(record)…?;`
- src/ops/delete_cluster.rs:172-176 — `record.settle_unless_in_flight();` … `state::ensure_deletable(record)…?;`

The modelled error channel for the gate exists on this operation — OPERATIONS.md:31: `Errors: AccessDeniedException (HTTP 403), ConflictException (HTTP 409), …` (smithy_query(query="operation", operation="ApplyPendingMaintenanceAction"): `{"shape": "ConflictException", "errorKind": "client", "httpError": 409}`), and the sentence is already written once in src/state.rs:1158: `pub const CLUSTER_IN_USE: &str = "Can't perform operation on cluster as it's in use";`.

Test coverage: every suite that opts in does so against a cluster that is owed ACTIVE, so adding the gate leaves them green — tests/all/pending_maintenance_opt_in.rs:130-147 and tests/all/maintenance_and_restore.rs:362 create the cluster and opt in immediately (the mint transition is due at once, src/state.rs:562-564 `mint_in_flight_until()` is `Instant::now()`, so the handler's own `settle_unless_in_flight` settles it to ACTIVE), and tests/all/maintenance_action_value_domains.rs / tests/all/missing_resource_precedes_member_value_domains.rs:358-378 exercise the member refusals against such a cluster. No suite opts in on a stopped cluster or on one whose change is in flight.

## Steps to Reproduce

1. POST /cluster with a valid minimal body -> 200; note `clusterArn`.
2. GET /cluster/{clusterArn} once so the create settles to ACTIVE.
3. Write a pending action onto the cluster's record the way this crate's own suites do (tests/all/pending_maintenance_opt_in.rs:152-164 `schedule(...)`), e.g. one `PendingMaintenanceActionDetails { action: "OS_UPDATE", .. }` with no published dates.
4. POST /cluster/{clusterArn}/stop -> 200 (STOPPING); GET /cluster/{clusterArn} -> STOPPED.
5. Confirm the cluster is gated for every other acting operation: PUT /cluster/{clusterArn} -> 409 "Can't perform operation on cluster as it's in use"; POST /cluster-snapshot -> 409; DELETE /cluster/{clusterArn} -> 400 "Can't delete the cluster because it is in STOPPED state."
6. POST /pending-action with {"resourceArn": <arn>, "applyAction": "OS_UPDATE", "optInType": "IMMEDIATE"} -> 200, and the opt-in is persisted: GET /pending-action/{clusterArn} reports `optInStatus: IMMEDIATE` with a `currentApplyDate` on the STOPPED cluster. Expected: the access conflict this operation models (409 ConflictException, `Can't perform operation on cluster as it's in use`), with nothing written.
7. Repeat with the opt-in sent immediately after POST /cluster/{clusterArn}/stop (before any reporting read): the cluster is still STOPPING with its change in flight, and the opt-in is still accepted and written.
