Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: 77ebd325a3bd45e47ba9135ff434e01a99e7ca24

# The store-bound admission rule for a NEW trajectory is implemented twice — once in the sampling creator, once in the sealing creator

_Filed: 2026-12-07T04:29:05Z_
_Operation: CompleteRollout | Class: maintainability_

> _Note: this issue was identified against the code base at commit `77ebd325a3bd45e47ba9135ff434e01a99e7ca24`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

A trajectory record is created by exactly two paths in this crate: a sampling call capturing a first turn (`ComAmazonawsSagemakerjobruntimeAgenticrftruntimeserviceState::append_turn`, reached from `Sample`/`SampleWithResponseStream` through `serve_sampling_turn`) and a `failed` `CompleteRollout` sealing a rollout nothing ever sampled (`serve_rollout_trajectory`'s `MissingTrajectory::Create` arm, reached from `complete_rollout.rs`). Both must apply the same admission rule — "a pair the store holds NOTHING under may be created only while the store holds fewer than `MAX_TRAJECTORIES`; otherwise answer the store-bound quota with `trajectory_bound_message`" — and both write that rule out themselves, in two different shapes (a `contains_key` + `len()` guard that yields `AppendRefusal::TrajectoryQuota`, and an `Entry::Vacant` guard over a pre-read `held_count` that calls `trajectory_bound_message` directly). The crate's own doc on `trajectory_bound_message` states that this bound has ONE statement covering both creators; only its WORDING is shared, the check and the refusal construction are duplicated, so the two creators of a trajectory can drift apart (a change to how capacity is counted, or to which comparison admits the last record, applied to one copy only). Consolidating the rule behind one accessor on the state struct that both creators ask leaves every response and every existing test byte-for-byte unchanged.

## Evidence

Copy 1 — the sampling creator, `services/.../src/state.rs:495-498`:
```
        let key = trajectory_key(request.job_arn, request.trajectory_id);
        if !self.trajectories.contains_key(&key) && self.trajectories.len() >= MAX_TRAJECTORIES {
            return Err(AppendRefusal::TrajectoryQuota.into());
        }
```

Copy 2 — the sealing creator, `services/.../src/state.rs:1107-1128`:
```
    // How many trajectories the store holds, read before the entry below borrows it: a
    // record is only ever ADDED to a store already at its ceiling.
    let held_count = guard.trajectories.len();
...
            match guard.trajectories.entry(trajectory_key(job_arn, trajectory_id)) {
                ::std::collections::hash_map::Entry::Occupied(held) => held.into_mut(),
                ::std::collections::hash_map::Entry::Vacant(_) if held_count >= MAX_TRAJECTORIES => {
                    return Err(RolloutRefusal::quota(trajectory_bound_message(
                        trajectory_id,
                    )));
                }
```

The crate's own statement that this bound is stated once for both creators, `services/.../src/state.rs:778-790`:
```
/// How this emulator reports a trajectory it cannot create because the store already
/// holds [`MAX_TRAJECTORIES`].
///
/// The ONE wording of that bound: a trajectory is created either by a sampling call
/// capturing its first turn or by `CompleteRollout` sealing a rollout that was never
/// sampled, and both are refused with this sentence when the store is full.
pub fn trajectory_bound_message(trajectory_id: &str) -> String {
```
(copy 1 reaches that wording indirectly, `state.rs:753`: `Self::TrajectoryQuota => trajectory_bound_message(trajectory_id),`)

Both copies are already pinned by tests, which is also where the crate asserts the two must agree — `tests/all/trajectory_lifecycle.rs:1188-1202` states the SEALING path's expected sentence by calling the SAMPLING path's refusal constructor:
```
async fn a_mark_that_would_create_a_trajectory_past_the_store_bound_is_a_quota() {
...
                // The ONE wording of this bound, which the sampling path reports it with
                // too: a trajectory is created by a first captured turn or by a failed
                // mark, and neither can take the store past the ceiling.
                state::AppendRefusal::TrajectoryQuota.message("one-too-many"),
```
and the sampling path at `tests/all/sampling_refusal_is_rendered_once.rs:247` (`for index in 0..state::MAX_TRAJECTORIES`).

## Steps to Reproduce

1. Open services/service-com-amazonaws-sagemakerjobruntime-agenticrftruntimeservice/src/state.rs and read the MAX_TRAJECTORIES guard at lines 496-498 (append_turn, the creator a first captured turn reaches).
2. Read the second MAX_TRAJECTORIES guard at lines 1107-1128 (serve_rollout_trajectory's MissingTrajectory::Create arm, the creator a `failed` CompleteRollout reaches) — the same admission rule, written again with its own refusal construction.
3. Read the doc at lines 778-790, which states that bound has ONE statement covering both creators; only the message wording is shared.
4. Confirm both copies are covered by existing tests: tests/all/trajectory_lifecycle.rs:1188 (sealing creator, expecting the sampling creator's own sentence) and tests/all/sampling_refusal_is_rendered_once.rs:247 (sampling creator).
5. Change either guard alone (e.g. `>` instead of `>=`, or counting after the insert) and observe that nothing in the crate keeps the other creator in step with it.
