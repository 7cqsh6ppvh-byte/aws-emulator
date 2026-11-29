Issue-Severity: MEDIUM
Issue-Gap-Class: validation
Issue-Commit: 72563b93b4817a1be237dc5c1111ee60fd37a141

# StartAssessment ignores the entity lock a running change set holds

_Filed: 2026-11-29T23:33:30Z_
_Operation: StartAssessment | Class: validation_

> _Note: this issue was identified against the code base at commit `72563b93b4817a1be237dc5c1111ee60fd37a141`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

This crate implements an entity-level lock: while a change set is still running (PREPARING/APPLYING) it holds every entity id its changes target, and `ComAmazonawsMarketplacecatalogAwsmpseymourState::locking_change_set` is the one helper that answers "which running change set holds this entity id". `StartChangeSet` consults it before it reads the catalog and refuses with the modelled `ResourceInUseException`.

`StartAssessment` starts a run over ONE entity and already implements the same kind of refusal for the same entity — it calls `store.running_assessment_of(...)` and answers `ResourceInUseException` when another assessment is running over that entity — but it never asks `store.locking_change_set(...)`. Two consequences follow for an entity a running change set holds:

1. If the entity record already exists, the start is ACCEPTED: the handler snapshots `current_delivery_option(&entity.details)` and freezes the control results at that instant (start_assessment.rs:388-398), even though `apply_changes` is about to overwrite those very details when the change set's terminal transition falls due (state.rs:2550-2585, `entry.details` merged, `entry.last_modified_date` restamped). The assessment the caller reads back therefore reports findings about details the catalog is in the middle of replacing, with no in-use refusal, although the operation models `ResourceInUseException (HTTP 423)`.
2. If the entity id is one a running change set is still CREATING, `StartAssessment` answers 404 `ResourceNotFoundException`, which is exactly the answer `StartChangeSet`'s own comment says such an id must NOT get ("an id a change set in flight holds names an entity being worked on, not a missing one").

The lock helper exists and a sibling handler of the same crate calls it; this handler, which has the same in-use refusal path, skips it.

## Evidence

Rule, as this crate states it — `services/service-com-amazonaws-marketplacecatalog-awsmpseymour/src/state.rs:2212-2229`:
```
/// The id of the still-running change set that has `entity_id` locked, if
/// any.
///
/// `StartChangeSet` documents the lock: "when a ChangeSet is running, all
/// the entities targeted by the different changes are locked until the
/// change set has completed (either succeeded, cancelled, or failed)".
pub fn locking_change_set(&self, entity_id: &str) -> Option<&str> {
```

Sibling handler that enforces it — `src/ops/start_change_set.rs:612-621`:
```
                            // worked on, not a missing one.
                            if let Some(holder) = store.locking_change_set(entity_id) {
                                return Err(StartChangeSetErrorModeled::ResourceInUseException(
                                    crate::state::entity_locked(entity_id, holder),
                                )
                                .into());
```

The handler under review — `src/ops/start_assessment.rs:355-364` — refuses an in-use entity only for a running ASSESSMENT and never consults the lock:
```
        // The entity is in use for as long as an assessment of it is running,
        // so a second start against the same entity is refused with the
        // resource-in-use fault this operation models.
        if let Some(running) = store.running_assessment_of(&input.entity_id, now) {
```
and `src/ops/start_assessment.rs:331-336` answers absent for an id a change set in flight holds:
```
        let Some(entity) = store.entities.get(&input.entity_id) else {
            return Err(StartAssessmentErrorModeled::ResourceNotFoundException(
                crate::state::entity_not_found(&input.entity_id),
```
No call to `locking_change_set` exists anywhere in `src/ops/start_assessment.rs` (grep for `locking_change_set` matches only `src/state.rs` and `src/ops/start_change_set.rs`).

The operation models the error it would need: `OPERATIONS.md:119` — `StartAssessment` ... `ResourceInUseException (HTTP 423)`.

Test coverage: `tests/all/entity_lock_in_flight.rs:6-16` pins the lock for `StartChangeSet` only; `tests/all/started_assessments.rs:17-19` pins the assessment-run in-use window ("which is also when the entity it assessed stops being in use"). Neither test covers a `StartAssessment` against an entity a running change set holds, so no existing test pins the current answer.

## Steps to Reproduce

1. StartChangeSet with Catalog=AWSMarketplace and one change `{ChangeType: AddDeliveryOptions-style change, Entity: {Type: "AmiProduct@1.0", Identifier: <an existing AmiProduct entity id>}, Details: {...}}` — the change set is returned in PREPARING and now holds that entity id (state.rs:2218).
2. Immediately (inside CHANGE_SET_PREPARING + CHANGE_SET_APPLYING, 500 ms) call StartAssessment with Catalog=AWSMarketplace, FrameworkId=AMISecurity, EntityId=<the same entity id>.
3. Observe 200 with an AssessmentId: the start was accepted even though the change set still holds the entity locked, where StartChangeSet against the same id answers 423 ResourceInUseException (start_change_set.rs:617).
4. Wait for the change set to reach SUCCEEDED, then DescribeAssessment on the returned AssessmentId: the control results are the ones computed from the pre-change details snapshot taken at start (start_assessment.rs:388-398), not from the details apply_changes wrote (state.rs:2573-2585).
5. Variant for symptom 2: StartChangeSet with a change that CREATES an entity, read the reserved id from ListChangeSets' EntityIdList, and call StartAssessment with it while the change set runs — the answer is 404 ResourceNotFoundException, the answer start_change_set.rs:612-616 states such an in-flight id must not get.
