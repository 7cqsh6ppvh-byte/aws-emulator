// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the IN-USE check `DeleteIdentitySource` makes, over EVERY approver
//! record a stored approval team holds.
//!
//! The rule under test: an identity source that ANY approver record this store holds
//! authenticates through is in use, so the delete is refused with the modelled
//! `ConflictException` (409) and the source stays exactly as it was. A team holds two
//! approver sets and a reference in either one is a reference this store holds: the team's
//! LIVE approvers, and the approvers of the change the team has been asked to approve,
//! which `GetApprovalTeam` reports member-for-member in `PendingUpdate$Approvers` and
//! which activation installs as the live set. So are the approver records of the team's
//! stored SESSIONS, which carry the identity source each approver was asked through and
//! which `GetSession` reports member-for-member in `ApproverResponses$IdentitySourceArn`:
//! nothing rewrites a stored session, so that reference outlives the team approver set it
//! was built from. Once NO stored record references the source — which deleting the team,
//! the remedy the refusal names, brings about, a session being unable to outlive its team —
//! the same call deletes it.
//!
//! The tables span the class the rule generalises over: WHICH stored record holds the
//! reference (a team's live set, its requested set, both, neither, a stored session), where
//! in that record's approver list it sits (first, middle, last), how many approvers and how
//! many sessions hold it, which operation started the session holding it, and whether the
//! change names `Approvers` at all. The expectation of every row is read off what the
//! service itself reports — `GetApprovalTeam` for the team's two approver sets, `GetSession`
//! for a session's approvers — so a row cannot assert a refusal the service's own reads do
//! not call for.
//!
//! Every request goes over the wire through the `MultiServiceRouter` the harness in
//! `approval_team_lifecycle.rs` mounts, so the routes, the URI labels, the error envelope
//! and the HTTP status are all exercised.

use std::time::{Duration, Instant, SystemTime};

use serde_json::{json, Value};
use service_com_amazonaws_mpa_awsfluffycoreservice::state;

use crate::approval_sessions::{get_session, start_baseline};
use crate::approval_team_lifecycle::{encode_label, error_code, text, Harness};
use crate::identity_source_deletion::{create_source, delete_source, listed_status, stored};
use crate::identity_source_detail::get_source;
use crate::pending_team_update::postpone_approval;

/// Slack over a clock-owed span before the transition it owes is expected to have been
/// materialised.
const CLOCK_SLACK: Duration = Duration::from_millis(250);

/// How long a poll loop below gives a clock-owed transition before it gives up. Generous,
/// and nothing a row asserts on: the spans are the service's own
/// ([`state::INVITATION_RESPONSE_DELAY`] and the others beside it) and a transition is
/// materialised by the first call after it falls due, so this bounds only a service that
/// never materialises it at all.
pub(crate) const CLOCK_DEADLINE: Duration = Duration::from_secs(60);

/// How long a poll loop waits before looking again.
pub(crate) const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// Look again until `GetApprovalTeam` reports the team `ACTIVE` — what the clock owes once
/// the invitations of its approvers have been answered — and answer that team read.
///
/// The condition is what the test waits for, not a span of time: a clock-owed transition is
/// materialised by the next call, so how fast the host runs decides only how many times
/// this looks.
pub(crate) async fn wait_until_team_is_active(harness: &Harness, team_arn: &str) -> Value {
    let deadline = Instant::now() + CLOCK_DEADLINE;
    loop {
        let (status, read) = harness.get(team_arn).await;
        assert_eq!(
            status, 200,
            "GetApprovalTeam for {team_arn} returned {status} with {read:?}"
        );
        if text(&read, "Status") == "ACTIVE" {
            return read;
        }
        assert!(
            Instant::now() < deadline,
            "the team {team_arn} is still not ACTIVE: {read:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Look again until the change the team was asked to approve has been ACTIVATED — the
/// clock owes its approval and then its activation, after which the team reports no
/// `PendingUpdate` and is active again on the requested configuration — and answer that
/// team read.
pub(crate) async fn wait_until_update_is_activated(harness: &Harness, team_arn: &str) -> Value {
    let deadline = Instant::now() + CLOCK_DEADLINE;
    loop {
        let (status, read) = harness.get(team_arn).await;
        assert_eq!(
            status, 200,
            "GetApprovalTeam for {team_arn} returned {status} with {read:?}"
        );
        if text(&read, "Status") == "ACTIVE"
            && read.get("PendingUpdate").is_none_or(Value::is_null)
        {
            return read;
        }
        assert!(
            Instant::now() < deadline,
            "the change the team {team_arn} was asked to approve is still not \
             activated: {read:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Look again until `ListIdentitySources` stops reporting the source, the removal the clock
/// owes once the instant a scheduled deletion recorded comes due.
pub(crate) async fn wait_until_source_is_removed(harness: &Harness, arn: &str) {
    let deadline = Instant::now() + CLOCK_DEADLINE;
    loop {
        if listed_status(harness, arn).await.is_none() {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "the removal of the identity source {arn} is still not materialised"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Look again until the instant the accepted delete recorded for the source's removal has
/// PASSED, so what the store does with a removal that is owed and due can be read.
///
/// The instant is the service's own (`IdentitySource::deletion_due`), so this waits for the
/// store's own schedule rather than for a span of time; a record that is already gone is a
/// removal that was certainly due.
pub(crate) async fn wait_until_removal_is_due(harness: &Harness, arn: &str) {
    let deadline = Instant::now() + CLOCK_DEADLINE;
    loop {
        let due = stored(harness, arn).and_then(|(_, due)| due);
        if due.is_none_or(|due| due <= SystemTime::now()) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "the removal instant recorded for the identity source {arn} is still in the \
             future"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Every session `ListSessions` reports for the team, as `(ActionName, SessionArn)` in
/// listing order: the operation that started each session, and the session it started.
pub(crate) async fn team_sessions(harness: &Harness, team_arn: &str) -> Vec<(String, String)> {
    let (status, page) = harness
        .call(
            "POST",
            &format!("/approval-teams/{}/sessions/?List", encode_label(team_arn)),
            Some(json!({})),
        )
        .await;
    assert_eq!(
        status, 200,
        "ListSessions for {team_arn} returned {status} with {page:?}"
    );
    page.get("Sessions")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|session| (text(session, "ActionName"), text(session, "SessionArn")))
        .collect()
}

/// A policy ARN the seeded catalog holds, in the form `PolicyReference$PolicyArn`'s
/// modelled pattern requires.
pub(crate) const POLICY_ARN: &str = "arn:aws:mpa:::aws:policy/IdentityCenter/MPAApprovalTeamPolicy/$DEFAULT";

/// One approver of the team: identity `index`, authenticated by `source_arn`.
pub(crate) fn approver_member(index: usize, source_arn: &str) -> Value {
    json!({
        "PrimaryIdentityId": format!("identity-{index:04}"),
        "PrimaryIdentitySourceArn": source_arn,
    })
}

/// The `PrimaryIdentitySourceArn` of every approver a team read reports, either off the
/// team itself (`member` is `None`) or off the change it has been asked to approve
/// (`Some("PendingUpdate")`).
pub(crate) fn reported_sources(body: &Value, member: Option<&str>) -> Vec<String> {
    let approvers = match member {
        None => &body["Approvers"],
        Some(member) => &body[member]["Approvers"],
    };
    approvers
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|approver| text(approver, "PrimaryIdentitySourceArn"))
        .collect()
}

/// The identity sources `GetSession` reports the session's approvers were asked through,
/// in the order it reports them (`ApproverResponses$IdentitySourceArn`).
pub(crate) async fn session_sources(harness: &Harness, session_arn: &str) -> Vec<String> {
    let (status, session) = get_session(harness, session_arn).await;
    assert_eq!(
        status, 200,
        "GetSession for {session_arn} returned {status} with {session:?}"
    );
    session["ApproverResponses"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|response| text(response, "IdentitySourceArn"))
        .collect()
}

/// Delete the approval team, which is the remedy the in-use refusal names.
///
/// Deleting an ACTIVE team is a request its own approvers approve, so the handshake is
/// started through the operation and only its two clock-owed instants are pulled into the
/// past (the way `active_team_deletion_approval.rs` does); the removal itself — which takes
/// the team's sessions, and the identity-source references they hold, with it — is the
/// service's own.
pub(crate) async fn delete_team(harness: &Harness, team_arn: &str) {
    let (status, body) = harness.start_deletion(team_arn, None).await;
    assert_eq!(
        status, 200,
        "StartActiveApprovalTeamDeletion returned {status} with {body:?}"
    );
    harness.expire_deletion_window(team_arn);
    let (status, read) = harness.get(team_arn).await;
    assert_eq!(
        status, 404,
        "the approved deletion left the team readable: {status} with {read:?}"
    );
}

/// One row of the in-use table.
struct Case {
    case: &'static str,
    /// One entry per approver the team is CREATED with: `true` names the source under
    /// test, `false` the bystander source.
    live: Vec<bool>,
    /// One entry per approver the requested change names, as `(identity index, names the
    /// source under test)`. An entry whose index is one of the live approvers' KEEPS that
    /// approver; any other index ADDS one. `None` names no `Approvers` at all, so the
    /// change carries the set the team already has.
    requested: Option<Vec<(usize, bool)>>,
    /// Whether the delete of the source under test must be refused.
    refused: bool,
}

/// Rows differ along which approver set holds the reference, where in that set it sits,
/// the size of each set, and whether the change names `Approvers`.
fn cases() -> Vec<Case> {
    vec![
        Case {
            case: "the change ADDS the only approver on the source",
            live: vec![false],
            requested: Some(vec![(0, false), (1, true)]),
            refused: true,
        },
        Case {
            case: "the added approver is the FIRST of three in the requested set",
            live: vec![false, false],
            requested: Some(vec![(2, true), (0, false), (1, false)]),
            refused: true,
        },
        Case {
            case: "the added approver is the LAST of three in the requested set",
            live: vec![false, false],
            requested: Some(vec![(0, false), (1, false), (2, true)]),
            refused: true,
        },
        Case {
            case: "the change REPLACES the approver on the source, so only the live set names it",
            live: vec![true],
            requested: Some(vec![(1, false)]),
            refused: true,
        },
        Case {
            case: "both sets name it: the change keeps the live approver on the source",
            live: vec![true, false],
            requested: Some(vec![(0, true), (2, false)]),
            refused: true,
        },
        Case {
            case: "the change names approvers, none of them on the source",
            live: vec![false],
            requested: Some(vec![(0, false), (1, false)]),
            refused: false,
        },
        Case {
            case: "the change names no Approvers and no live approver is on the source",
            live: vec![false, false],
            requested: None,
            refused: false,
        },
        Case {
            case: "the change names no Approvers and a live approver is on the source",
            live: vec![true],
            requested: None,
            refused: true,
        },
    ]
}

/// The rule, over the whole table: the delete is refused exactly when one of the team's
/// two approver sets names the source, and a refused delete leaves the stored source
/// alone.
#[tokio::test]
async fn an_identity_source_either_approver_set_of_a_team_names_is_refused() {
    for (row, case) in cases().into_iter().enumerate() {
        let label = case.case;
        // Creating an identity source and a team is restricted to the organization's
        // management account, so the table runs as it; that gate is tested in
        // `authorization_gate.rs`.
        let harness = Harness::new();
        let bystander = create_source(&harness, 1, 0).await;
        let target = create_source(&harness, 2, 0).await;
        let source_of = |on_target: bool| {
            if on_target {
                target.clone()
            } else {
                bystander.clone()
            }
        };

        let live: Vec<Value> = case
            .live
            .iter()
            .enumerate()
            .map(|(index, &on_target)| approver_member(index, &source_of(on_target)))
            .collect();
        let (status, created) = harness
            .create(&json!({
                "Name": format!("in-use-team-{row}"),
                "Description": "a team whose approvers authenticate through the sources",
                "ApprovalStrategy": { "MofN": { "MinApprovalsRequired": 1 } },
                "Approvers": live,
                "Policies": [{ "PolicyArn": POLICY_ARN }],
            }))
            .await;
        assert_eq!(
            status, 200,
            "case {label:?}: creating the team returned {status} with {created:?}"
        );
        let team_arn = text(&created, "Arn");

        // The change is put to the approvers of an ACTIVE team, so the invitations the
        // clock owes are waited out first.
        tokio::time::sleep(state::INVITATION_RESPONSE_DELAY + CLOCK_SLACK).await;
        let (status, read) = harness.get(&team_arn).await;
        assert_eq!(
            text(&read, "Status"),
            "ACTIVE",
            "case {label:?}: expected an ACTIVE team before the change, got {status} with {read:?}"
        );

        let mut patch = json!({ "Description": "the change the team is asked to approve" });
        if let Some(requested) = case.requested.as_ref() {
            patch["Approvers"] = Value::Array(
                requested
                    .iter()
                    .map(|&(index, on_target)| approver_member(index, &source_of(on_target)))
                    .collect(),
            );
        }
        let (status, updated) = harness.update(&team_arn, &patch).await;
        assert_eq!(
            status, 200,
            "case {label:?}: the update returned {status} with {updated:?}"
        );
        // The change stays waiting on the team's approvers for the rest of the row, so
        // the delete below is decided against a team that really holds two sets.
        postpone_approval(&harness, &team_arn);

        // What the service itself reports for the team is what the row's expectation is
        // read off: both sets, exactly as `GetApprovalTeam` serves them.
        let (status, read) = harness.get(&team_arn).await;
        assert_eq!(
            status, 200,
            "case {label:?}: reading the team back returned {status} with {read:?}"
        );
        let live_sources = reported_sources(&read, None);
        let pending_sources = reported_sources(&read, Some("PendingUpdate"));
        assert!(
            !pending_sources.is_empty(),
            "case {label:?}: the team read reports no PendingUpdate approvers: {read:?}"
        );
        let named = live_sources.contains(&target) || pending_sources.contains(&target);
        assert_eq!(
            named, case.refused,
            "case {label:?}: the team read names the source under test in live \
             {live_sources:?} / pending {pending_sources:?}, expected named = {}",
            case.refused
        );

        let before = stored(&harness, &target);
        let (status, body) = delete_source(&harness, &target).await;
        if case.refused {
            assert_eq!(
                status, 409,
                "case {label:?}: expected HTTP 409, got {status} with {body:?}"
            );
            assert_eq!(
                error_code(&body),
                "ConflictException",
                "case {label:?}: expected error code ConflictException, got {body:?}"
            );
            // The refusal names the source asked for and the team the reference sits on,
            // both read out of the request and the store.
            let message = text(&body, "Message");
            assert!(
                message.contains(&target) && message.contains(&team_arn),
                "case {label:?}: the refusal names the source and the team in neither \
                 part: {message:?}"
            );
            assert_eq!(
                stored(&harness, &target),
                before,
                "case {label:?}: the refused delete changed the stored source, \
                 {before:?} became {:?}",
                stored(&harness, &target)
            );
            assert_eq!(
                listed_status(&harness, &target).await.as_deref(),
                before.map(|(status, _)| status),
                "case {label:?}: the refused delete moved the source's reported status"
            );
        } else {
            assert_eq!(
                status, 200,
                "case {label:?}: expected HTTP 200, got {status} with {body:?}"
            );
            assert_eq!(
                listed_status(&harness, &target).await.as_deref(),
                Some(state::IdentitySourceStatus::Deleting.as_wire()),
                "case {label:?}: the accepted delete did not put the source into DELETING"
            );
        }
        assert!(
            listed_status(&harness, &bystander).await.is_some(),
            "case {label:?}: the call touched the bystander identity source"
        );
    }
}

/// One row of the stored-session table.
struct SessionCase {
    case: &'static str,
    /// One entry per approver the team is CREATED with: `true` names the source under
    /// test, `false` the bystander source. Every session started below asks exactly these
    /// approvers, each through the source its own record names.
    live: Vec<bool>,
    /// Whether a BASELINE session is started over those approvers too, so the reference
    /// sits in two stored sessions started by two different operations.
    baseline: bool,
    /// Whether the delete must be refused once the change that replaces every approver
    /// with one on the bystander source has been activated, so no approver set of any
    /// stored team names the source under test any more.
    refused: bool,
}

/// Rows differ along how many approvers the sessions ask and where in that list the
/// reference sits, how many stored sessions hold it and which operation started each of
/// them, and whether any approver was ever asked through the source at all.
fn session_cases() -> Vec<SessionCase> {
    vec![
        SessionCase {
            case: "the update session alone asks its only approver through the source",
            live: vec![true],
            baseline: false,
            refused: true,
        },
        SessionCase {
            case: "the reference is FIRST of three approvers the stored sessions ask",
            live: vec![true, false, false],
            baseline: true,
            refused: true,
        },
        SessionCase {
            case: "the reference is LAST of three approvers the stored sessions ask",
            live: vec![false, false, true],
            baseline: true,
            refused: true,
        },
        SessionCase {
            case: "two sessions started by two different operations ask through it",
            live: vec![true, false],
            baseline: true,
            refused: true,
        },
        SessionCase {
            case: "a baseline and an update session, neither asking through the source",
            live: vec![false],
            baseline: true,
            refused: false,
        },
        SessionCase {
            case: "one stored session, asking two approvers through the bystander source",
            live: vec![false, false],
            baseline: false,
            refused: false,
        },
    ]
}

/// The rule over the stored SESSIONS: once the team's own approver sets no longer name the
/// source, the delete is refused exactly when a session this store still holds asks an
/// approver through it — the reference `GetSession` reports in
/// `ApproverResponses$IdentitySourceArn` — and a refused delete leaves the stored source
/// alone.
#[tokio::test]
async fn an_identity_source_a_stored_session_asks_an_approver_through_is_refused() {
    for (row, case) in session_cases().into_iter().enumerate() {
        let label = case.case;
        // Creating an identity source and a team is restricted to the organization's
        // management account, so the table runs as it; that gate is tested in
        // `authorization_gate.rs`.
        let harness = Harness::new();
        let bystander = create_source(&harness, 1, 0).await;
        let target = create_source(&harness, 2, 0).await;
        let source_of = |on_target: bool| {
            if on_target {
                target.clone()
            } else {
                bystander.clone()
            }
        };

        let (status, created) = harness
            .create(&json!({
                "Name": format!("session-in-use-team-{row}"),
                "Description": "a team whose sessions ask its approvers through the sources",
                "ApprovalStrategy": { "MofN": { "MinApprovalsRequired": 1 } },
                "Approvers": case
                    .live
                    .iter()
                    .enumerate()
                    .map(|(index, &on_target)| approver_member(index, &source_of(on_target)))
                    .collect::<Vec<Value>>(),
                "Policies": [{ "PolicyArn": POLICY_ARN }],
            }))
            .await;
        assert_eq!(
            status, 200,
            "case {label:?}: creating the team returned {status} with {created:?}"
        );
        let team_arn = text(&created, "Arn");

        // A baseline session is started for an ACTIVE team, and a change is put to an
        // ACTIVE team's approvers, so the row waits for the team to BE active — the
        // invitation responses the clock owes — rather than for a span of time.
        wait_until_team_is_active(&harness, &team_arn).await;

        if case.baseline {
            let (status, started) = start_baseline(&harness, &team_arn, None).await;
            assert_eq!(
                status, 200,
                "case {label:?}: StartApprovalTeamBaseline returned {status} with {started:?}"
            );
            assert!(
                !text(&started, "BaselineSessionArn").is_empty(),
                "case {label:?}: StartApprovalTeamBaseline named no session: {started:?}"
            );
        }

        // The change REPLACES every approver with one on the bystander source, so once it
        // is activated the only records left that can name the source under test are the
        // sessions started before it.
        let (status, updated) = harness
            .update(
                &team_arn,
                &json!({ "Approvers": [approver_member(90, &bystander)] }),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {label:?}: the update returned {status} with {updated:?}"
        );

        // The approval and then the activation of the change are both clock-owed: the row
        // waits for the activation to have happened — no `PendingUpdate` left and the team
        // active again — not for the two spans it takes.
        let read = wait_until_update_is_activated(&harness, &team_arn).await;
        assert_eq!(
            reported_sources(&read, None),
            vec![bystander.clone()],
            "case {label:?}: the activated team's approvers are not the ones the change \
             asked for: {read:?}"
        );

        // What the service itself reports for the team's stored sessions is what the row's
        // expectation is read off: every session `ListSessions` names, read back through
        // `GetSession`.
        let sessions = team_sessions(&harness, &team_arn).await;
        assert!(
            sessions.len() == if case.baseline { 2 } else { 1 },
            "case {label:?}: the team's stored sessions are {sessions:?}"
        );
        let mut asked_through: Vec<String> = Vec::new();
        for (_, session_arn) in &sessions {
            asked_through.extend(session_sources(&harness, session_arn).await);
        }
        assert_eq!(
            asked_through.contains(&target),
            case.refused,
            "case {label:?}: the stored sessions ask their approvers through \
             {asked_through:?}, expected the source under test named = {}",
            case.refused
        );

        let before = stored(&harness, &target);
        let (status, body) = delete_source(&harness, &target).await;
        if case.refused {
            assert_eq!(
                status, 409,
                "case {label:?}: expected HTTP 409, got {status} with {body:?}"
            );
            assert_eq!(
                error_code(&body),
                "ConflictException",
                "case {label:?}: expected error code ConflictException, got {body:?}"
            );
            // The refusal names the source asked for and the team whose session holds the
            // reference — the team whose deletion is the remedy it asks for.
            let message = text(&body, "Message");
            assert!(
                message.contains(&target) && message.contains(&team_arn),
                "case {label:?}: the refusal names the source and the team in neither \
                 part: {message:?}"
            );
            assert_eq!(
                stored(&harness, &target),
                before,
                "case {label:?}: the refused delete changed the stored source, \
                 {before:?} became {:?}",
                stored(&harness, &target)
            );
        } else {
            assert_eq!(
                status, 200,
                "case {label:?}: expected HTTP 200, got {status} with {body:?}"
            );
            assert_eq!(
                listed_status(&harness, &target).await.as_deref(),
                Some(state::IdentitySourceStatus::Deleting.as_wire()),
                "case {label:?}: the accepted delete did not put the source into DELETING"
            );
        }
        assert!(
            listed_status(&harness, &bystander).await.is_some(),
            "case {label:?}: the call touched the bystander identity source"
        );
    }
}

/// The invariant the refusal protects, end to end: no read of this service reports an
/// approver authenticated by an identity source this store no longer holds.
///
/// While the change waits on the team's approvers the live set still names the source, so
/// the delete is refused. Activation never installs an approver set naming a removed
/// source: afterwards no approver set of any stored team names it — but the update session
/// the change was put in still asks an approver through it, and `GetSession` reports that
/// reference, so the source is still in use and the delete is still refused. Deleting the
/// team is the remedy the refusal names and takes the team's sessions with it, so only then
/// is the source removed, and from that instant no read reports it at all.
#[tokio::test]
async fn no_read_reports_an_approver_authenticated_by_a_removed_identity_source() {
    let harness = Harness::new();
    let bystander = create_source(&harness, 1, 0).await;
    let target = create_source(&harness, 2, 0).await;

    let (status, created) = harness
        .create(&json!({
            "Name": "activation-team",
            "Description": "a team one of whose approvers is dropped by the change",
            "ApprovalStrategy": { "MofN": { "MinApprovalsRequired": 1 } },
            "Approvers": [
                approver_member(0, &target),
                approver_member(1, &bystander),
            ],
            "Policies": [{ "PolicyArn": POLICY_ARN }],
        }))
        .await;
    assert_eq!(status, 200, "creating the team returned {created:?}");
    let team_arn = text(&created, "Arn");
    // A change is put to an ACTIVE team's approvers, so the test waits for the team to BE
    // active — the invitation responses the clock owes — rather than for a span of time.
    wait_until_team_is_active(&harness, &team_arn).await;

    // The change DROPS the approver on the source under test, so the requested set does
    // not name it while the live set still does.
    let (status, updated) = harness
        .update(
            &team_arn,
            &json!({ "Approvers": [approver_member(1, &bystander)] }),
        )
        .await;
    assert_eq!(status, 200, "the update returned {status} with {updated:?}");

    let (status, refused) = delete_source(&harness, &target).await;
    assert_eq!(
        status, 409,
        "the live set still names the source, got {status} with {refused:?}"
    );
    assert_eq!(
        error_code(&refused),
        "ConflictException",
        "expected error code ConflictException, got {refused:?}"
    );

    // The approval and then the activation of the change are both clock-owed: the test
    // waits for the activation to have happened, not for the two spans it takes.
    let read = wait_until_update_is_activated(&harness, &team_arn).await;
    assert_eq!(
        reported_sources(&read, None),
        vec![bystander.clone()],
        "the activated team's approvers are not the ones the change asked for: {read:?}"
    );

    // The session the change was put to the team's approvers in: it asks them through the
    // identity sources the LIVE set named when the change was requested, and nothing
    // rewrites a stored session.
    let sessions = team_sessions(&harness, &team_arn).await;
    let update_session = sessions
        .iter()
        .find(|(action, _)| action == state::SessionKind::Update.action_name())
        .map(|(_, arn)| arn.clone())
        .unwrap_or_else(|| {
            panic!("the team's stored sessions name no update session: {sessions:?}")
        });

    // No approver set of any stored team names the source any more, but the stored session
    // still asks an approver through it, so it is still in use.
    assert!(
        session_sources(&harness, &update_session)
            .await
            .contains(&target),
        "the update session no longer reports an approver asked through the source"
    );
    let (status, refused) = delete_source(&harness, &target).await;
    assert_eq!(
        status, 409,
        "a stored session still asks an approver through the source, got {status} \
         with {refused:?}"
    );
    assert!(
        text(&refused, "Message").contains(&team_arn),
        "the refusal does not name the team whose session holds the reference: {refused:?}"
    );
    // Everything the reads report still resolves: the source the session names is one this
    // store holds.
    let (status, detail) = get_source(&harness, &target).await;
    assert_eq!(
        status, 200,
        "the in-use source answered {status} with {detail:?}"
    );

    // The remedy the refusal names: the team's deletion takes its sessions with it, so
    // nothing stored names the source any more and the same call is accepted.
    delete_team(&harness, &team_arn).await;
    let (status, gone) = get_session(&harness, &update_session).await;
    assert_eq!(
        status, 403,
        "a session of the deleted team is still answered: {status} with {gone:?}"
    );
    let (status, body) = delete_source(&harness, &target).await;
    assert_eq!(
        status, 200,
        "nothing stored names the source any more, got {status} with {body:?}"
    );
    // The removal the accepted delete scheduled is clock-owed: the test waits for the
    // source to BE gone, not for the span the service schedules it over.
    wait_until_source_is_removed(&harness, &target).await;
    assert_eq!(
        stored(&harness, &target),
        None,
        "the store still holds the deleted source"
    );
    assert!(
        listed_status(&harness, &bystander).await.is_some(),
        "the run took the bystander identity source with it"
    );
}
