Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: e9bdb54e29edc7be24872edbe14353da7d005b9c

# ApplyPendingMaintenanceAction performs the status gate's prerequisite but never asks the gate, so it writes to a cluster whose status the crate's own rule says does not admit the call

_Filed: 2026-12-06T09:26:08Z_
_Operation: ApplyPendingMaintenanceAction | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `e9bdb54e29edc7be24872edbe14353da7d005b9c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`state::ensure_modifiable` is this crate's one status gate for a call that acts on a cluster and models `ConflictException`; its doc states the rule and states the prerequisite: call `ClusterRecord::settle_unless_in_flight` first, then ask the gate.

`ApplyPendingMaintenanceAction` does the first half and skips the second. Its handler calls `record.settle_unless_in_flight()` — the ACTING settle, with its own comment declaring "this call acts on the cluster" — and then goes straight on to mutate the cluster record (`opt_in.apply_to(detail)` writes `optInStatus` and `currentApplyDate` onto the stored action) without ever asking `ensure_modifiable`. Its two sibling acting calls, `UpdateCluster` and `CreateClusterSnapshot`, call the identical pair in the identical place and are refused `ConflictException` (409) on a cluster that is `CREATING`, `UPDATING`, `STOPPING` or `STOPPED`.

The consequence is that the opt-in write lands on a cluster in any status at all, and the `ConflictException` the model declares for this operation is unreachable: the handler constructs only `ValidationException`, `ResourceNotFoundException` and `InternalServerException`. Either the gate belongs here (as the helper's own rule sentence says) or the `settle_unless_in_flight()` call is the wrong settle for a call that makes no status judgement — as written the two halves contradict each other.

## Evidence

The rule and its prerequisite — `services/.../src/state.rs:1227-1245`:
```
1227 /// Refuse an operation on a cluster whose status does not admit one, for every call that
1228 /// ACTS on the cluster and models `ConflictException` — a modification of it
1229 /// (`UpdateCluster`) and a snapshot taken of it (`CreateClusterSnapshot`).
...
1241 /// Call [`ClusterRecord::settle_unless_in_flight`] first, so a cluster whose change is no
1242 /// longer in flight is judged by the status it is owed and not by the one it was left in.
...
1245 pub fn ensure_modifiable(record: &ClusterRecord) -> Result<(), ConflictException> {
```

The prerequisite performed and the gate skipped — `services/.../src/ops/apply_pending_maintenance_action.rs:333-368`:
```
333         // Completes the transition of the cluster being addressed once the change it was
334         // carrying is no longer in flight; this call acts on the cluster, so it is the
335         // status the cluster is owed that it reports and opts in on.
336         record.settle_unless_in_flight();
...
344         state::validate_apply_action("applyAction", &input.apply_action)
...
368         opt_in.apply_to(detail);
```
(no `ensure_modifiable` anywhere in the file)

Both sibling acting calls pair them — `services/.../src/ops/update_cluster.rs:269-275`:
```
269         record.settle_unless_in_flight();
...
275         state::ensure_modifiable(record).map_err(UpdateClusterErrorModeled::ConflictException)?;
```
and `services/.../src/ops/create_cluster_snapshot.rs:196-202`:
```
196         cluster.settle_unless_in_flight();
...
201         state::ensure_modifiable(cluster)
202             .map_err(CreateClusterSnapshotErrorModeled::ConflictException)?;
```

The operation does model the refusal it can never answer — `services/.../OPERATIONS.md:31`: "**Errors:** `AccessDeniedException (HTTP 403)`, `ConflictException (HTTP 409)`, ..." and `services/.../src/ops/apply_pending_maintenance_action.rs` declares `ConflictException(ConflictException)` on `ApplyPendingMaintenanceActionErrorModeled` while constructing it nowhere.

Test coverage: `tests/all/pending_maintenance_opt_in.rs:20-23` seeds the pending action straight onto the cluster record through the shared engine and then drives the operation over HTTP, so the path is reachable in the repo's own harness; no suite exercises the opt-in against a non-`ACTIVE` cluster.

## Steps to Reproduce

1. Build the emulator with one cluster, as `tests/all/pending_maintenance_opt_in.rs` does: `POST /cluster` then one `GET /cluster/{clusterArn}` so the mint settles to `ACTIVE`.
2. Write a `PendingMaintenanceActionDetails { action: "ENGINE_UPDATE", .. }` onto that cluster's `pending_maintenance_actions` through the shared engine store (the same seeding the suite above uses).
3. Call `POST /cluster/{clusterArn}/stop` — the cluster is now `STOPPING` with its change in flight, and `STOPPED` once settled.
4. Immediately call `POST /pending-action` with `{resourceArn: <clusterArn>, applyAction: "ENGINE_UPDATE", optInType: "IMMEDIATE"}`.
5. Observe HTTP 200 and the opt-in recorded on the stored action. Now run the same sequence substituting `PUT /cluster/{clusterArn}` (UpdateCluster) or `POST /cluster-snapshot` (CreateClusterSnapshot) for step 4 and observe HTTP 409 `ConflictException` / `Can't perform operation on cluster as it's in use` — the gate the sibling acting calls apply.
