Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: acb5931046a91347d9546f073a6600ef7cb0f985

# The source snapshot is not re-resolved in the critical section that inserts, so a restore overlapping a snapshot delete answers 200 instead of 404

_Filed: 2026-12-01T20:12:06Z_
_Operation: RestoreClusterFromSnapshot | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `acb5931046a91347d9546f073a6600ef7cb0f985`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`RestoreClusterFromSnapshot` reads everything the restored cluster inherits from the source snapshot under a FIRST store lock, drops that lock to open the cluster's data-plane socket (`open_cluster_plane(..).await`), then takes a SECOND lock to insert the cluster. In that second critical section it re-judges exactly two of the three facts it read under the first one — the cluster-count quota and the cluster-name index — but NOT the existence of the snapshot the request named.

The handler's own comment in that second block claims the opposite: that "every value read before it was dropped is judged again here, in the same critical section that inserts". `DeleteClusterSnapshot` runs start to finish under one lock and awaits nothing (src/ops/delete_cluster_snapshot.rs:158-166), so it fits entirely inside the restore's lock gap. The result is that a `DeleteClusterSnapshot` of the very snapshot a restore is reading lets the restore go on to mint a cluster from a snapshot that no longer exists, answering HTTP 200 — where the same two calls in sequence answer the snapshot not-found refusal the handler itself raises at src/ops/restore_cluster_from_snapshot.rs:222-232 (HTTP 404 `ResourceNotFoundException`). A documented refusal is turned into a success, and the store is left holding a cluster whose source snapshot was deleted before the cluster existed.

This is the same "read in one critical section, acted on in a later one" shape this crate's own test suite states as a rule for the quota it bounds the same way (tests/all/restore_cluster_capacity_guard.rs:12-14), and the quota and the name were already brought under the inserting lock for exactly that reason; the snapshot read was left behind.

## Evidence

The snapshot is resolved and everything it contributes is cloned under the FIRST lock — src/ops/restore_cluster_from_snapshot.rs:217-242:
```
        let (source, admin_user_name, snapshot_kms_key_id, snapshot_subnet_ids, snapshot_vpc_security_group_ids) = {
            let mut guard = store.lock();
            // The snapshot being restored is resolved FIRST, so a request naming a snapshot
            // that does not exist is the snapshot not-found refusal rather than a name or
            // quota refusal. Everything the restored cluster inherits is taken here.
            let Some(snapshot) = guard.snapshots.get_mut(&input.snapshot_arn) else {
                return Err(
                    RestoreClusterFromSnapshotErrorModeled::ResourceNotFoundException(
                        state::not_found(
                            state::ResourceKind::ClusterSnapshot,
                            &input.snapshot_arn,
                        ),
                    )
                    .into(),
                );
            };
```

The lock is then dropped for the socket — src/ops/restore_cluster_from_snapshot.rs:214-216 and 266-274:
```
        // What the restored cluster inherits is read under this guard, which is released
        // before the socket below is opened: opening one is asynchronous and this service
        // holds its store across no await.
...
        let opened = state::cluster_data_plane::open_cluster_plane(
            &*self.engine,
...
        .await;
```

The SECOND critical section — the comment's claim, and the two things it actually re-judges — src/ops/restore_cluster_from_snapshot.rs:290-301:
```
        let cluster = {
            let mut guard = store.lock();
            // The lock was released while the socket was opened, so every value read before
            // it was dropped is judged again here, in the same critical section that
            // inserts: the count the cap bounds and the name index are both read again, so
            // a restore that overlapped another cannot act on a count or a name that has
            // moved since. The cap is asked in the order `CreateCluster` asks it in, before
            // the name, so a sequential restore and a racing one meet the same refusal.
            // Returning here drops the plane opened above unused, which closes the port.
            state::ensure_cluster_capacity(guard.clusters.len())
                .map_err(RestoreClusterFromSnapshotErrorModeled::ServiceQuotaExceededException)?;
            name_is_free(&guard, &cluster_name, &input.cluster_name)?;
```
There is no second `guard.snapshots.get(&input.snapshot_arn)` anywhere in that block: the record built at src/ops/restore_cluster_from_snapshot.rs:305-336 uses the values cloned before the gap (`source.admin_user_password`, `source.auth_type`, `source.shard_count`, `snapshot_kms_key_id`, `snapshot_subnet_ids`, `snapshot_vpc_security_group_ids`) and the cluster is inserted at line 345 (`guard.clusters.insert(cluster_arn.clone(), record);`).

The delete that fits in the gap holds the lock for its whole run and awaits nothing — src/ops/delete_cluster_snapshot.rs:158-166:
```
        let mut guard = store.lock();
        let Some(mut record) = guard.snapshots.remove(&input.snapshot_arn) else {
...
        guard.snapshot_names.remove(&record.snapshot_name);
        drop(guard);
```

The crate's own statement of the rule this breaks — tests/all/restore_cluster_capacity_guard.rs:6-14:
```
//! The rule these suites assert: **a quota that bounds how many records this service
//! holds is judged in the same critical section that writes the record, ...
//! A quota read in one critical section and acted on in a later one is no bound at all:
//! two calls that interleave between the two both read the same count, both pass, and both
//! write.
```

Test coverage today: tests/all/restore_cluster_capacity_guard.rs overlaps mint calls with `tokio::join!` (lines 283-320, "`tokio::join!` drives its arms on one task, so each call runs up to its first await") and covers only the quota and the name across the gap; no suite overlaps a restore with a `DeleteClusterSnapshot` of its source. tests/all/maintenance_and_restore.rs exercises only sequential restores.

## Steps to Reproduce

1. CreateCluster(clusterName='restoresrc', authType='PLAIN_TEXT', adminUserName='admin', adminUserPassword='Secret123!', shardCapacity=2, shardCount=1) and note clusterArn.
2. GetCluster(clusterArn) once so the create settles to ACTIVE.
3. CreateClusterSnapshot(clusterArn=<arn>, snapshotName='restore-source') and note snapshotArn.
4. Using the `tokio::join!` harness pattern of tests/all/restore_cluster_capacity_guard.rs:283-320, issue these two calls so they overlap on one task: arm A = POST /cluster-snapshot/<snapshotArn>/restore with body {"clusterName":"restored"}, arm B = DELETE /cluster-snapshot/<snapshotArn>. Arm A runs up to its first await (the socket opened in open_cluster_plane) with the snapshot already resolved; arm B then removes the snapshot entirely under its own lock; arm A resumes and inserts.
5. Observe arm B answers 200 (the snapshot is gone) AND arm A answers 200 with a restored cluster. Expected: the restore meets the snapshot not-found refusal the handler raises at src/ops/restore_cluster_from_snapshot.rs:222-232 — HTTP 404 ResourceNotFoundException, message 'Unable to find the snapshot' — exactly as it does when the same two calls run in sequence (DeleteClusterSnapshot, then the restore).
6. Confirm the divergence sequentially: DELETE /cluster-snapshot/<snapshotArn>, then POST /cluster-snapshot/<snapshotArn>/restore -> 404; and confirm the overlapped run left a cluster in ListClusters whose source snapshot never existed when it was minted.
