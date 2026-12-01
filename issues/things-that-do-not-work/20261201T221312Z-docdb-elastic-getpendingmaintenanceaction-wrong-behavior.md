Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 22e2634f8e42df56deb5db392d98feb9d1e3b5ca

# The pending-maintenance reads are the only cluster-reporting handlers that do not materialise the clock-due transition, so a following StartCluster is refused where GetCluster would have allowed it

_Filed: 2026-12-01T22:13:12Z_
_Operation: GetPendingMaintenanceAction | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `22e2634f8e42df56deb5db392d98feb9d1e3b5ca`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`state.rs` states the rule once: a transition's settled status is owed from the moment the call that started it answered, so a call that only REPORTS the resource materialises it however soon it looks (`ClusterRecord::settle_reported`). Every other reporting handler of this crate does that — GetCluster, GetClusterSnapshot, ListClusters, ListClusterSnapshots, and even the data plane's own `cluster_facts`. `GetPendingMaintenanceAction` (and `ListPendingMaintenanceActions`) read the cluster record immutably and skip it.

Because the acting operations only settle once the in-flight instant has passed (`settle_unless_in_flight`), the missing materialisation is observable on the NEXT call: after StopCluster, a client that looks through GetPendingMaintenanceAction and then calls StartCluster is refused with `ValidationException` ("Can't start the cluster as it's currently in state unavailable for starting.") because the record is still STOPPING, while the identical sequence through GetCluster settles the record to STOPPED and the start succeeds. The same divergence applies to a following StopCluster/UpdateCluster, which meet `ensure_available`/`ensure_modifiable` on a transient status the clock had already made due. Which read a client happens to make must not decide whether its next lifecycle call is accepted.

## Evidence

The rule, src/state.rs:39-43:
```
/// It is NOT how long the transient status is withheld from a call that only REPORTS the
/// resource: the settled status is owed from the moment the call that started the change
/// answers, so a reporting operation materialises it however soon it looks
/// ([`ClusterRecord::settle_reported`]). The emulator never sleeps for either — the
/// instant is stored on the record.
```
and src/state.rs:312-316:
```
    pub fn settle_reported(&mut self) {
        if self.change_in_flight_until.is_some() {
            self.apply_settled();
        }
    }
```
The sibling reporting handler does it — src/ops/get_cluster.rs:159-163:
```
        // Reporting only: this completes the move the clock owed the cluster from the
        // moment the call that started it answered, so the first read after a stop, a
        // start, a change or a create reports the settled cluster.
        record.settle_reported();
```
(and src/ops/list_clusters.rs:191, src/ops/get_cluster_snapshot.rs:163, src/ops/list_cluster_snapshots.rs:226, src/state/cluster_data_plane.rs:345 `record.settle_reported();`).

This handler does not — src/ops/get_pending_maintenance_action.rs:154-165:
```
        // Reporting only, so nothing here writes. A pending maintenance action belongs
        // to a cluster, so an ARN no cluster carries is the cluster not-found refusal;
        ...
        let guard = store.lock();
        let Some(record) = guard.clusters.get(&input.resource_arn) else {
```
(the same in src/ops/list_pending_maintenance_actions.rs:177 `for (cluster_arn, record) in guard.clusters.range(...)`).

The consequence is in src/state.rs:1219-1222, asked after `settle_unless_in_flight` only:
```
pub fn ensure_startable(record: &ClusterRecord) -> Result<(), ValidationException> {
    if record.status == STATUS_STOPPED {
        return Ok(());
    }
```
Test coverage: tests/all/cluster_delete_state_gate.rs:491 `starting_a_stopped_cluster_lets_it_be_deleted_again` and tests/all/stop_reject_restart_update_flow.rs:214 both reach the settled status through GetCluster/ListClusters, so the pending-maintenance read is never the intervening look.

## Steps to Reproduce

1. CreateCluster, then GetCluster until status is ACTIVE.
2. POST /cluster/{clusterArn}/stop — the response reports STOPPING.
3. Immediately GET /pending-action/{clusterArn}: 200 with an empty pendingMaintenanceActionDetails list, and the cluster record is left STOPPING with its change still in flight.
4. Immediately POST /cluster/{clusterArn}/start: refused HTTP 400 ValidationException "Can't start the cluster as it's currently in state unavailable for starting."
5. Repeat steps 1-2, but GET /cluster/{clusterArn} instead of the pending-action read, then POST .../start: the start is accepted. The only difference is which reporting operation looked.
