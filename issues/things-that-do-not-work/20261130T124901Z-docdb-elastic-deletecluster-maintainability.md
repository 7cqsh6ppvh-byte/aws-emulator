Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: 4b97d190e3c5ca5afa526c61a3e9414717223f2d

# DeleteCluster re-implements the cluster+shard status fan-out that ClusterRecord documents itself as "the one writer of a transition"

_Filed: 2026-11-30T12:49:01Z_
_Operation: DeleteCluster | Class: maintainability_

> _Note: this issue was identified against the code base at commit `4b97d190e3c5ca5afa526c61a3e9414717223f2d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`ClusterRecord` owns the rule "a status written on the cluster is written on every shard it owns", and says so: `begin_transition_in_flight_until` is documented as "The one writer of a transition: the transient status on the cluster and every shard it owns". `DeleteCluster`'s handler nonetheless writes that transition itself, inline — the cluster's `status`, the `change_in_flight_until` field and the loop over `record.shards` — so the same rule exists in three copies in this crate (`begin_transition_in_flight_until`, `apply_settled`, and the delete handler), and the comment claiming a single writer is already false. If the fan-out ever grows a field (another per-shard value, or a second record field cleared with a transition), the delete path is the copy that silently does not follow.

The duplication is removable without changing a byte of any response: the handler projects `record.as_cluster()` immediately after and then removes the record, and `settled_status(DELETING) == DELETING`, so routing the delete through the record's own transition writer yields the identical body (status DELETING on the cluster and on every shard).

## Evidence

The single-writer claim, src/state.rs:277-285:
  "/// The one writer of a transition: the transient status on the cluster and every shard it owns,
   /// and how long the change stays in flight for a call that acts on it.
   fn begin_transition_in_flight_until(&mut self, status: &str, in_flight_until: Instant) {
       self.status = status.to_string();
       self.change_in_flight_until = Some(in_flight_until);
       for shard in &mut self.shards { shard.status = status.to_string(); }
   }"

The second copy of the same fan-out, src/state.rs:322-329:
  "fn apply_settled(&mut self) { let settled = settled_status(&self.status); self.change_in_flight_until = None; self.status = settled.to_string(); for shard in &mut self.shards { shard.status = settled.to_string(); } }"

The third copy, written in the handler instead of on the record, src/ops/delete_cluster.rs:178-185:
  "// The caller is told the cluster is going away; nothing settles it to ACTIVE
   // again, because the record is removed in the same breath.
   record.status = state::STATUS_DELETING.to_string();
   record.change_in_flight_until = None;
   for shard in &mut record.shards { shard.status = state::STATUS_DELETING.to_string(); }
   let cluster = record.as_cluster();"

Tests that pin the response this must keep: tests/all/cluster_delete_state_gate.rs:443-463 asserts `deleted["status"] == "DELETING"` and, for every entry of `deleted["shards"]`, `shard["status"] == "DELETING"` ("every shard goes with the cluster"); tests/all/cluster_lifecycle.rs:816-817 asserts "the final cluster reports DELETING".

## Steps to Reproduce

1. Read src/state.rs:277-285 — ClusterRecord declares itself "The one writer of a transition: the transient status on the cluster and every shard it owns".
2. Read src/ops/delete_cluster.rs:180-184 — the delete handler performs that same three-part write (status, change_in_flight_until, per-shard status) itself, bypassing the record's writer.
3. Compare with src/state.rs:322-329 (apply_settled), a third copy of the same cluster+shard fan-out.
4. Confirm the responses under test are unaffected by consolidating: tests/all/cluster_delete_state_gate.rs:443-463 only requires DELETING on the cluster and on each shard, which the record's own transition writer produces (settled_status(DELETING) == DELETING, src/state.rs:496-502).
