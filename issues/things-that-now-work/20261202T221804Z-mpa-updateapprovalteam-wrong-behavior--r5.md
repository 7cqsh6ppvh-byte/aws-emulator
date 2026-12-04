Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: c35b65b286fe904d66f26041b46650b7ca009e4e

# The update handshake checks only its FIRST clock instant before writing: an uncomputable activation instant is swallowed and wedges the team in UPDATE_PENDING_ACTIVATION forever

_Filed: 2026-12-02T22:18:04Z_
_Operation: UpdateApprovalTeam | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `c35b65b286fe904d66f26041b46650b7ca009e4e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The ACTIVE-team branch of `UpdateApprovalTeam` records a two-step handshake: the approvers' approval (`UPDATE_APPROVAL_DELAY`) and, after it, the approved change's activation (`UPDATE_ACTIVATION_DELAY`). The handler guards only the FIRST of those two instants before it writes, although its own comment claims it guards every instant the handshake records. The second instant is computed later, inside `ApprovalTeam::record_update_approval`, where there is no error channel at all: `at.checked_add(UPDATE_ACTIVATION_DELAY)` is assigned straight into `activation_due`, so a `None` is stored silently.

A stored `None` is unrecoverable. `materialize_due` activates a requested change only through `.and_then(|update| update.activation_due)` + `if let Some(due)`, so an update with `activation_due == None` never activates. Because `PendingTeamUpdate::is_outstanding` is `status == Pending` and nothing moves that status off `Pending` once the approval is recorded, `outstanding_update()` stays `Some` for the life of the team: `GetApprovalTeam` reports the team `PENDING` / `UPDATE_PENDING_ACTIVATION` forever, every later configuration change is refused 409 ("already has version '<v>' awaiting the team's approval"), the update session never reports `EXECUTED`, and the version the caller was answered with never becomes live.

The sibling handshake in this same crate does it the other way round and is documented as doing so: `StartActiveApprovalTeamDeletion` precomputes BOTH of its instants up front through `crate::state::deletion_schedule` and refuses with a modelled error when either cannot be computed, so `PendingTeamDeletion` needs no arithmetic at materialisation time at all (`record_deletion_approval` only stamps `approval_time = Some(at)`). `UpdateApprovalTeam` is the one handshake in the crate that leaves an instant to be computed after the write, and therefore the one whose arithmetic failure has nowhere to go.

The fix is the sibling's shape: compute the activation instant (or the whole update schedule) before anything is written and answer the `InternalServerException` the operation already declares, so a recorded change always carries both instants — which is also what `PendingTeamUpdate::activation_due`'s own doc asserts (`None` only *until* the change is approved).

## Evidence

The rule the handler states, and the single instant it actually checks — services/service-com-amazonaws-mpa-awsfluffycoreservice/src/ops/update_approval_team.rs:380-394:
```
if status == crate::state::TeamStatus::Active && changes_configuration {
    // Nothing is written until every instant this handshake records can be
    // computed, so a requested change can never be left waiting on an approval
    // that is owed at no instant at all.
    if now
        .checked_add(crate::state::UPDATE_APPROVAL_DELAY)
        .is_none()
    {
        return Err(UpdateApprovalTeamErrorModeled::InternalServerException(
            InternalServerException {
                message: "the update's approval instant could not be computed".to_string(),
            },
        )
        .into());
    }
```
The handshake's SECOND instant, computed after the write with its failure discarded — services/service-com-amazonaws-mpa-awsfluffycoreservice/src/state.rs:1693-1702:
```
pub fn record_update_approval(&mut self, at: SystemTime, answered: &[String]) {
    let Some(update) = self.pending_update.as_mut() else {
        return;
    };
    update.approval_due = None;
    update.status_code = Some(TeamStatusCode::UpdatePendingActivation);
    update.activation_due = at.checked_add(UPDATE_ACTIVATION_DELAY);
```
What the field's own doc asserts — services/service-com-amazonaws-mpa-awsfluffycoreservice/src/state.rs:1475-1477:
```
/// Instant at which the approved change's activation comes due
/// ([`UPDATE_ACTIVATION_DELAY`]). `None` until the change is approved.
pub activation_due: Option<SystemTime>,
```
Why a stored `None` is terminal — services/service-com-amazonaws-mpa-awsfluffycoreservice/src/state.rs:3403-3415:
```
let activation_due = self
    .approval_teams
    .get(&team_arn)
    .and_then(ApprovalTeam::outstanding_update)
    .and_then(|update| update.activation_due);
if let Some(due) = activation_due.filter(|due| *due <= now) {
```
and services/service-com-amazonaws-mpa-awsfluffycoreservice/src/state.rs:1511-1513: `pub fn is_outstanding(&self) -> bool { self.status == TeamStatus::Pending }` — `record_update_approval` leaves `status` at `Pending`, so `outstanding_update()` never clears and services/service-com-amazonaws-mpa-awsfluffycoreservice/src/ops/update_approval_team.rs:300-309 refuses every later configuration change with `ConflictException`.

The SIBLING handshake, which precomputes both instants and refuses — services/service-com-amazonaws-mpa-awsfluffycoreservice/src/ops/start_active_approval_team_deletion.rs:264-275:
```
// The whole schedule — when the team's answer comes due, and when the window that
// answer starts ends — is computed BEFORE anything is mutated, with checked
// arithmetic throughout, so a request can neither panic this handler nor leave a
// team half-moved into DELETING. The two reasons a schedule cannot be computed
// are answered apart (`schedule_refusal_error`) ...
let schedule = crate::state::deletion_schedule(now, days)
    .map_err(|refusal| Self::Error::from(schedule_refusal_error(refusal)))?;
```
services/service-com-amazonaws-mpa-awsfluffycoreservice/src/state.rs:1200-1204:
```
let approval_due = start
    .checked_add(DELETION_APPROVAL_DELAY)
    .ok_or(DeletionScheduleRefusal::Uncomputable)?;
let completion_time = deletion_completion(approval_due, days)
    .ok_or(DeletionScheduleRefusal::Uncomputable)?;
```
and services/service-com-amazonaws-mpa-awsfluffycoreservice/src/state.rs:1824-1831, where the deletion's materialisation step computes nothing at all:
```
pub fn record_deletion_approval(&mut self, at: SystemTime, answered: &[String]) {
    ...
    deletion.approval_due = None;
    deletion.approval_time = Some(at);
```

Test coverage: `tests/all/update_while_a_version_is_outstanding.rs` and `tests/all/pending_team_update.rs` drive the approval→activation handshake (`make_approval_due`, `make_activation_due`, `with_pending_update`) and assert the team reaches `UPDATE_PENDING_ACTIVATION` and then activates; `tests/all/clock_due_instant_arithmetic.rs` covers the crate's uncomputable-instant rule for the paths that DO report it. No test covers an uncomputable `activation_due`, which is the hole.

## Steps to Reproduce

1. Create an approval team and let its approvers' invitations come due so `GetApprovalTeam` reports it ACTIVE.
2. Call `UpdateApprovalTeam` with a configuration member (e.g. `{"Description": "changed"}`). It is accepted: the team reports `PENDING` / `UPDATE_PENDING_APPROVAL` with a `PendingUpdate` carrying the returned `VersionId`, and the handler has verified only that `now + UPDATE_APPROVAL_DELAY` is representable.
3. Reach into the store the way `tests/all/pending_team_update.rs` already does (`with_pending_update`) and set the outstanding update's `approval_due` to an instant within `UPDATE_ACTIVATION_DELAY` of the largest instant `SystemTime` represents — i.e. an `at` for which `at.checked_add(UPDATE_ACTIVATION_DELAY)` is `None`.
4. Issue any request (e.g. `GetApprovalTeam`) so `materialize_due` runs: `record_update_approval` records the approval, sets `StatusCode` to `UPDATE_PENDING_ACTIVATION`, and stores `activation_due = None` — no error is reported anywhere.
5. Poll `GetApprovalTeam` from then on: the team stays `PENDING` / `UPDATE_PENDING_ACTIVATION` with the same `PendingUpdate` forever, `GetSession` on `UpdateSessionArn` keeps reporting `ExecutionStatus` `PENDING`, and any further `UpdateApprovalTeam` naming `Description`, `ApprovalStrategy` or `Approvers` is refused 409 `ConflictException`.
6. Contrast with `StartActiveApprovalTeamDeletion`, where the same arithmetic failure is reported up front as the modelled `InternalServerException` (`crate::state::UNCOMPUTABLE_DELETION_SCHEDULE`) and the team is left untouched.
