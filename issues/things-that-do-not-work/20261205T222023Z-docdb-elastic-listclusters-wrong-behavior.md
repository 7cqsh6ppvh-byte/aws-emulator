Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: bfda93bdd41c83d889181f0808b52ac9000ec062

# ListClusters leaves the boundary cluster it visits to mint the cursor unsettled, so which read a client made decides whether its next lifecycle call is refused

_Filed: 2026-12-05T22:20:23Z_
_Operation: ListClusters | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `bfda93bdd41c83d889181f0808b52ac9000ec062`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The crate states one rule for every operation that only REPORTS a cluster: it materialises, on every record its walk LOOKS AT, the status transition the clock has already owed that record, "so which read a client happens to make never decides what status its next call meets". `ListPendingMaintenanceActions` implements exactly that — it calls `record.settle_reported()` BEFORE it decides whether the record contributes an entry and before it decides the page is full, so every cluster its walk touches is left settled.

`ListClusters` walks the same `clusters` map and does the opposite at one record: it tests the page-size bound FIRST and `break`s, reading that record's key to mint the `nextToken`, and only then calls `record.settle_reported()` on the records it actually pushes. The boundary cluster is therefore visited (its ARN is read and hex-encoded into the cursor) but left carrying its in-flight change.

That is observable, because `settle_reported()` and `settle_unless_in_flight()` are NOT the same predicate: `settle_unless_in_flight()` only settles once `Instant::now() >= change_in_flight_until`, while `settle_reported()` settles unconditionally. So for the boundary cluster of a page, a lifecycle call arriving inside the `SETTLE_AFTER` window is judged on the TRANSIENT status (`STOPPING`, `STARTING`, `UPDATING`) and refused by `ensure_startable` / `ensure_available` / `ensure_deletable` / `ensure_modifiable` — whereas the very same sequence with `ListPendingMaintenanceActions` (or `GetCluster`) in place of `ListClusters` is accepted. Which read the client happened to make decided what status its next call met, which is the one thing the rule says never happens.

## Evidence

The rule the crate states about itself, in the sibling listing `src/ops/list_pending_maintenance_actions.rs:181-189` — settle FIRST, decide the entry and the page afterwards:

            // Reporting only, and the only write this call makes: every cluster this walk
            // looks at has the move the clock owed it completed, exactly as the other
            // reads of a cluster do, so which read a client happens to make never decides
            // what status its next call meets. It is done before the entry is decided,
            // because a cluster with nothing pending is looked at just the same.
            record.settle_reported();
            if record.pending_maintenance_actions.is_empty() {
                continue;
            }
            if resource_pending_maintenance_actions.len() == page_size {

and `tests/all/reporting_reads_settle_the_cluster.rs:5-12` states it as the suite's rule:

//! The rule these suites assert: **an operation that only REPORTS a cluster completes,
//! on every record it looks at, the status transition that record has been owed since
//! the call that started it answered** — the settled status is owed whether or not
//! anybody looked — **so which reporting call a client happens to make never decides
//! what status the next call it makes meets.**

The other side — `src/ops/list_clusters.rs:175-193` — visits the boundary record to mint the cursor and settles only the records it pushes:

        // Only the records on the page being returned are visited, so the work done
        // (and the lock held) is bounded by the page size rather than by the store.
        for (cluster_arn, record) in guard
            .clusters
            .range_mut((first, std::ops::Bound::Unbounded))
        {
            if clusters.len() == page_size {
                next_token = Some(state::encode_page_token(
                    state::CLUSTERS_PAGE_TOKEN_TAG,
                    cluster_arn,
                ));
                break;
            }
            // Reporting only: materialise the move the clock owed this cluster from the
            // moment the call that started it answered, so the listing and `GetCluster`
            // report the same settled status.
            record.settle_reported();
            clusters.push(record.as_cluster_in_list());
        }

Why the omission is observable rather than cosmetic — the two settle predicates differ, `src/state.rs:309-331`:

    pub fn settle_unless_in_flight(&mut self) {
        if self
            .change_in_flight_until
            .is_some_and(|until| Instant::now() >= until)
        {
            self.apply_settled();
        }
    }
    ...
    pub fn settle_reported(&mut self) {
        if self.change_in_flight_until.is_some() {
            self.apply_settled();
        }
    }

and the gate a following lifecycle call then meets, `src/state.rs:1246-1254`:

    pub fn ensure_startable(record: &ClusterRecord) -> Result<(), ValidationException> {
        if record.status == STATUS_STOPPED {
            return Ok(());
        }
        Err(ValidationException {
            message: "Can't start the cluster as it's currently in state unavailable for starting."
                .to_string(),
        })

with `StartCluster` reaching it only after the weaker predicate, `src/ops/start_cluster.rs:163-167`:

        record.settle_unless_in_flight();
        ...
        state::ensure_startable(record).map_err(StartClusterErrorModeled::ValidationException)?;

Test coverage: `tests/all/reporting_reads_settle_the_cluster.rs` asserts the rule for `ListClusters`, but only with a single cluster and the default page size (`DEFAULT_PAGE_SIZE = 100`, `src/state.rs:762`), so the page boundary is never crossed; `tests/all/pagination_cursor_rule.rs:245-254` and `tests/all/cluster_lifecycle.rs:554-625` do walk `/clusters?maxResults=1` but assert only page contents and ordering, never the stored status of the cursor record. Nothing pins the current behaviour.

## Steps to Reproduce

1. Create two clusters (POST /cluster) and poll GetCluster until both report ACTIVE.
2. GET /clusters?maxResults=1 and note which clusterArn is returned and that a nextToken is present; the OTHER cluster is the boundary record the cursor names — call it `second`.
3. POST /cluster/{second}/stop -> 200 with status STOPPING; `begin_transition` has set change_in_flight_until = now + SETTLE_AFTER (3 s) (src/state.rs:47, :268-287).
4. Immediately (inside the 3 s) GET /clusters?maxResults=1 again: the page carries only the first cluster and a nextToken naming `second`, so `second` was visited by the walk but `settle_reported()` was never called on it.
5. Immediately POST /cluster/{second}/start -> 400 ValidationException "Can't start the cluster as it's currently in state unavailable for starting.", because the stored record still reads STOPPING.
6. Repeat steps 1-3, then at step 4 call GET /pending-actions instead: that listing settles every cluster its walk looks at, so step 5 answers 200 with status STARTING. The only difference between the two runs is which reporting call the client made.
