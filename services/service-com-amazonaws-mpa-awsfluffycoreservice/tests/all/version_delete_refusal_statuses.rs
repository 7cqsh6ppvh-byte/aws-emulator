// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the STATUS CLAIM every `DeleteInactiveApprovalTeamVersion`
//! refusal states.
//!
//! The rule under test: a `ConflictException` from this operation reports the status of
//! the VERSION the request named and names as deletable exactly the statuses this
//! operation deletes THAT version in — the version a team is RUNNING on while it has
//! never been activated (`PENDING`, the team draft) or is no longer active (`INACTIVE`),
//! and the version a team was ASKED TO APPROVE only once it is one the team will never
//! move to (`INACTIVE`). The two versions a team holds therefore earn two different
//! sentences, and the status a refusal reports is never among the statuses the same
//! sentence says would have been accepted.
//!
//! The first table spans the class the rule generalises over: which of the two versions
//! is asked for (the live one, the one the team's approvers are deciding) crossed with
//! the state the team is in when it is asked for (active; both stages of the deletion
//! `StartActiveApprovalTeamDeletion` puts to its approvers; awaiting its approvers' answer
//! to a change; carrying a change the approvers approved and the clock has not activated
//! yet).
//!
//! The second table takes the refusals at their word: a version in a status the first
//! table's refusals name as deletable IS deleted, for the requested version (`INACTIVE`,
//! reached by the very remedy the refusal offers — cancelling the update session) and for
//! the live version of a team that has never been activated (`PENDING`). The live
//! version's `INACTIVE` half is the second row of
//! `inactive_team_version_deletion.rs`'s table and is not repeated here.
//!
//! A second rule is under test here, about the REMEDY the same sentence states after its
//! status claim: a refusal names another operation of this service only where this service
//! SERVES that operation in the very state the refusal reports, and where it would refuse
//! that caller too the refusal states the transition this service already owes the resource
//! instead — the transition that really ends the state. So a refusal never sends a caller
//! to a call that refuses them as well, and a version it refuses is never one no path of
//! this service can move. Its table spans the same class (which version is asked for,
//! crossed with the state the team is in, including both stages of each handshake this
//! service puts to a team's approvers) and takes each remedy at its word: every operation a
//! clause names is CALLED, by the same caller against the same state, and must answer a
//! success; a clause that names none is followed through to the transition it states.
//!
//! The DELETION handshake's own table (the last one here) spans that handshake's class — the
//! stage it has reached, crossed with the window the request named and the team it was asked
//! of — because the stage is what the remedy is read off: a team is `DELETING` from the
//! REQUEST onwards while the pending window runs from the team's APPROVAL, so at the first
//! stage the team is inside no window and no removal is owed at any instant.
//!
//! Every request goes over the wire through the `MultiServiceRouter` the harness in
//! `approval_team_lifecycle.rs` mounts, so the `DELETE /approval-teams/{Arn}/{VersionId}`
//! route, the error envelope and the HTTP status are all exercised.

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, SystemTime};

use serde_json::{json, Value};
use service_com_amazonaws_mpa_awsfluffycoreservice::state;

use crate::approval_sessions::{create_described_team, get_session};
use crate::approval_team_lifecycle::{error_code, text, Harness};
use crate::identity_source_in_use_by_pending_update::team_sessions;
use crate::inactive_team_version_deletion::{
    create_body, delete_version, move_invitation_responses, stored_status,
};
use crate::pending_team_update::{make_activation_due, postpone_approval, with_pending_update};
use crate::session_cancellation::cancel_session;

/// The two status claims a refusal makes, pulled out of the sentence that states them:
/// the status it reports for the version named, and the set of statuses it says this
/// operation deletes that version in.
fn status_claims(message: &str) -> (String, BTreeSet<String>) {
    let (reported, accepted) = message
        .split_once(" and not ")
        .unwrap_or_else(|| panic!("the refusal states no status claim: {message:?}"));
    let reported = reported
        .rsplit_once(" is ")
        .unwrap_or_else(|| panic!("the refusal reports no status: {message:?}"))
        .1
        .to_string();
    let accepted = accepted
        .split_once(", so ")
        .unwrap_or_else(|| panic!("the refusal names no accepted statuses: {message:?}"))
        .0
        .split(" or ")
        .map(str::to_string)
        .collect();
    (reported, accepted)
}

/// What the team holds, and in which state, when the delete is issued.
#[derive(Clone, Copy, Debug)]
enum Arrangement {
    /// An activated team, nothing pending.
    Active,
    /// A team whose requested deletion its approvers have not answered: the first stage of
    /// the handshake `StartActiveApprovalTeamDeletion` opens, in which the team reports
    /// `DELETING` with `DELETE_PENDING_APPROVAL` and is inside no window at all.
    DeletionAwaitingApproval,
    /// A team whose approvers APPROVED the deletion, which is what puts it inside the
    /// pending window the removal is owed at the end of.
    DeletionApproved,
    /// A team that has been asked to approve a change and has not answered.
    AwaitingApproval,
    /// A team whose approvers approved the change, before the clock activates it.
    ApprovedAwaitingActivation,
}

/// Which of the two versions a team holds the request names.
#[derive(Clone, Copy, Debug)]
enum Asked {
    /// The version the team is running on.
    Live,
    /// The version the team was asked to approve.
    Requested,
}

/// A stored team arranged for one row, and the ids of the versions it holds.
struct Arranged {
    arn: String,
    live_version: String,
    requested_version: Option<String>,
    session_arn: Option<String>,
}

impl Arranged {
    fn version(&self, asked: Asked) -> String {
        match asked {
            Asked::Live => self.live_version.clone(),
            Asked::Requested => self
                .requested_version
                .clone()
                .expect("an arrangement that holds a requested version"),
        }
    }
}

/// Create a team, let the clock-owed invitation responses be due so it activates, and
/// then put it in the state the row needs. Only DUE INSTANTS are moved; every transition
/// stays the service's own, exactly as `inactive_team_version_deletion.rs` arranges its
/// rows.
async fn arrange(harness: &Harness, label: &str, arrangement: Arrangement) -> Arranged {
    let (status, created) = harness.create(&create_body("refusal-statuses")).await;
    assert_eq!(status, 200, "case {label:?}: create returned {created:?}");
    let arn = text(&created, "Arn");

    move_invitation_responses(harness, &arn, Duration::from_secs(1), false);
    let (status, team) = harness.get(&arn).await;
    assert_eq!(status, 200, "case {label:?}: get returned {team:?}");
    assert_eq!(
        text(&team, "Status"),
        state::TeamStatus::Active.as_wire(),
        "case {label:?}: the team did not activate: {team:?}"
    );
    let live_version = text(&team, "VersionId");

    let mut arranged = Arranged {
        arn,
        live_version,
        requested_version: None,
        session_arn: None,
    };

    match arrangement {
        Arrangement::Active => {}
        Arrangement::DeletionAwaitingApproval | Arrangement::DeletionApproved => {
            let (status, started) = harness.start_deletion(&arranged.arn, None).await;
            assert_eq!(
                status, 200,
                "case {label:?}: start deletion returned {started:?}"
            );
            reach_deletion_stage(
                harness,
                &arranged.arn,
                matches!(arrangement, Arrangement::DeletionApproved),
            );
            let (status, team) = harness.get(&arranged.arn).await;
            assert_eq!(status, 200, "case {label:?}: get returned {team:?}");
            assert_eq!(
                text(&team, "Status"),
                state::TeamStatus::Deleting.as_wire(),
                "case {label:?}: the team's deletion was not requested: {team:?}"
            );
            // The stage the row needs: `DELETE_PENDING_APPROVAL` while the approvers are
            // answering, and no status code at all once they have approved it, because
            // nothing is pending the team's approval from there.
            if matches!(arrangement, Arrangement::DeletionAwaitingApproval) {
                assert_eq!(
                    text(&team, "StatusCode"),
                    state::TeamStatusCode::DeletePendingApproval.as_wire(),
                    "case {label:?}: the deletion is not in the arranged stage: {team:?}"
                );
            } else {
                assert!(
                    team.get("StatusCode").is_none_or(Value::is_null),
                    "case {label:?}: the deletion is still pending an approval: {team:?}"
                );
            }
            arranged.session_arn = Some(deletion_session(harness, &arranged.arn, label).await);
        }
        Arrangement::AwaitingApproval | Arrangement::ApprovedAwaitingActivation => {
            let (status, updated) = harness
                .update(&arranged.arn, &json!({ "Description": "a change" }))
                .await;
            assert_eq!(status, 200, "case {label:?}: update returned {updated:?}");
            arranged.requested_version = Some(text(&updated, "VersionId"));
            // The approvers must not answer while the row is being arranged.
            postpone_approval(harness, &arranged.arn);
            if matches!(arrangement, Arrangement::ApprovedAwaitingActivation) {
                // The answer comes due, and the next call materialises it; the activation
                // it owes stays scheduled past the end of the row, because
                // `postpone_approval` moved the whole schedule out, so the row reads the
                // state in between.
                with_pending_update(harness, &arranged.arn, |update| {
                    update.approval_due = Some(SystemTime::now());
                });
            }
            let (status, team) = harness.get(&arranged.arn).await;
            assert_eq!(status, 200, "case {label:?}: get returned {team:?}");
            arranged.session_arn = Some(text(&team, "UpdateSessionArn"));
            let expected_code = match arrangement {
                Arrangement::ApprovedAwaitingActivation => {
                    state::TeamStatusCode::UpdatePendingActivation
                }
                _ => state::TeamStatusCode::UpdatePendingApproval,
            };
            assert_eq!(
                text(&team["PendingUpdate"], "StatusCode"),
                expected_code.as_wire(),
                "case {label:?}: the requested version is not in the arranged stage: {team:?}"
            );
        }
    }

    arranged
}

/// One row of the refusal table.
struct RefusalCase {
    case: &'static str,
    arrangement: Arrangement,
    asked: Asked,
    /// The status the refusal must report for the version asked for.
    reported: &'static str,
    /// The statuses the refusal must name as the ones this operation deletes that version
    /// in.
    accepted: &'static [&'static str],
}

/// The statuses this operation deletes each of a team's two versions in. Every token is
/// one `ApprovalTeamStatus` declares (`smithy_query(query="shape",
/// shape="ApprovalTeamStatus")`: `ACTIVE`, `INACTIVE`, `DELETING`, `PENDING`), which
/// `the_statuses_the_refusals_name_are_ones_the_model_declares` below pins; the operation
/// documents the two it deletes in as an inactive team and a team draft
/// (`smithy_query(query="operation", operation="DeleteInactiveApprovalTeamVersion")`).
const LIVE_ACCEPTED: &[&str] = &["INACTIVE", "PENDING"];
/// A version the team was asked to approve is deleted only once it is one the team will
/// never move to, which `PendingUpdate$Status` reports as `INACTIVE`.
const REQUESTED_ACCEPTED: &[&str] = &["INACTIVE"];

fn refusal_cases() -> Vec<RefusalCase> {
    vec![
        RefusalCase {
            case: "the version an active team is running on",
            arrangement: Arrangement::Active,
            asked: Asked::Live,
            reported: "ACTIVE",
            accepted: LIVE_ACCEPTED,
        },
        RefusalCase {
            case: "the version of a team whose approvers are answering its deletion",
            arrangement: Arrangement::DeletionAwaitingApproval,
            asked: Asked::Live,
            reported: "DELETING",
            accepted: LIVE_ACCEPTED,
        },
        RefusalCase {
            case: "the version of a team inside the window its approval started",
            arrangement: Arrangement::DeletionApproved,
            asked: Asked::Live,
            reported: "DELETING",
            accepted: LIVE_ACCEPTED,
        },
        RefusalCase {
            // The TEAM reads PENDING for as long as the handshake runs, but the version it
            // is running on is the activated one its approvers already approved, which is
            // the status this refusal is about.
            case: "the version a team runs on while a change awaits its approval",
            arrangement: Arrangement::AwaitingApproval,
            asked: Asked::Live,
            reported: "ACTIVE",
            accepted: LIVE_ACCEPTED,
        },
        RefusalCase {
            case: "the version a team's approvers are still deciding",
            arrangement: Arrangement::AwaitingApproval,
            asked: Asked::Requested,
            reported: "PENDING",
            accepted: REQUESTED_ACCEPTED,
        },
        RefusalCase {
            case: "the version the approvers approved and the clock has not activated",
            arrangement: Arrangement::ApprovedAwaitingActivation,
            asked: Asked::Requested,
            reported: "PENDING",
            accepted: REQUESTED_ACCEPTED,
        },
    ]
}

/// The rule, over the whole table.
#[tokio::test]
async fn a_refusal_never_names_the_status_it_reports_among_the_ones_it_accepts() {
    for case in refusal_cases() {
        let label = case.case;
        let harness = Harness::new();
        let arranged = arrange(&harness, label, case.arrangement).await;
        let asked_for = arranged.version(case.asked);

        let before = stored_status(&harness, &arranged.arn);
        let (status, body) = delete_version(&harness, &arranged.arn, &asked_for).await;
        assert_eq!(
            status, 409,
            "case {label:?}: expected HTTP 409, got {status} with {body:?}"
        );
        assert_eq!(
            error_code(&body),
            "ConflictException",
            "case {label:?}: expected error code ConflictException, got {body:?}"
        );

        let message = text(&body, "Message");
        assert!(
            message.contains(&arranged.arn) && message.contains(&asked_for),
            "case {label:?}: the refusal names neither the team nor the version: {message:?}"
        );
        let (reported, accepted) = status_claims(&message);
        assert_eq!(
            reported, case.reported,
            "case {label:?}: expected the refusal to report {:?}, got {reported:?} in \
             {message:?}",
            case.reported
        );
        let expected: BTreeSet<String> = case.accepted.iter().map(|s| (*s).to_string()).collect();
        assert_eq!(
            accepted, expected,
            "case {label:?}: expected the refusal to accept {expected:?}, got {accepted:?} in \
             {message:?}"
        );
        assert!(
            !accepted.contains(&reported),
            "case {label:?}: the refusal reports {reported:?} and calls it deletable in the same \
             sentence: {message:?}"
        );

        // The version's status, as the service itself reports it to a reader.
        let (status, team) = harness.get(&arranged.arn).await;
        assert_eq!(status, 200, "case {label:?}: get returned {team:?}");
        if matches!(case.asked, Asked::Requested) {
            assert_eq!(
                text(&team["PendingUpdate"], "Status"),
                reported,
                "case {label:?}: the refusal reports a status the read does not: {team:?}"
            );
        }

        // A refused delete is a refusal: nothing moved.
        assert_eq!(
            stored_status(&harness, &arranged.arn),
            before,
            "case {label:?}: the stored team changed under a call that must change nothing"
        );
        assert_eq!(
            text(&team, "VersionId"),
            arranged.live_version,
            "case {label:?}: the team's live version moved under a refusal: {team:?}"
        );
    }
}

/// Which version the follow-through row drives into an accepted status, and how.
#[derive(Clone, Copy, Debug)]
enum Accepted {
    /// The version a team was asked to approve, after the update session that decides it
    /// is cancelled — the remedy the refusal above offers, which leaves the requested
    /// version `INACTIVE`.
    RequestedAfterCancellation,
    /// The version a team that has never been activated is running on: the team draft,
    /// `PENDING`.
    LiveDraft,
}

/// The refusals are taken at their word: a version in a status they name as deletable is
/// deleted, with the 200 an accepted delete answers.
#[tokio::test]
async fn a_version_in_a_status_a_refusal_accepts_is_deleted() {
    for row in [Accepted::RequestedAfterCancellation, Accepted::LiveDraft] {
        let label = format!("{row:?}");
        let harness = Harness::new();

        let (arn, asked_for, expected_status, accepted, team_survives) = match row {
            Accepted::RequestedAfterCancellation => {
                let arranged = arrange(&harness, &label, Arrangement::AwaitingApproval).await;
                let session_arn = arranged
                    .session_arn
                    .clone()
                    .expect("the session the change was put in");
                let (status, cancelled) = cancel_session(&harness, &session_arn).await;
                assert_eq!(
                    status, 200,
                    "case {label:?}: cancel session returned {cancelled:?}"
                );
                (
                    arranged.arn.clone(),
                    arranged.version(Asked::Requested),
                    state::TeamStatus::Inactive,
                    REQUESTED_ACCEPTED,
                    true,
                )
            }
            Accepted::LiveDraft => {
                let (status, created) = harness.create(&create_body("accepted-status")).await;
                assert_eq!(status, 200, "case {label:?}: create returned {created:?}");
                let arn = text(&created, "Arn");
                // Hold the approvers' responses past the end of this test, so the version
                // is still the never-activated draft when the delete is issued.
                move_invitation_responses(&harness, &arn, Duration::from_secs(3600), true);
                let asked_for = text(&created, "VersionId");
                (
                    arn,
                    asked_for,
                    state::TeamStatus::Pending,
                    LIVE_ACCEPTED,
                    false,
                )
            }
        };

        // The status the refusals name as deletable is the one the read reports.
        let (status, team) = harness.get(&arn).await;
        assert_eq!(status, 200, "case {label:?}: get returned {team:?}");
        let reported = match row {
            Accepted::RequestedAfterCancellation => text(&team["PendingUpdate"], "Status"),
            Accepted::LiveDraft => text(&team, "Status"),
        };
        assert_eq!(
            reported,
            expected_status.as_wire(),
            "case {label:?}: expected the version to read {}, got {reported:?} in {team:?}",
            expected_status.as_wire()
        );
        assert!(
            accepted.contains(&reported.as_str()),
            "case {label:?}: {reported:?} is not a status this operation's refusals accept for \
             this version: {accepted:?}"
        );

        let (status, body) = delete_version(&harness, &arn, &asked_for).await;
        assert_eq!(
            status, 200,
            "case {label:?}: expected HTTP 200, got {status} with {body:?}"
        );

        let (status, team) = harness.get(&arn).await;
        if team_survives {
            assert_eq!(
                status, 200,
                "case {label:?}: the team must survive the delete: {team:?}"
            );
            assert!(
                team.get("PendingUpdate").is_none(),
                "case {label:?}: the deleted version is still reported: {team:?}"
            );
        } else {
            assert_eq!(
                status, 404,
                "case {label:?}: the deleted team is still reported: {team:?}"
            );
            assert_eq!(
                stored_status(&harness, &arn),
                None,
                "case {label:?}: the store still holds the deleted version"
            );
        }
    }
}

/// Every operation of this service a refusal of this operation can offer as the remedy.
/// A clause naming one of them is a claim that the call is SERVED in the state the refusal
/// reports, so every row below asserts exactly which of them its clause names — and calls
/// the ones it does.
const REMEDY_OPERATIONS: [&str; 2] = ["CancelSession", "StartActiveApprovalTeamDeletion"];

/// The clause a refusal states after its status claim, without the closing stop. The
/// sentence is `"… so it cannot be deleted by <operation>; <remedy>."`, so the remedy is
/// what follows the semicolon.
fn remedy_clause(message: &str) -> String {
    let clause = message
        .split_once("; ")
        .unwrap_or_else(|| panic!("the refusal states no remedy: {message:?}"))
        .1;
    clause
        .strip_suffix('.')
        .unwrap_or_else(|| panic!("the refusal's remedy is not a sentence: {message:?}"))
        .to_string()
}

/// Bring a REQUESTED deletion to the stage a row needs, by moving only the DUE INSTANT the
/// approvers' answer is owed at: out past the end of the row while the request must stay
/// unanswered, or into the past so the next call materialises the approval. The window that
/// approval starts runs for the days the request named, so the removal it owes stays past
/// the end of the row either way, and the approval itself is the service's own.
fn reach_deletion_stage(harness: &Harness, team_arn: &str, approved: bool) {
    if approved {
        harness.with_pending_deletion(team_arn, |deletion| {
            deletion.approval_due = Some(SystemTime::now() - Duration::from_secs(1));
        });
    } else {
        harness.postpone_deletion_approval(team_arn);
    }
}

/// Pull the end of a recorded pending window into the past, leaving the approval exactly
/// where it stands, so the removal is owed only if the team has approved the deletion. Only
/// the recorded instant is moved; the removal itself is the service's own.
fn elapse_window(harness: &Harness, team_arn: &str) {
    harness.with_pending_deletion(team_arn, |deletion| {
        deletion.completion_time = SystemTime::now() - Duration::from_secs(1);
    });
}

/// The `SessionArn` of the one DELETION session a team was asked its deletion in: the
/// session whose `ActionName` is the operation that starts one, as `ListSessions` reports
/// it ([`team_sessions`]).
async fn deletion_session(harness: &Harness, team_arn: &str, label: &str) -> String {
    let sessions: Vec<String> = team_sessions(harness, team_arn)
        .await
        .into_iter()
        .filter(|(action, _)| action == state::SessionKind::Deletion.action_name())
        .map(|(_, session_arn)| session_arn)
        .collect();
    assert_eq!(
        sessions.len(),
        1,
        "case {label:?}: expected the one deletion session, got {sessions:?}"
    );
    sessions[0].clone()
}

/// Hold the stage a change the approvers APPROVED is at: the activation that approval owes
/// comes due a short span later, so the instant it is due at is pushed past the end of the
/// row. Only the DUE INSTANT is moved; the activation itself stays the service's own, and
/// `make_activation_due` is what makes it due again.
fn hold_activation(harness: &Harness, team_arn: &str, label: &str) {
    with_pending_update(harness, team_arn, |update| {
        assert!(
            update.activation_due().is_some(),
            "case {label:?}: the change carries no activation, so this is not the approved \
             stage"
        );
        update.activation_time = SystemTime::now() + Duration::from_secs(3600);
    });
}

/// What a row does with the remedy it was given, once every operation its clause names has
/// been called and has answered.
#[derive(Clone, Copy, Debug)]
enum FollowThrough {
    /// `StartActiveApprovalTeamDeletion` was served: the window it opens is what the team
    /// reports from here.
    DeletionWindowOpened,
    /// No operation is named: the removal the window the team is already inside ends in is
    /// what ends this state, so the window's end is made due and the team is gone.
    WindowRemovesTeam,
    /// `CancelSession` was served: the version the approvers were deciding is one the team
    /// will never move to, which is a status this operation deletes.
    CancellationAbandonsRequestedVersion,
    /// `CancelSession` was served: the team is no longer answering a change or a requested
    /// deletion, so it is `ACTIVE` and its deletion can be started.
    CancellationReturnsTeamToActive,
    /// No operation is named — and the session that decided the change refuses a
    /// cancellation at this stage, which is why none can be. The activation the clock owes
    /// is what ends the state: the approved version becomes the team's live one.
    ActivationMakesRequestedVersionLive,
    /// The same state, read on the live version: once the approved change is activated the
    /// team is `ACTIVE` again and its deletion can be started.
    ActivationReturnsTeamToActive,
}

/// One row of the remedy table: the state the delete is refused in, which version it asked
/// for, the operations the remedy may name there, and the follow-through that takes the
/// refusal at its word.
struct RemedyCase {
    case: &'static str,
    arrangement: Arrangement,
    asked: Asked,
    names: &'static [&'static str],
    follow_through: FollowThrough,
}

fn remedy_cases() -> Vec<RemedyCase> {
    vec![
        RemedyCase {
            case: "the version an active team is running on",
            arrangement: Arrangement::Active,
            asked: Asked::Live,
            names: &["StartActiveApprovalTeamDeletion"],
            follow_through: FollowThrough::DeletionWindowOpened,
        },
        RemedyCase {
            // The team is `DELETING` the moment the deletion is REQUESTED, and the window
            // runs from the APPROVAL, so at this stage the team is inside no window and no
            // removal is owed at any instant: what ends the state is the cancellation of
            // the session the request was put in.
            case: "the version of a team whose approvers are answering its deletion",
            arrangement: Arrangement::DeletionAwaitingApproval,
            asked: Asked::Live,
            names: &["CancelSession"],
            follow_through: FollowThrough::CancellationReturnsTeamToActive,
        },
        RemedyCase {
            case: "the version of a team inside the window its approval started",
            arrangement: Arrangement::DeletionApproved,
            asked: Asked::Live,
            names: &[],
            follow_through: FollowThrough::WindowRemovesTeam,
        },
        RemedyCase {
            case: "the version a team's approvers are still deciding",
            arrangement: Arrangement::AwaitingApproval,
            asked: Asked::Requested,
            names: &["CancelSession"],
            follow_through: FollowThrough::CancellationAbandonsRequestedVersion,
        },
        RemedyCase {
            case: "the version a team runs on while a change awaits its approval",
            arrangement: Arrangement::AwaitingApproval,
            asked: Asked::Live,
            names: &["CancelSession"],
            follow_through: FollowThrough::CancellationReturnsTeamToActive,
        },
        RemedyCase {
            case: "the version the approvers approved and the clock has not activated",
            arrangement: Arrangement::ApprovedAwaitingActivation,
            asked: Asked::Requested,
            names: &[],
            follow_through: FollowThrough::ActivationMakesRequestedVersionLive,
        },
        RemedyCase {
            case: "the version a team runs on while an approved change activates",
            arrangement: Arrangement::ApprovedAwaitingActivation,
            asked: Asked::Live,
            names: &[],
            follow_through: FollowThrough::ActivationReturnsTeamToActive,
        },
    ]
}

/// The remedy rule, over the whole table.
#[tokio::test]
async fn every_operation_a_refusal_offers_as_the_remedy_serves_that_caller() {
    // The clause each row was given, so the two stages of ONE handshake can be shown to
    // earn the remedy their own stage serves rather than one sentence covering both.
    let mut clauses: BTreeMap<&'static str, String> = BTreeMap::new();

    for case in remedy_cases() {
        let label = case.case;
        let harness = Harness::new();
        let arranged = arrange(&harness, label, case.arrangement).await;
        if matches!(case.arrangement, Arrangement::ApprovedAwaitingActivation) {
            hold_activation(&harness, &arranged.arn, label);
        }
        let asked_for = arranged.version(case.asked);

        let (status, body) = delete_version(&harness, &arranged.arn, &asked_for).await;
        assert_eq!(
            status, 409,
            "case {label:?}: expected HTTP 409, got {status} with {body:?}"
        );
        assert_eq!(
            error_code(&body),
            "ConflictException",
            "case {label:?}: expected error code ConflictException, got {body:?}"
        );
        let clause = remedy_clause(&text(&body, "Message"));
        assert!(
            !clause.is_empty(),
            "case {label:?}: the refusal states an empty remedy"
        );

        // Exactly the operations this state serves are named — no more, so the caller is
        // never sent to a call that answers them a refusal as well.
        for operation in REMEDY_OPERATIONS {
            let named = case.names.contains(&operation);
            assert_eq!(
                clause.contains(operation),
                named,
                "case {label:?}: the remedy {clause:?} {} {operation}, which this state {}",
                if named { "does not name" } else { "names" },
                if named { "serves" } else { "refuses" }
            );
        }

        // Taken at its word: each named operation is CALLED, by the same caller, against
        // the state the refusal was raised in.
        for operation in case.names {
            let (status, answered) = match *operation {
                "CancelSession" => {
                    let session_arn = arranged
                        .session_arn
                        .clone()
                        .expect("the session the request was put to the approvers in");
                    cancel_session(&harness, &session_arn).await
                }
                "StartActiveApprovalTeamDeletion" => {
                    harness.start_deletion(&arranged.arn, None).await
                }
                other => panic!("case {label:?}: the remedy names {other:?}, which no row calls"),
            };
            assert_eq!(
                status, 200,
                "case {label:?}: the remedy {clause:?} names {operation}, which answered that \
                 same caller {status} with {answered:?}"
            );
        }

        follow_through(&harness, &arranged, case.asked, case.follow_through, label).await;
        clauses.insert(label, clause);
    }

    // The two stages of the SAME handshake are two states, so each earns the remedy its
    // own stage serves: the clause written for the stage where the approvers are still
    // answering cannot be the one stated once they have answered.
    for (answering, approved) in [
        (
            "the version a team's approvers are still deciding",
            "the version the approvers approved and the clock has not activated",
        ),
        (
            "the version a team runs on while a change awaits its approval",
            "the version a team runs on while an approved change activates",
        ),
        (
            "the version of a team whose approvers are answering its deletion",
            "the version of a team inside the window its approval started",
        ),
    ] {
        assert_ne!(
            clauses.get(answering),
            clauses.get(approved),
            "the refusal states one remedy for both stages of one handshake: {:?}",
            clauses.get(answering)
        );
    }
}

/// Take one row's remedy at its word beyond the call itself: the state the clause promises
/// is reached, and the version the refusal refused really is one a path of this service
/// moves.
async fn follow_through(
    harness: &Harness,
    arranged: &Arranged,
    asked: Asked,
    follow_through: FollowThrough,
    label: &str,
) {
    let arn = arranged.arn.clone();
    match follow_through {
        FollowThrough::DeletionWindowOpened => {
            let (status, team) = harness.get(&arn).await;
            assert_eq!(status, 200, "case {label:?}: get returned {team:?}");
            assert_eq!(
                text(&team, "Status"),
                state::TeamStatus::Deleting.as_wire(),
                "case {label:?}: the remedy opened no deletion window: {team:?}"
            );
        }
        FollowThrough::WindowRemovesTeam => {
            // The window the team is already inside is what ends this state: its end is
            // made due, and the removal itself is the service's own.
            harness.expire_deletion_window(&arn);
            let (status, team) = harness.get(&arn).await;
            assert_eq!(
                status, 404,
                "case {label:?}: the window the remedy names removed no team: {team:?}"
            );
            assert_eq!(
                error_code(&team),
                "ResourceNotFoundException",
                "case {label:?}: expected ResourceNotFoundException, got {team:?}"
            );
            assert_eq!(
                stored_status(harness, &arn),
                None,
                "case {label:?}: the store still holds the removed team"
            );
        }
        FollowThrough::CancellationAbandonsRequestedVersion => {
            let requested = arranged.version(Asked::Requested);
            let (status, team) = harness.get(&arn).await;
            assert_eq!(status, 200, "case {label:?}: get returned {team:?}");
            assert_eq!(
                text(&team["PendingUpdate"], "Status"),
                state::TeamStatus::Inactive.as_wire(),
                "case {label:?}: the cancelled change is not a version the team will never \
                 move to: {team:?}"
            );
            // And so the very delete the refusal answered is served now.
            let (status, body) = delete_version(harness, &arn, &requested).await;
            assert_eq!(
                status, 200,
                "case {label:?}: the version the remedy abandoned is still refused: {status} \
                 with {body:?}"
            );
            let (status, team) = harness.get(&arn).await;
            assert_eq!(status, 200, "case {label:?}: get returned {team:?}");
            assert!(
                team.get("PendingUpdate").is_none(),
                "case {label:?}: the abandoned version is still reported: {team:?}"
            );
        }
        FollowThrough::CancellationReturnsTeamToActive => {
            let (status, team) = harness.get(&arn).await;
            assert_eq!(status, 200, "case {label:?}: get returned {team:?}");
            assert_eq!(
                text(&team, "Status"),
                state::TeamStatus::Active.as_wire(),
                "case {label:?}: the team is still answering what the remedy ended: {team:?}"
            );
            // With the change ended, the operation that opens a deletion window serves the
            // caller the refusal could not offer it to.
            let (status, started) = harness.start_deletion(&arn, None).await;
            assert_eq!(
                status, 200,
                "case {label:?}: the team's deletion is still refused: {status} with \
                 {started:?}"
            );
        }
        FollowThrough::ActivationMakesRequestedVersionLive
        | FollowThrough::ActivationReturnsTeamToActive => {
            // Why no operation is named: the session that decided the change is terminal,
            // so a cancellation of it answers this caller a refusal.
            let session_arn = arranged
                .session_arn
                .clone()
                .expect("the session the change was put in");
            let (status, refused) = cancel_session(harness, &session_arn).await;
            assert_eq!(
                status, 409,
                "case {label:?}: the session the refusal does not offer answered {status} \
                 with {refused:?}"
            );
            // The transition the refusal states instead: the activation the clock owes.
            make_activation_due(harness, &arn);
            let (status, team) = harness.get(&arn).await;
            assert_eq!(status, 200, "case {label:?}: get returned {team:?}");
            assert_eq!(
                text(&team, "Status"),
                state::TeamStatus::Active.as_wire(),
                "case {label:?}: the activation left the team off ACTIVE: {team:?}"
            );
            assert!(
                team.get("PendingUpdate").is_none(),
                "case {label:?}: the activated change is still reported as pending: {team:?}"
            );
            if matches!(asked, Asked::Requested) {
                assert_eq!(
                    text(&team, "VersionId"),
                    arranged.version(Asked::Requested),
                    "case {label:?}: the approved version did not become the live one: {team:?}"
                );
            } else {
                // The live version the refusal was about: its team is ACTIVE again, so the
                // operation that opens a deletion window now serves this caller.
                let (status, started) = harness.start_deletion(&arn, None).await;
                assert_eq!(
                    status, 200,
                    "case {label:?}: the team's deletion is still refused: {status} with \
                     {started:?}"
                );
            }
        }
    }
}

/// Which stage of the DELETION handshake the delete is refused at. The team reports
/// `DELETING` at both, so the token tells them apart nowhere.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum DeletionStage {
    /// The request is with the team's approvers and they have not answered it: the team
    /// reports `DELETING` with `DELETE_PENDING_APPROVAL`.
    AwaitingApproval,
    /// The approvers approved the request, which is what starts the pending window.
    Approved,
}

/// One row of the deletion-handshake table: the stage the refusal is raised at, the window
/// the request named, and the team it was asked of.
struct DeletionRemedyCase {
    case: &'static str,
    stage: DeletionStage,
    /// `PendingWindowDays` as the request names it; `None` leaves the member absent, so the
    /// service records its own default window.
    requested_days: Option<i64>,
    approvers: usize,
    min_approvals: i64,
}

fn deletion_remedy_cases() -> Vec<DeletionRemedyCase> {
    vec![
        DeletionRemedyCase {
            case: "the window left absent, one approver, M = N, unanswered",
            stage: DeletionStage::AwaitingApproval,
            requested_days: None,
            approvers: 1,
            min_approvals: 1,
        },
        DeletionRemedyCase {
            case: "the shortest window a day count names, two approvers, M below N, unanswered",
            stage: DeletionStage::AwaitingApproval,
            requested_days: Some(1),
            approvers: 2,
            min_approvals: 1,
        },
        DeletionRemedyCase {
            // `MAX_PENDING_WINDOW_DAYS` is the longest window this service records, so the
            // removal it would owe is the furthest out any request can put it.
            case: "the longest window this service records, three approvers, M = N, unanswered",
            stage: DeletionStage::AwaitingApproval,
            requested_days: Some(i64::from(state::MAX_PENDING_WINDOW_DAYS)),
            approvers: 3,
            min_approvals: 3,
        },
        DeletionRemedyCase {
            case: "the window left absent, one approver, M = N, approved",
            stage: DeletionStage::Approved,
            requested_days: None,
            approvers: 1,
            min_approvals: 1,
        },
        DeletionRemedyCase {
            case: "a week named explicitly, two approvers, M = N, approved",
            stage: DeletionStage::Approved,
            requested_days: Some(7),
            approvers: 2,
            min_approvals: 2,
        },
        DeletionRemedyCase {
            case: "the longest window this service records, three approvers, approved",
            stage: DeletionStage::Approved,
            requested_days: Some(i64::from(state::MAX_PENDING_WINDOW_DAYS)),
            approvers: 3,
            min_approvals: 1,
        },
    ]
}

/// A team whose deletion has been requested, arranged at the stage one row needs.
struct DeletingTeam {
    arn: String,
    live_version: String,
    session_arn: String,
}

/// Create an ACTIVE team, ask for its deletion, and bring the handshake to the row's stage.
async fn arrange_requested_deletion(
    harness: &Harness,
    name: &str,
    case: &DeletionRemedyCase,
) -> DeletingTeam {
    let label = case.case;
    let (status, created) =
        create_described_team(harness, name, case.approvers, case.min_approvals, "a team").await;
    assert_eq!(status, 200, "case {label:?}: create returned {created:?}");
    let arn = text(&created, "Arn");

    // The invitation responses the clock owes are made due, so the team activates without
    // a test waiting for them.
    move_invitation_responses(harness, &arn, Duration::from_secs(1), false);
    let (status, team) = harness.get(&arn).await;
    assert_eq!(status, 200, "case {label:?}: get returned {team:?}");
    assert_eq!(
        text(&team, "Status"),
        state::TeamStatus::Active.as_wire(),
        "case {label:?}: the team did not activate: {team:?}"
    );
    let live_version = text(&team, "VersionId");

    let body = case
        .requested_days
        .map(|days| json!({ "PendingWindowDays": days }));
    let (status, started) = harness.start_deletion(&arn, body).await;
    assert_eq!(
        status, 200,
        "case {label:?}: start deletion returned {status} with {started:?}"
    );
    reach_deletion_stage(harness, &arn, matches!(case.stage, DeletionStage::Approved));
    let session_arn = deletion_session(harness, &arn, label).await;

    // The stage the row needs, as the service itself reports it: the request is pending the
    // team's approval, or the approval is recorded and nothing is pending it.
    let (status, team) = harness.get(&arn).await;
    assert_eq!(status, 200, "case {label:?}: get returned {team:?}");
    assert_eq!(
        text(&team, "Status"),
        state::TeamStatus::Deleting.as_wire(),
        "case {label:?}: the team's deletion was not requested: {team:?}"
    );
    match case.stage {
        DeletionStage::AwaitingApproval => assert_eq!(
            text(&team, "StatusCode"),
            state::TeamStatusCode::DeletePendingApproval.as_wire(),
            "case {label:?}: the deletion is not waiting on the approvers: {team:?}"
        ),
        DeletionStage::Approved => assert!(
            team.get("StatusCode").is_none_or(Value::is_null),
            "case {label:?}: the deletion is still pending an approval: {team:?}"
        ),
    }
    let (status, session) = get_session(harness, &session_arn).await;
    assert_eq!(status, 200, "case {label:?}: get session returned {session:?}");
    let reported = text(&session, "Status");
    match case.stage {
        // The two tokens an OUTSTANDING session reports: one still waiting for its own
        // activation, one already with its approvers. `CancelSession` ends either
        // (`crate::state::SessionStatus::is_outstanding`), so the stage is the same for
        // both.
        DeletionStage::AwaitingApproval => {
            let outstanding = [state::SessionStatus::Creating, state::SessionStatus::Pending]
                .map(state::SessionStatus::as_wire);
            assert!(
                outstanding.contains(&reported.as_str()),
                "case {label:?}: expected the deletion session to be outstanding \
                 ({outstanding:?}), got {session:?}"
            );
        }
        DeletionStage::Approved => assert_eq!(
            reported,
            state::SessionStatus::Approved.as_wire(),
            "case {label:?}: expected the deletion session to carry the approval, got \
             {session:?}"
        ),
    }

    DeletingTeam {
        arn,
        live_version,
        session_arn,
    }
}

/// The remedy rule over the DELETION handshake's own class: the clause a `DELETING` team's
/// refusal states is read off the STAGE the handshake has reached, never off the status the
/// team reports at both stages.
#[tokio::test]
async fn the_remedy_a_deleting_team_earns_is_the_one_its_stage_serves() {
    // The clauses each stage was given, so a stage can be shown to state ONE remedy across
    // its rows and the two stages can be shown not to share it.
    let mut clauses: BTreeMap<DeletionStage, BTreeSet<String>> = BTreeMap::new();

    for (index, case) in deletion_remedy_cases().into_iter().enumerate() {
        let label = case.case;
        let harness = Harness::new();
        let team =
            arrange_requested_deletion(&harness, &format!("deletion-remedy-{index}"), &case).await;

        let (status, body) = delete_version(&harness, &team.arn, &team.live_version).await;
        assert_eq!(
            status, 409,
            "case {label:?}: expected HTTP 409, got {status} with {body:?}"
        );
        assert_eq!(
            error_code(&body),
            "ConflictException",
            "case {label:?}: expected error code ConflictException, got {body:?}"
        );
        let message = text(&body, "Message");
        assert!(
            message.contains(&team.arn) && message.contains(&team.live_version),
            "case {label:?}: the refusal names neither the team nor the version: {message:?}"
        );
        let (reported, _) = status_claims(&message);
        assert_eq!(
            reported,
            state::TeamStatus::Deleting.as_wire(),
            "case {label:?}: expected the refusal to report DELETING, got {reported:?} in \
             {message:?}"
        );
        let clause = remedy_clause(&message);

        // The one operation that could be offered here is the one that ends the session the
        // request was put in, and it is named exactly where that session is still
        // outstanding — which is the stage, not the status.
        let serves_cancellation = matches!(case.stage, DeletionStage::AwaitingApproval);
        assert_eq!(
            clause.contains("CancelSession"),
            serves_cancellation,
            "case {label:?}: the remedy {clause:?} {} CancelSession, which this stage {}",
            if serves_cancellation {
                "does not name"
            } else {
                "names"
            },
            if serves_cancellation {
                "serves"
            } else {
                "refuses"
            }
        );

        match case.stage {
            DeletionStage::AwaitingApproval => {
                // The window no clause may promise here: with the recorded end of it behind
                // us the team is still here, because the window runs from an approval this
                // deletion does not carry — so no removal is owed at any instant.
                elapse_window(&harness, &team.arn);
                for read in 1..=2 {
                    let (status, still_there) = harness.get(&team.arn).await;
                    assert_eq!(
                        status, 200,
                        "case {label:?}, read {read}: a deletion nobody approved removed \
                         the team: {status} with {still_there:?}"
                    );
                    assert_eq!(
                        text(&still_there, "StatusCode"),
                        state::TeamStatusCode::DeletePendingApproval.as_wire(),
                        "case {label:?}, read {read}: the deletion left its stage under a \
                         read: {still_there:?}"
                    );
                }

                // The operation the clause does name, called by the same caller against the
                // same state.
                let (status, cancelled) = cancel_session(&harness, &team.session_arn).await;
                assert_eq!(
                    status, 200,
                    "case {label:?}: the remedy {clause:?} names CancelSession, which \
                     answered that same caller {status} with {cancelled:?}"
                );
                let (status, active) = harness.get(&team.arn).await;
                assert_eq!(status, 200, "case {label:?}: get returned {active:?}");
                assert_eq!(
                    text(&active, "Status"),
                    state::TeamStatus::Active.as_wire(),
                    "case {label:?}: the abandoned deletion left the team off ACTIVE: \
                     {active:?}"
                );
                assert_eq!(
                    text(&active, "StatusCode"),
                    state::TeamStatusCode::DeleteFailedApproval.as_wire(),
                    "case {label:?}: wrong StatusCode after an abandoned deletion: {active:?}"
                );
                // And the state really ended: the team can be asked to be deleted again.
                let (status, again) = harness.start_deletion(&team.arn, None).await;
                assert_eq!(
                    status, 200,
                    "case {label:?}: the team the remedy freed is still refused: {status} \
                     with {again:?}"
                );
            }
            DeletionStage::Approved => {
                // Why no operation is named here: the session that decided the deletion is
                // terminal, so a cancellation of it answers this caller a refusal.
                let (status, refused) = cancel_session(&harness, &team.session_arn).await;
                assert_eq!(
                    status, 409,
                    "case {label:?}: the session the refusal does not offer answered \
                     {status} with {refused:?}"
                );
                // The transition the clause states instead: the removal the end of the
                // approved window owes.
                elapse_window(&harness, &team.arn);
                let (status, gone) = harness.get(&team.arn).await;
                assert_eq!(
                    status, 404,
                    "case {label:?}: the window the remedy names removed no team: {status} \
                     with {gone:?}"
                );
                assert_eq!(
                    error_code(&gone),
                    "ResourceNotFoundException",
                    "case {label:?}: expected ResourceNotFoundException, got {gone:?}"
                );
                assert_eq!(
                    stored_status(&harness, &team.arn),
                    None,
                    "case {label:?}: the store still holds the removed team"
                );
            }
        }

        clauses.entry(case.stage).or_default().insert(clause);
    }

    // Each stage states ONE clause across every row — the sentence is read off the stage,
    // so it cannot vary with the window the request named or the team it was asked of — and
    // the two stages do not share it.
    for stage in [DeletionStage::AwaitingApproval, DeletionStage::Approved] {
        let stated = clauses.get(&stage).cloned().unwrap_or_default();
        assert_eq!(
            stated.len(),
            1,
            "case {stage:?}: the stage states more than one remedy across its rows: \
             {stated:?}"
        );
    }
    assert_ne!(
        clauses.get(&DeletionStage::AwaitingApproval),
        clauses.get(&DeletionStage::Approved),
        "the refusal states one remedy for both stages of the deletion handshake: {:?}",
        clauses.get(&DeletionStage::AwaitingApproval)
    );
}

/// Every status token these refusals name is one the model declares, read off this
/// service's own `ApprovalTeamStatus` rendering rather than written out again.
#[test]
fn the_statuses_the_refusals_name_are_ones_the_model_declares() {
    let declared: BTreeSet<&'static str> = [
        state::TeamStatus::Active,
        state::TeamStatus::Inactive,
        state::TeamStatus::Deleting,
        state::TeamStatus::Pending,
    ]
    .into_iter()
    .map(state::TeamStatus::as_wire)
    .collect();
    for status in LIVE_ACCEPTED
        .iter()
        .chain(REQUESTED_ACCEPTED)
        .chain(["ACTIVE", "DELETING"].iter())
    {
        assert!(
            declared.contains(status),
            "{status:?} is not a status this service's ApprovalTeamStatus declares: {declared:?}"
        );
    }
}
