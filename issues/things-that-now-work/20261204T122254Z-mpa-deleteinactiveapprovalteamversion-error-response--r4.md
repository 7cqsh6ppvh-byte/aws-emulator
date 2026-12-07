Issue-Severity: MEDIUM
Issue-Gap-Class: error-response
Issue-Commit: 62a65a1e0acf9e74d26cf785d21af260cde6b497

# The DELETING conflict offers the pending deletion window as the remedy for a team whose deletion no approver has approved, where this store owes no removal at any instant

_Filed: 2026-12-04T12:22:54Z_
_Operation: DeleteInactiveApprovalTeamVersion | Class: error-response_

> _Note: this issue was identified against the code base at commit `62a65a1e0acf9e74d26cf785d21af260cde6b497`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`DeleteInactiveApprovalTeamVersion` refuses the LIVE version of a team whose status is not `INACTIVE` or `PENDING`, and picks the remedy clause from `team.status` ALONE: any `DELETING` team is answered `Remedy::AwaitTeamRemoval`, whose clause reads "a team inside its pending deletion window is removed once that window completes".

But `StartActiveApprovalTeamDeletion` moves a team to `DELETING` the moment the deletion is REQUESTED — `ApprovalTeam::request_deletion` sets `TeamStatus::Deleting` with `DELETE_PENDING_APPROVAL` — and the crate states twice that the pending window runs from the team's APPROVAL, not from the request: `PendingTeamDeletion::removal_due` answers `None` while `approval_time` is `None`, and `materialize_due` removes a team only on a removal that is due. So at the `DELETE_PENDING_APPROVAL` stage the team is NOT inside any window, nothing is owed at any instant, and if the deletion session is then cancelled (or expires unanswered) `ApprovalTeam::record_deletion_failure` returns the team to `ACTIVE` and the promised removal never happens at all.

This is exactly the per-stage distinction the `Remedy` enum was written to make — its own doc says a clause may name another operation only where that operation ACCEPTS the state, and "Where the named operation would refuse the caller too, the clause states the transition this service already owes the resource instead ... because that transition is what really ends the state". The handler makes that distinction for both stages of the UPDATE handshake (`answering_change` picks `AbandonRequestedBySession`/`AwaitRequestedActivation` and `EndChangeBeingAnswered`/`AwaitChangeActivation`) and makes none at all for the DELETION handshake: `answering_change` is computed from the UPDATE session only, so the handler has no notion of the deletion session's stage.

Concretely, `Remedy::AwaitTeamRemoval`'s own doc restricts it to "The LIVE version of a team already INSIDE that window", and the code hands it to a team that is not.

## Evidence

The branch that reads only the status — services/service-com-amazonaws-mpa-awsfluffycoreservice/src/ops/delete_inactive_approval_team_version.rs:436-453:
```
        // The version the team is RUNNING on is this operation's to delete when it has
        // never been activated (the team draft) or is no longer active. An active team —
        // and a team already inside the pending deletion window that
        // `StartActiveApprovalTeamDeletion` opened — is not deleted here, and is refused
        // with the statuses this same set names. Only the ACTIVE team is offered that
        // operation: a team already inside the window is answered with the removal the
        // window ends in, which is all that call would have reported to it anyway.
        if !RefusedVersion::Live.deletable().contains(&status) {
            return Err(conflict(
                RefusedVersion::Live,
                status.as_wire(),
                if status == crate::state::TeamStatus::Deleting {
                    Remedy::AwaitTeamRemoval
                } else {
                    Remedy::StartTeamDeletion
                },
            ));
        }
```

The variant's own precondition — same file:228-233:
```
    /// The LIVE version of a team already INSIDE that window: starting the deletion again
    /// opens no second window, and the removal is owed at the window's end.
    AwaitTeamRemoval,
```
and the clause it states — same file:259-262:
```
            Self::AwaitTeamRemoval => {
                "a team inside its pending deletion window is removed once that window \
                 completes"
            }
```

The rule the `Remedy` enum exists to keep — same file:202-210:
```
/// A clause names another operation of this service only where that operation ACCEPTS the
/// state the refusal reports: `CancelSession` ends an update session only while it is
/// still outstanding ... Where the named operation would refuse the caller too, the clause
/// states the transition this service already owes the resource instead — the activation
/// an approved change is waiting on, the removal a deletion window ends in — because that
/// transition is what really ends the state
```

That `DELETING` also covers the stage BEFORE any approval — services/service-com-amazonaws-mpa-awsfluffycoreservice/src/state.rs:1799-1806:
```
    /// Put a requested DELETION to the team's approvers: the team reports `DELETING` with
    /// `DELETE_PENDING_APPROVAL` and keeps everything it has, because a deletion the team
    /// has not approved yet removes nothing.
    pub fn request_deletion(&mut self, requested: PendingTeamDeletion) {
        self.status = TeamStatus::Deleting;
        self.status_code = Some(TeamStatusCode::DeletePendingApproval);
        self.pending_deletion = Some(requested);
    }
```
and that at that stage NO removal is owed — state.rs:1573-1579:
```
    /// Instant the team's removal is due, or `None` while the deletion carries no
    /// approval: the window `PendingWindowDays` names runs from the APPROVAL, so an
    /// unapproved deletion owes no removal at any instant.
    #[must_use]
    pub fn removal_due(&self) -> Option<SystemTime> {
        self.approval_time.map(|_| self.completion_time)
    }
```
state.rs:3485-3487:
```
        // A team whose APPROVED deletion's pending window has elapsed is gone. The window
        // runs from the approval ([`PendingTeamDeletion::removal_due`]), so a team that
        // was asked to be deleted and never approved it is never removed here.
```
and the clause's promise is reversed outright when the session ends unanswered — state.rs:1834-1843:
```
    /// Record that the requested deletion was NOT approved: the session it was put in
    /// ended without the team's approval, so the team is not deleted and is active again,
    /// reporting the failed approval.
    pub fn record_deletion_failure(&mut self) {
        if self.pending_deletion.take().is_none() {
            return;
        }
        self.status = TeamStatus::Active;
        self.status_code = Some(TeamStatusCode::DeleteFailedApproval);
```
The sibling handler says the same — services/service-com-amazonaws-mpa-awsfluffycoreservice/src/ops/start_active_approval_team_deletion.rs:9-20:
```
//! `DeletionCompletionTime` is the end of the
//! pending window — which `PendingWindowDays` measures from the team's APPROVAL of the
//! request, not from the request.
...
//! * The team is removed only once that session carries the team's approval and the
//!   window measured from it has elapsed ... A
//!   session that ended without an approval (`CancelSession`, or an expiration nobody
//!   answered) is a deletion the team refused: the team stays, active again and reporting
//!   `DELETE_FAILED_APPROVAL`.
```

The handler has no notion of the deletion session's stage — delete_inactive_approval_team_version.rs:353-356 (it reads the UPDATE session only):
```
        let answering_change = team
            .outstanding_update()
            .and_then(|update| state.session(&update.update_session_arn))
            .is_some_and(|session| session.status.is_outstanding());
```

Test coverage: tests/all/version_delete_refusal_statuses.rs:84-85 labels the arrangement "A team inside the pending deletion window `StartActiveApprovalTeamDeletion` opens" and :149-161 arranges it by calling `start_deletion` and asserting only `Status == DELETING` — i.e. the `DELETE_PENDING_APPROVAL` stage. Its follow-through (same file:674-682, `FollowThrough::WindowRemovesTeam`, commented "The window the team is already inside is what ends this state") only passes because the harness FABRICATES the missing approval first — tests/all/approval_team_lifecycle.rs:351-358:
```
    pub(crate) fn expire_deletion_window(&self, arn: &str) {
        let elapsed = SystemTime::now() - Duration::from_secs(1);
        self.with_pending_deletion(arn, |deletion| {
            if deletion.approval_time.is_none() {
                deletion.approval_due = Some(elapsed);
            }
            deletion.completion_time = elapsed;
        });
```
so nothing pins the clause at the stage it is actually raised in. The suite's per-stage cross-check (same file:634-650) covers the two stages of the UPDATE handshake only.

## Steps to Reproduce

1. CreateApprovalTeam, then let the clock materialise the approvers' invitation responses so the team is ACTIVE; note the Arn and VersionId.
2. POST /approval-teams/{Arn}?Delete (StartActiveApprovalTeamDeletion) and note the session ARN GetApprovalTeam reports; GetApprovalTeam shows Status DELETING with StatusCode DELETE_PENDING_APPROVAL — the approval has not come due, so `PendingTeamDeletion::approval_time` is None and `removal_due()` is None.
3. DELETE /approval-teams/{Arn}/{VersionId} for the team's live version: 409 ConflictException whose message ends "...a team inside its pending deletion window is removed once that window completes" — although the team is not inside any window and this store owes no removal at any instant.
4. PUT /sessions/{DeletionSessionArn} (CancelSession) on the outstanding deletion session: 200 — the stage DOES have a remedy, which the clause does not name.
5. GetApprovalTeam: the team is ACTIVE again with StatusCode DELETE_FAILED_APPROVAL, and the removal the refusal promised never happens; the team is never removed by any window.
