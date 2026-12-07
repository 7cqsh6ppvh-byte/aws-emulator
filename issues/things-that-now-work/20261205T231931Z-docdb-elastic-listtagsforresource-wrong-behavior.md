Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: aa6a9223dbd7efe603614d23278af9f9819739db

# ListTagsForResource reads a cluster record without materialising the status the clock owes it

_Filed: 2026-12-05T23:19:31Z_
_Operation: ListTagsForResource | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `aa6a9223dbd7efe603614d23278af9f9819739db`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

Every other read of a cluster record in this crate materialises the transition the clock already owes that cluster (`ClusterRecord::settle_reported`) before answering, and the crate states that rule as an invariant: which read a client happens to make must never decide what status its next call meets. `ListTagsForResource` reads the SAME `ClusterRecord` (through `ComAmazonawsDocdbelasticChimeradblionfishservicelambdaState::tags_of`, which resolves the ARN against `self.clusters`) but takes the store lock immutably and never settles the record.

The result is that the outcome of a following lifecycle call depends on which read the client happened to make. After `StopCluster` the record carries `STOPPING` with `change_in_flight_until = Some(now + SETTLE_AFTER)`:

* `StopCluster` -> `GetCluster` -> `StartCluster` succeeds, because `GetCluster` ran `settle_reported()` and the record is now `STOPPED`, which `ensure_startable` admits;
* `StopCluster` -> `ListTagsForResource` -> `StartCluster` is refused with `ValidationException` "Can't start the cluster as it's currently in state unavailable for starting.", because the record is still `STOPPING` and `ensure_startable` only admits `STATUS_STOPPED`.

The same divergence applies to `DeleteCluster` (`ensure_deletable`), `UpdateCluster`/`CreateClusterSnapshot` (`ensure_modifiable`) and `StopCluster` (`ensure_available`) — all four gates are documented to be asked "after `ClusterRecord::settle_unless_in_flight`", which in a still-in-flight window only clears once some reporting read has settled the record. `ListTagsForResource` is the one read of a cluster that leaves that debt unpaid. `TagResource` and `UntagResource` reach the same record through `tags_of_mut` and skip it too.

## Evidence

The rule, stated in this crate:

`src/state.rs:362-375` — "Materialise the transition for a call that REPORTS this cluster. / The settled status is owed from the moment the call that started the transition answered ... so by the time any later call arrives the move is one this cluster was owed **whether or not anybody looked**, and a client that polls for the settled cluster converges on its FIRST poll whatever its poll interval is."

`src/ops/get_pending_maintenance_action.rs:165-169` — "// The only write a reporting call makes: it completes the move the clock owed / // this cluster from the moment the call that started it answered, **exactly as the / // other reads of a cluster do, so which read a client happens to make never decides / // what status its next call meets.** / record.settle_reported();"

`src/ops/list_pending_maintenance_actions.rs:181-186` — "// Reporting only, and the only write this call makes: every cluster this walk / // looks at has the move the clock owed it completed, exactly as the other / // reads of a cluster do, so which read a client happens to make never decides / // what status its next call meets."

Siblings that honour it: `src/ops/get_cluster.rs:162` `record.settle_reported();`, `src/ops/get_cluster_snapshot.rs:163`, `src/ops/list_clusters.rs:191`, `src/ops/list_cluster_snapshots.rs:226`, `src/ops/list_pending_maintenance_actions.rs:186`, `src/ops/get_pending_maintenance_action.rs:169`, and even the data-plane facts reader `src/state/cluster_data_plane.rs:345` `record.settle_reported();`.

The side that breaks it:

`src/ops/list_tags_for_resource.rs:152-159`:
```
        let guard = store.lock();
        let Some(tags) = guard.tags_of(&input.resource_arn) else {
```
and the record it reads, `src/state.rs:93-98`:
```
    pub fn tags_of(&self, arn: &str) -> Option<&BTreeMap<String, String>> {
        self.clusters
            .get(arn)
            .map(|cluster| &cluster.tags)
            .or_else(|| self.snapshots.get(arn).map(|snapshot| &snapshot.tags))
    }
```
No `settle_reported()` anywhere in `list_tags_for_resource.rs`, `tag_resource.rs` or `untag_resource.rs`.

The gate the unpaid debt then trips, `src/state.rs:1301-1308`:
```
pub fn ensure_startable(record: &ClusterRecord) -> Result<(), ValidationException> {
    if record.status == STATUS_STOPPED {
        return Ok(());
    }
    Err(ValidationException { message: "Can't start the cluster as it's currently in state unavailable for starting." ... })
```

Test coverage: `tests/all/reporting_reads_settle_the_cluster.rs::every_reporting_read_leaves_the_cluster_in_the_status_the_clock_owed_it` and `::the_next_lifecycle_call_is_accepted_whichever_read_looked` enumerate the reporting reads — `ListTagsForResource` is not among them. `tests/all/resource_tags.rs::listing_tags_changes_nothing_a_later_caller_sees` only pins that the TAG MAP is unchanged by a read ("two reads in a row must report the same tags"), stating no reason for withholding the owed status.

## Steps to Reproduce

1. CreateCluster(clusterName='settle-via-tags', authType='PLAIN_TEXT', adminUserName='admin', adminUserPassword='Secret123', shardCapacity=2, shardCount=1) -> note clusterArn
2. GetCluster(clusterArn) once so the mint settles to ACTIVE
3. StopCluster(clusterArn) -> 200, status STOPPING, `change_in_flight_until = now + SETTLE_AFTER` (3s)
4. Immediately GET /tags/{clusterArn} (ListTagsForResource) -> 200 with the tag map; the stored record still carries STOPPING because the handler never calls `settle_reported()`
5. Immediately StartCluster(clusterArn) -> HTTP 400 ValidationException "Can't start the cluster as it's currently in state unavailable for starting."
6. Repeat steps 1-3, but in step 4 call GetCluster(clusterArn) instead -> step 5's StartCluster now returns 200 STARTING. The only difference between the two runs is which read the client made, which the crate's own comments say must never decide the outcome.
