Issue-Severity: LOW
Issue-Gap-Class: wrong-behavior
Issue-Commit: dd72c7944b1906ec51b08e47fe318b65e3721ab5

# ListClusterSnapshots skips the reporting settle for records its filters exclude, unlike its sibling listings

_Filed: 2026-12-06T06:14:16Z_
_Operation: ListClusterSnapshots | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `dd72c7944b1906ec51b08e47fe318b65e3721ab5`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

All three list handlers of this crate are reporting walks that materialise the clock-owed transition of every record the walk visits (`settle_reported()`), and two of them do exactly that. `ListClusterSnapshots` is the exception: it evaluates the `clusterArn` and `snapshotType` filters FIRST and `continue`s past a non-matching record, so `record.settle_reported()` is only reached for the records that end up in the page. A snapshot the filter excludes is looked at by the walk but keeps the transient status (`CREATING` / `COPYING`) and the `change_in_flight_until` marker its minting call left on it, while the identical walk in `ListPendingMaintenanceActions` deliberately settles a record BEFORE deciding whether it contributes an entry and documents why. The two walks therefore implement the same reporting rule two different ways, and whether a stored snapshot record gets settled depends on which filter a caller happened to send — the exact thing the sibling's comment says must not decide anything.

## Evidence

Sibling that settles every visited record, with the rule stated in its comment — services/service-com-amazonaws-docdbelastic-chimeradblionfishservicelambda/src/ops/list_pending_maintenance_actions.rs:181-189:
```
            // Reporting only, and the only write this call makes: every cluster this walk
            // looks at has the move the clock owed it completed, exactly as the other
            // reads of a cluster do, so which read a client happens to make never decides
            // what status its next call meets. It is done before the entry is decided,
            // because a cluster with nothing pending is looked at just the same.
            record.settle_reported();
            if record.pending_maintenance_actions.is_empty() {
                continue;
            }
```
Same pattern in services/.../src/ops/list_clusters.rs:188-192: `// Reporting only: materialise the move the clock owed this cluster ... record.settle_reported(); clusters.push(record.as_cluster_in_list());`

The handler that skips it — services/service-com-amazonaws-docdbelastic-chimeradblionfishservicelambda/src/ops/list_cluster_snapshots.rs:211-227:
```
            if input
                .cluster_arn
                .as_deref()
                .is_some_and(|wanted| wanted != record.cluster_arn)
            {
                continue;
            }
            if wanted_type
                .as_deref()
                .is_some_and(|wanted| wanted != record.snapshot_type)
            {
                continue;
            }
            // Reporting only: materialise the move the clock owed this snapshot from the
            // moment the call that started it answered.
            record.settle_reported();
```
The settle rule itself is the store's (`SnapshotRecord::settle_reported`, services/.../src/state.rs:486-490, whose doc says "the readers still go through the reporting path, so one rule paces every resource this store holds").

Test coverage of the listing as a reporting read: tests/all/snapshot_listing_is_repeatable.rs:3-10 ("`ListClusterSnapshots` reports, it does not consume") and tests/all/cluster_snapshot_listing.rs; neither exercises a record that a filter excludes while it still carries a transition.

## Steps to Reproduce

1. CreateCluster twice (clusters A and B) so two clusters exist.
2. CreateClusterSnapshot on cluster A (snapshot SA) and on cluster B (snapshot SB); each response reports status CREATING and each record is stored with `change_in_flight_until = Some(..)`.
3. Call ListClusterSnapshots?clusterArn=<A's arn> — the page contains SA, which is settled to ACTIVE in the store by src/ops/list_cluster_snapshots.rs:226.
4. SB was visited by the same `range_mut` walk but `continue`d at src/ops/list_cluster_snapshots.rs:211-217, so its stored status is left at CREATING with the in-flight marker still set — whereas the same walk in ListPendingMaintenanceActions (src/ops/list_pending_maintenance_actions.rs:186) settles every record it looks at before deciding whether it belongs in the page.
