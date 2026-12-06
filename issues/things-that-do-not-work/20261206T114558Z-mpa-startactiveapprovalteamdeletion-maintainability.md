Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: 0c3c8b9f9c02100d12ce32bbd484f13250016676

# The team-approver -> SessionApprover projection is written out three times, once per session-starting handler, although the crate states that the sessions differ only in their kind and their approvers

_Filed: 2026-12-06T11:45:58Z_
_Operation: StartActiveApprovalTeamDeletion | Class: maintainability_

> _Note: this issue was identified against the code base at commit `0c3c8b9f9c02100d12ce32bbd484f13250016676`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`crate::state::Session::for_team` is documented as "The ONE place a session record is built, so the baseline session `StartApprovalTeamBaseline` starts and the update session `UpdateApprovalTeam` puts a requested change in cannot drift apart in any member but the two that differ: the [`SessionKind`] and the approvers the session asks." Every other rule the three session-starting handlers share is already stated once in `crate::state` — the session ceiling and its sentence (`session_ceiling_refusal`), the record insertion and the initiation-order id (`start_session`), the expiration/activation arithmetic (`Session::for_team`).

The one computation that was NOT lifted is the projection of a stored `crate::state::Approver` into a `crate::state::SessionApprover`: which members carry over (`approver_id` <- `approver_id`, `identity_id` <- `primary_identity_id`, `identity_source_arn` <- `primary_identity_source_arn`) and the rule that a freshly asked approver starts `NO_RESPONSE` with no `response_time`. That same seven-line projection is open-coded in all three handlers that start a session: `start_approval_team_baseline.rs` (behind an `ApproverIds` filter), `start_active_approval_team_deletion.rs` and `update_approval_team.rs` (both over the whole live approver set, character-for-character identical including the comment).

The copies can drift: a member added to `SessionApprover`, or a change to what an unanswered approver starts as, has to be made in three places, and `state::team_arn_using_identity_source` / `Session::asks_through_identity_source` both depend on `identity_source_arn` being copied from `primary_identity_source_arn` on every one of those paths — the in-use rule the crate states is "the one place that reference is resolved" silently depends on three un-shared writers of it.

The fix is one helper beside `Session::for_team` in `crate::state` (e.g. `SessionApprover::asking(&Approver)`), called by the three handlers. No response member and no existing test changes: the three copies already produce identical values.

## Evidence

The crate's own statement that a session record is built in ONE place and that the sessions differ only in kind and approvers — services/service-com-amazonaws-mpa-awsfluffycoreservice/src/state.rs:2326-2329:
```
    /// The ONE place a session record is built, so the baseline session
    /// `StartApprovalTeamBaseline` starts and the update session `UpdateApprovalTeam`
    /// puts a requested change in cannot drift apart in any member but the two that
    /// differ: the [`SessionKind`] and the approvers the session asks.
```
Copy 1 — services/service-com-amazonaws-mpa-awsfluffycoreservice/src/ops/start_approval_team_baseline.rs:278-291:
```
        let approvers: Vec<crate::state::SessionApprover> = team
            .approvers
            .iter()
            .filter(|approver| requested.is_empty() || seen.contains(approver.approver_id.as_str()))
            .map(|approver| crate::state::SessionApprover {
                approver_id: approver.approver_id.clone(),
                identity_id: approver.primary_identity_id.clone(),
                identity_source_arn: approver.primary_identity_source_arn.clone(),
                // No operation of this model records an approver's answer, so every
                // approver starts — and stays — unanswered.
                response: crate::state::SessionResponse::NoResponse,
                response_time: None,
            })
            .collect();
```
Copy 2 — services/service-com-amazonaws-mpa-awsfluffycoreservice/src/ops/start_active_approval_team_deletion.rs:304-316:
```
                let session_approvers: Vec<crate::state::SessionApprover> = team_record
                    .approvers
                    .iter()
                    .map(|approver| crate::state::SessionApprover {
                        approver_id: approver.approver_id.clone(),
                        identity_id: approver.primary_identity_id.clone(),
                        identity_source_arn: approver.primary_identity_source_arn.clone(),
                        // Nothing records a vote, so every approver starts unanswered; the
                        // approval the clock owes is what answers for them.
                        response: crate::state::SessionResponse::NoResponse,
                        response_time: None,
                    })
                    .collect();
```
Copy 3 — services/service-com-amazonaws-mpa-awsfluffycoreservice/src/ops/update_approval_team.rs:449-461:
```
            let session_approvers: Vec<crate::state::SessionApprover> = team_record
                .approvers
                .iter()
                .map(|approver| crate::state::SessionApprover {
                    approver_id: approver.approver_id.clone(),
                    identity_id: approver.primary_identity_id.clone(),
                    identity_source_arn: approver.primary_identity_source_arn.clone(),
                    // Nothing records a vote, so every approver starts unanswered; the
                    // approval the clock owes is what answers for them.
                    response: crate::state::SessionResponse::NoResponse,
                    response_time: None,
                })
                .collect();
```
The downstream rule that depends on all three copies writing `identity_source_arn` — services/service-com-amazonaws-mpa-awsfluffycoreservice/src/state.rs:3750-3753:
```
    /// It is the one place that reference is resolved, so every operation deciding whether
    /// a source is in use reads the same records, and so does the clock pass that carries a
    /// scheduled removal out
```
and services/service-com-amazonaws-mpa-awsfluffycoreservice/src/state.rs:2406-2410 (`Session::asks_through_identity_source`, which reads `approver.identity_source_arn`).

Existing tests that cover the three copies and must stay unchanged: tests/all/baseline_session_minting.rs, tests/all/approval_sessions.rs, tests/all/active_team_deletion_approval.rs, tests/all/pending_team_update.rs, tests/all/session_listing.rs, tests/all/session_execution_status.rs, tests/all/identity_source_removal_in_use.rs (the in-use rule that reads a session's copied `identity_source_arn`).

## Steps to Reproduce

1. Open src/state.rs:2320-2389 and read `Session::for_team`'s doc: it claims a session record is built in one place and that the sessions differ only in their `SessionKind` and their approvers.
2. Open src/ops/start_approval_team_baseline.rs:278-291, src/ops/start_active_approval_team_deletion.rs:304-316 and src/ops/update_approval_team.rs:449-461 side by side.
3. Observe the same `Approver` -> `SessionApprover` projection (same three member assignments, same `SessionResponse::NoResponse` / `response_time: None` rule) written out three times; copies 2 and 3 are identical down to the comment.
4. Note that no shared constructor for `SessionApprover` exists in src/state.rs (grep `SessionApprover {` finds only the struct definition at state.rs:2269 and the three handler copies), so a member added to the struct or a change to what an unanswered approver starts as has to be repeated in three handlers.
