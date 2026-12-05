Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: a89ef7da7a46a5da165b6d57e4cccfdad89cc9ef

# The snapshot mint transition (transient status + in-flight instant) is written by hand in each snapshot handler, although the crate centralises the other end of the same transition on the record

_Filed: 2026-12-05T10:29:56Z_
_Operation: CreateClusterSnapshot | Class: maintainability_

> _Note: this issue was identified against the code base at commit `a89ef7da7a46a5da165b6d57e4cccfdad89cc9ef`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

A transition of a resource this store holds has two ends: the transient status the minting call reports, and the settled status the clock owes it. For a CLUSTER both ends go through ONE writer on the record — `ClusterRecord::begin_mint_transition` / `begin_transition_in_flight_until` set the status and the in-flight instant together, and `apply_settled` completes it — and `state.rs` states that rule about itself. For a SNAPSHOT only the settling end is centralised (`SnapshotRecord::settle_unless_in_flight` / `settle_reported` / `apply_settled`); `SnapshotRecord` has no begin-transition writer at all, so the START of a snapshot's transition is spelled out field-by-field inside each handler that mints one: the transient status in one struct field and `change_in_flight_until: Some(state::mint_in_flight_until())` in another, once in `CreateClusterSnapshot` and once in `CopyClusterSnapshot`.

That is the same rule in two places, and the two halves of it are two separate struct fields that nothing ties together: a third minting site (or an edit to one of these two) that writes the status and forgets the instant leaves a snapshot stuck in `CREATING`/`COPYING` for ever, because nothing else ever moves a snapshot's status — `apply_settled` only runs when `change_in_flight_until.is_some()`. The project has already treated exactly this pattern as a defect for the cluster side: the FIXED issue `20261130T124901Z-docdb-elastic-deletecluster-maintainability.md` is "DeleteCluster re-implements the cluster+shard status fan-out that ClusterRecord documents itself as 'the one writer of a transition'".

The fix is a `SnapshotRecord::begin_mint_transition(&mut self, status: &str)` beside the settling methods it already has, called by both handlers (and, if wanted, the delete's status write). Every response byte and every existing test stays as it is: the two sites already write exactly what such a helper would write.

## Evidence

The rule the crate states about itself, in `src/state.rs:272-287`:

    /// Start the transition a MINT owes the cluster it has just built: the transient
    /// `status` for this call's own response, and nothing serialised against it
    /// ([`mint_in_flight_until`]) ...
    pub fn begin_mint_transition(&mut self, status: &str) {
        self.begin_transition_in_flight_until(status, mint_in_flight_until());
    }

    /// The one writer of a transition: the transient status on the cluster and every
    /// shard it owns ([`write_status`](Self::write_status)), and how long the change stays
    /// in flight for a call that acts on it.
    fn begin_transition_in_flight_until(&mut self, status: &str, in_flight_until: Instant) {
        self.write_status(status);
        self.change_in_flight_until = Some(in_flight_until);
    }

and `src/state.rs:289-294`: "The one writer of a cluster's status ... Both ends of a transition go through here — the transient status ... and the settled one ([`apply_settled`](Self::apply_settled))".

COPY 1 — `src/ops/create_cluster_snapshot.rs:226-245`:

        let record = state::SnapshotRecord {
            ...
            status: state::STATUS_CREATING.to_string(),
            ...
            // Reported CREATING by this response, with ACTIVE owed from the moment it
            // answers: the next caller to look sees the snapshot settled.
            change_in_flight_until: Some(state::mint_in_flight_until()),
        };

COPY 2 — `src/ops/copy_cluster_snapshot.rs:254-277`:

        let record = state::SnapshotRecord {
            ...
            status: state::STATUS_COPYING.to_string(),
            ...
            // Reported COPYING by this response, with ACTIVE owed from the moment it
            // answers: the next caller to look sees the copy settled.
            change_in_flight_until: Some(state::mint_in_flight_until()),
        };

A third hand-written status write, `src/ops/delete_cluster_snapshot.rs:170-171`:

        record.status = state::STATUS_DELETING.to_string();
        record.change_in_flight_until = None;

where `SnapshotRecord`'s own impl (`src/state.rs:425-452`) offers only the settling half:

    pub fn settle_unless_in_flight(&mut self) { ... }
    pub fn settle_reported(&mut self) { ... }
    fn apply_settled(&mut self) {
        self.change_in_flight_until = None;
        self.status = STATUS_ACTIVE.to_string();
    }

Test coverage that pins the behaviour both copies produce, and that must stay green unchanged: `tests/all/cluster_snapshot_copy.rs::copy_cluster_snapshot_mints_an_independent_manual_snapshot_from_the_source`, `tests/all/snapshot_cluster_status_gate.rs::the_snapshot_gate_closes_with_the_stop_and_opens_with_the_restart`, `tests/all/snapshot_listing_is_repeatable.rs`, `tests/all/cluster_snapshot_listing.rs`.

## Steps to Reproduce

1. Read `src/state.rs:259-300`: `ClusterRecord` routes BOTH ends of a cluster transition through one writer and documents it as "The one writer of a transition" / "The one writer of a cluster's status".
2. Read `src/state.rs:425-452`: `SnapshotRecord` has the settling end (`settle_unless_in_flight`, `settle_reported`, `apply_settled`) but no begin-transition writer.
3. Read `src/ops/create_cluster_snapshot.rs:232` and `:244` — the transient status and the in-flight instant are written as two independent struct fields.
4. Read `src/ops/copy_cluster_snapshot.rs:264` and `:276` — the same two-field pair written again, with only the status constant differing.
5. Note the drift the two copies allow: a site that sets `status` without `change_in_flight_until` leaves the snapshot reporting `CREATING`/`COPYING` for ever, because `SnapshotRecord::apply_settled` only runs when `change_in_flight_until.is_some()` (`src/state.rs:429-446`).
