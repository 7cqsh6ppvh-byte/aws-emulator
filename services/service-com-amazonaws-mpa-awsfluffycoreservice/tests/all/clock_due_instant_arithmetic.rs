// SPDX-License-Identifier: CC0-1.0

//! Tests for the arithmetic every clock-owed DUE INSTANT this service records is computed
//! with.
//!
//! The rule under test: a due instant is the CHECKED sum of the handler's own `now` and
//! the span the transition takes, computed before anything is written — the stored
//! instant is exactly that sum, and a `now` the clock cannot represent that sum for
//! records nothing at all (the construction answers `None` / `false`, mints no id and
//! leaves the record it was asked to move exactly as it was), so the calling operation can
//! answer the modelled server error it declares instead of panicking or half-writing a
//! record.
//!
//! The first table spans the class the rule generalises over: every clock-owed instant
//! this store records (an invited approver's response, an identity source's activation and
//! its removal, the approval a requested change waits on and the activation that approval
//! starts, the approval a requested deletion waits on), each against a set of `now` values
//! (the epoch, the real clock, a century after the epoch, and the last instant this
//! platform's `SystemTime` represents, which no span at all can be added to).
//!
//! The second table drives the same rule end to end over the wire, where `now` is the
//! handler's own clock: every instant a write records sits exactly one span after the
//! instant that write stamped on the record, and the transition it owes is materialised
//! once it falls due. Its rows differ along the number of approvers a team is created
//! with, whether a change adds an approver to it, the number of tags the identity source
//! carries and the length of the pending window the team's deletion asks for.
//!
//! Every request in the second table goes over the wire through the `MultiServiceRouter`
//! the harness in `approval_team_lifecycle.rs` mounts, so the routes, the URI labels, the
//! JSON envelope and the HTTP status are all exercised.
//!
//! A handshake records SEVERAL instants, and the rule holds over the whole schedule: the
//! third table spans the instants a change to a team's configuration could be asked for at
//! — including the ones where the approvers' answer alone is representable but the
//! activation that answer starts is not — and the two tests after it put every schedule
//! this service would record through the approval the clock owes, and then one of them end
//! to end over the wire, so an approval the clock records always owes an activation at an
//! instant and the handshake runs to its end.

use std::collections::BTreeMap;
use std::time::{Duration, SystemTime};

use serde_json::{json, Value};
use service_com_amazonaws_mpa_awsfluffycoreservice::ops::start_active_approval_team_deletion::{
    schedule_refusal_error, StartActiveApprovalTeamDeletionErrorModeled,
};
use service_com_amazonaws_mpa_awsfluffycoreservice::state;
use smithy_server_runtime::OperationError;

use crate::approval_sessions::get_session;
use crate::approval_team_lifecycle::{error_code, text, Harness, REGION};
use crate::identity_source_in_use_by_pending_update::{
    wait_until_team_is_active, wait_until_update_is_activated,
};

/// Slack over a clock-owed span before the transition it owes is expected to have been
/// materialised.
const CLOCK_SLACK: Duration = Duration::from_millis(250);

/// An IAM Identity Center instance ARN that satisfies `IdcInstanceArn`'s modelled pattern
/// `^arn:.+:sso:::instance/(?:sso)?ins-[a-zA-Z0-9-.]{16}$`.
fn instance_arn(n: usize) -> String {
    format!("arn:aws:sso:::instance/ssoins-{n:016}")
}

/// A policy ARN the seeded catalog resolves (`state::seeded_policy_catalog` holds the
/// AWS-managed approval-team policy), since an attachment the catalog cannot resolve is
/// refused.
fn policy_arn() -> String {
    "arn:aws:mpa:::aws:policy/IdentityCenter/MPAApprovalTeamPolicy/$DEFAULT".to_string()
}

/// An approver: `(PrimaryIdentityId, PrimaryIdentitySourceArn)`.
///
/// The identity source it authenticates through is numbered well past the sources this
/// suite's own `CreateIdentitySource` calls mint, so the source a row deletes is never one
/// a stored team's approvers use — a deletion of such a source is refused as in use.
fn approver(n: usize) -> (String, String) {
    (
        format!("identity-{n:04}"),
        format!(
            "arn:aws:mpa:{REGION}:{}:identity-source/ids-{:012}",
            engine::emulator_account_id(),
            n + APPROVER_SOURCE_OFFSET
        ),
    )
}

/// How far past the sources this suite creates the approvers' own sources are numbered.
const APPROVER_SOURCE_OFFSET: usize = 900;

/// `Approvers` is `length(min: 1, max: 20)` — the most a team can carry.
const MAX_APPROVERS: usize = 20;

/// The last instant this platform's `SystemTime` represents, found without assuming the
/// clock's width: the offset from the epoch is doubled until it is no longer
/// representable, bisected to the boundary, and its sub-second part filled to the last
/// nanosecond, so adding any span at all has to carry into the seconds.
fn last_representable_instant() -> SystemTime {
    let mut representable = Duration::ZERO;
    let mut beyond = Duration::from_secs(1);
    while SystemTime::UNIX_EPOCH.checked_add(beyond).is_some() {
        representable = beyond;
        beyond = beyond
            .checked_mul(2)
            .expect("a SystemTime ceiling inside Duration's range");
    }
    while beyond - representable > Duration::from_secs(1) {
        let middle = representable + (beyond - representable) / 2;
        if SystemTime::UNIX_EPOCH.checked_add(middle).is_some() {
            representable = middle;
        } else {
            beyond = middle;
        }
    }
    let filled = representable + Duration::new(0, 999_999_999);
    SystemTime::UNIX_EPOCH
        .checked_add(filled)
        .unwrap_or_else(|| SystemTime::UNIX_EPOCH + representable)
}

/// One clock-owed instant this store records.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Owed {
    /// The response an invited approver is owed, through the one path that invites them.
    ApproverResponse,
    /// A new identity source's activation.
    SourceActivation,
    /// The removal a started identity-source deletion owes.
    SourceRemoval,
    /// The approval a requested change to a team waits on.
    UpdateApproval,
    /// The activation the approval of such a change starts, which is scheduled in the
    /// same checked pass as that approval.
    UpdateActivation,
    /// The approval a requested deletion of a team waits on.
    DeletionApproval,
}

/// Every row of the first table.
fn owed_instants() -> Vec<Owed> {
    vec![
        Owed::ApproverResponse,
        Owed::SourceActivation,
        Owed::SourceRemoval,
        Owed::UpdateApproval,
        Owed::UpdateActivation,
        Owed::DeletionApproval,
    ]
}

impl Owed {
    /// The span this transition takes, as `crate::state` fixes it.
    fn span(self) -> Duration {
        match self {
            Self::ApproverResponse => state::INVITATION_RESPONSE_DELAY,
            Self::SourceActivation => state::IDENTITY_SOURCE_ACTIVATION_DELAY,
            Self::SourceRemoval => state::IDENTITY_SOURCE_DELETION_DELAY,
            Self::UpdateApproval => state::UPDATE_APPROVAL_DELAY,
            // The activation is owed its own span after the approval, so a change asked
            // for at `now` owes it both spans later.
            Self::UpdateActivation => {
                state::UPDATE_APPROVAL_DELAY + state::UPDATE_ACTIVATION_DELAY
            }
            Self::DeletionApproval => state::DELETION_APPROVAL_DELAY,
        }
    }

    /// Record this transition from `now`, through the store path the handlers use, and
    /// answer the due instant it recorded — `None` when it recorded nothing at all.
    fn record(
        self,
        store: &mut state::ComAmazonawsMpaAwsfluffycoreserviceState,
        now: SystemTime,
    ) -> Option<SystemTime> {
        match self {
            Self::ApproverResponse => {
                let (identity_id, source_arn) = approver(1);
                let invited = store.invite_requested_approvers(
                    [(identity_id.as_str(), source_arn.as_str())],
                    &[],
                    now,
                )?;
                invited.first().and_then(|a| a.invitation_response_due)
            }
            Self::SourceActivation => fresh_source(now, 1)?.activation_due,
            Self::SourceRemoval => {
                // Only the REMOVAL is asked for at `now`: the source itself is recorded at
                // an instant the clock can always extend.
                let mut source = fresh_source(SystemTime::UNIX_EPOCH, 1)
                    .expect("a source recorded at the epoch");
                if !source.begin_deletion(now) {
                    return None;
                }
                source.deletion_due
            }
            Self::UpdateApproval => {
                state::update_schedule(now).map(|schedule| schedule.approval_due)
            }
            Self::UpdateActivation => {
                state::update_schedule(now).map(|schedule| schedule.activation_time)
            }
            Self::DeletionApproval => {
                state::deletion_schedule(now, state::DEFAULT_PENDING_WINDOW_DAYS)
                    .ok()
                    .map(|schedule| schedule.approval_due)
            }
        }
    }
}

/// A freshly created identity source, as `CreateIdentitySource` records one.
fn fresh_source(now: SystemTime, seq: u64) -> Option<state::IdentitySource> {
    state::IdentitySource::creating(
        state::identity_source_arn(REGION, seq),
        state::IdentitySourceType::IamIdentityCenter,
        instance_arn(1),
        REGION.to_string(),
        BTreeMap::new(),
        now,
        seq,
    )
}

/// The `now` values every row of the first table runs against.
fn clock_instants() -> Vec<(&'static str, SystemTime)> {
    vec![
        ("the epoch", SystemTime::UNIX_EPOCH),
        ("the real clock", SystemTime::now()),
        (
            "a century after the epoch",
            SystemTime::UNIX_EPOCH + Duration::from_secs(100 * 365 * 24 * 60 * 60),
        ),
        (
            "the last instant this clock represents",
            last_representable_instant(),
        ),
    ]
}

/// Over every clock-owed instant and every `now`: the instant recorded is the CHECKED sum
/// of `now` and the transition's span, and a `now` that sum cannot be computed from
/// records nothing.
#[test]
fn every_clock_owed_instant_is_the_checked_sum_of_now_and_its_span() {
    let ceiling = last_representable_instant();
    assert!(
        ceiling.checked_add(Duration::from_nanos(1)).is_none(),
        "the last row must name an instant no span can be added to, but {ceiling:?} takes \
         one more nanosecond"
    );

    for owed in owed_instants() {
        for (label, now) in clock_instants() {
            let case = format!("{owed:?} at {label}");
            let mut store = state::ComAmazonawsMpaAwsfluffycoreserviceState::default();
            let recorded = owed.record(&mut store, now);
            let expected = now.checked_add(owed.span());
            assert_eq!(
                recorded, expected,
                "case {case:?}: expected the due instant {expected:?}, got {recorded:?}"
            );
            if now == ceiling {
                assert!(
                    recorded.is_none(),
                    "case {case:?}: an instant the clock cannot extend must record no due \
                     instant at all, got {recorded:?}"
                );
            }
        }
    }
}

/// The other half of the rule: when the sum cannot be computed, nothing is written — no
/// `ApproverId` is minted and the record a deletion was asked for is left exactly as it
/// was, so the calling operation's refusal leaves the store as it found it.
#[test]
fn a_due_instant_the_clock_cannot_compute_writes_nothing() {
    let ceiling = last_representable_instant();

    // The one path that invites approvers mints no id for a response it cannot record.
    let mut store = state::ComAmazonawsMpaAwsfluffycoreserviceState::default();
    let (identity_id, source_arn) = approver(1);
    let refused = store.invite_requested_approvers(
        [(identity_id.as_str(), source_arn.as_str())],
        &[],
        ceiling,
    );
    assert!(
        refused.is_none(),
        "expected no approver set for an instant the clock cannot extend, got {refused:?}"
    );
    let next = store.mint_approver_id();
    let first_of_a_fresh_store =
        state::ComAmazonawsMpaAwsfluffycoreserviceState::default().mint_approver_id();
    assert_eq!(
        next, first_of_a_fresh_store,
        "case {:?}: a refused invitation must consume no ApproverId, so the next id is \
         {first_of_a_fresh_store:?}, got {next:?}",
        "the invitation the clock cannot record"
    );

    // A source whose removal cannot be recorded keeps its status, its activation and its
    // (absent) removal.
    let mut source = fresh_source(SystemTime::UNIX_EPOCH, 1).expect("a source at the epoch");
    let before = source.clone();
    let recorded = source.begin_deletion(ceiling);
    assert!(
        !recorded,
        "case {:?}: expected no removal to be recorded, got {:?}",
        "the removal the clock cannot record", source.deletion_due
    );
    assert_eq!(
        source.status, before.status,
        "case {:?}: the source's status must not move, got {:?}",
        "the removal the clock cannot record", source.status
    );
    assert_eq!(
        source.activation_due, before.activation_due,
        "case {:?}: the source's activation must not move, got {:?}",
        "the removal the clock cannot record", source.activation_due
    );
    assert_eq!(
        source.deletion_due, None,
        "case {:?}: no removal may be owed, got {:?}",
        "the removal the clock cannot record", source.deletion_due
    );

    // And a source whose activation cannot be recorded is not built at all.
    let refused = fresh_source(ceiling, 1);
    assert!(
        refused.is_none(),
        "case {:?}: expected no identity source to be built, got {refused:?}",
        "the activation the clock cannot record"
    );

    // The removal a deletion the clock CAN record owes is recorded once and only once: a
    // repeat keeps the instant the first one scheduled.
    let asked_at = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let mut source = fresh_source(SystemTime::UNIX_EPOCH, 2).expect("a source at the epoch");
    assert!(
        source.begin_deletion(asked_at),
        "case {:?}: expected the removal to be recorded",
        "the first deletion"
    );
    let first = source.deletion_due;
    assert_eq!(
        first,
        Some(asked_at + state::IDENTITY_SOURCE_DELETION_DELAY),
        "case {:?}: expected the removal one span after the request, got {first:?}",
        "the first deletion"
    );
    assert!(
        source.begin_deletion(asked_at + Duration::from_secs(60)),
        "case {:?}: a source already DELETING is already scheduled",
        "the repeat deletion"
    );
    assert_eq!(
        source.deletion_due, first,
        "case {:?}: a repeat must not postpone the removal, got {:?}",
        "the repeat deletion", source.deletion_due
    );
}

/// What the schedule a delete request asks for answers with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ScheduleAnswer {
    /// Both instants, each the checked sum of the request's own `now` and a span.
    Scheduled,
    /// The day count the request named is not a window this service records: the
    /// REQUEST's own fault, so the modelled `ValidationException` (400) that names the
    /// member and its bound.
    RequestFault,
    /// The instants are not representable from the request's `now`: this SERVICE's own
    /// condition, so the modelled `InternalServerException` (500) the operation declares.
    ServerFault,
}

/// Whether `days` names a pending window this service records at all.
fn window_is_recorded(days: i32) -> bool {
    (1..=state::MAX_PENDING_WINDOW_DAYS).contains(&days)
}

/// Every `PendingWindowDays` the schedule table drives.
///
/// The member carries no modelled `range`
/// (`smithy_query(query="operation",operation="StartActiveApprovalTeamDeletion")` gives
/// `PendingWindowDays` the bare `Integer` target), so the window is the one
/// `state::MAX_PENDING_WINDOW_DAYS` fixes: each bound of it, one past that bound at both
/// ends, a count well inside it, the default no request names, and the integer extremes an
/// unchecked day-to-instant conversion would overflow.
fn window_day_counts() -> Vec<(&'static str, i32)> {
    vec![
        ("the shortest window", 1),
        ("the default window", state::DEFAULT_PENDING_WINDOW_DAYS),
        ("a year", 365),
        ("the longest window", state::MAX_PENDING_WINDOW_DAYS),
        ("no window at all", 0),
        (
            "one day past the longest window",
            state::MAX_PENDING_WINDOW_DAYS + 1,
        ),
        ("a negative day count", -1),
        ("the largest integer", i32::MAX),
        ("the smallest integer", i32::MIN),
    ]
}

/// The `now` values the schedule table runs each day count against: ordinary instants, and
/// the two near this platform's ceiling for which the sums a schedule needs are not
/// representable (the approval's own span, and the window on top of it).
fn schedule_clocks() -> Vec<(&'static str, SystemTime)> {
    let ceiling = last_representable_instant();
    vec![
        ("the epoch", SystemTime::UNIX_EPOCH),
        ("the real clock", SystemTime::now()),
        (
            "a century after the epoch",
            SystemTime::UNIX_EPOCH + Duration::from_secs(100 * 365 * 24 * 60 * 60),
        ),
        (
            "one second before the last instant this clock represents",
            ceiling - Duration::from_secs(1),
        ),
        ("the last instant this clock represents", ceiling),
    ]
}

/// The rule, stated over the inputs rather than over the implementation: a day count
/// outside the window this service records is the request's own fault whatever the clock
/// says, and an in-window count schedules both instants unless one of the checked sums the
/// schedule needs is not representable.
fn expected_answer(days: i32, now: SystemTime) -> ScheduleAnswer {
    if !window_is_recorded(days) {
        return ScheduleAnswer::RequestFault;
    }
    let window = state::pending_window(days).expect("a recorded window is a duration");
    if now
        .checked_add(state::DELETION_APPROVAL_DELAY)
        .and_then(|approval_due| approval_due.checked_add(window))
        .is_none()
    {
        return ScheduleAnswer::ServerFault;
    }
    ScheduleAnswer::Scheduled
}

/// The sentence a modelled refusal of `StartActiveApprovalTeamDeletion` carries.
fn refusal_message(error: &StartActiveApprovalTeamDeletionErrorModeled) -> String {
    match error {
        StartActiveApprovalTeamDeletionErrorModeled::ValidationException(refusal) => {
            refusal.message.clone()
        }
        StartActiveApprovalTeamDeletionErrorModeled::InternalServerException(refusal) => {
            refusal.message.clone()
        }
        other => panic!("a schedule refusal must not be answered with {other:?}"),
    }
}

/// Over every day count and every `now`: a schedule that cannot be computed is answered in
/// the class of its OWN cause — the request's fault as a client refusal naming the member
/// it got wrong, this service's as the server error it declares — and neither cause is
/// ever answered with the other's status, code or sentence.
#[test]
fn each_cause_a_schedule_cannot_be_computed_for_is_answered_in_its_own_class() {
    let ceiling = last_representable_instant();
    assert!(
        ceiling.checked_add(Duration::from_nanos(1)).is_none(),
        "the clock rows must include an instant no span can be added to, but {ceiling:?} \
         takes one more nanosecond"
    );

    for (day_label, days) in window_day_counts() {
        for (clock_label, now) in schedule_clocks() {
            let case = format!("{day_label} ({days}) at {clock_label}");
            let expected = expected_answer(days, now);
            let computed = state::deletion_schedule(now, days);

            if expected == ScheduleAnswer::Scheduled {
                let schedule = match computed {
                    Ok(schedule) => schedule,
                    Err(refusal) => {
                        panic!("case {case:?}: expected a schedule, got the refusal {refusal:?}")
                    }
                };
                let window = state::pending_window(days).expect("a recorded window is a duration");
                assert_eq!(
                    schedule.approval_due,
                    now + state::DELETION_APPROVAL_DELAY,
                    "case {case:?}: expected the approval one span after the request, got {:?}",
                    schedule.approval_due
                );
                assert_eq!(
                    schedule.completion_time,
                    schedule.approval_due + window,
                    "case {case:?}: expected the removal one window after the approval, got {:?}",
                    schedule.completion_time
                );
                continue;
            }

            let refusal = match computed {
                Ok(schedule) => {
                    panic!("case {case:?}: expected the refusal {expected:?}, got {schedule:?}")
                }
                Err(refusal) => refusal,
            };
            let error = schedule_refusal_error(refusal);
            let message = refusal_message(&error);
            // The sentence the member's own bound justifies, written out here rather than
            // read back off the refusal.
            let window_sentence = format!(
                "PendingWindowDays ({days}) must be between 1 and {} days.",
                state::MAX_PENDING_WINDOW_DAYS
            );

            match expected {
                ScheduleAnswer::RequestFault => {
                    assert_eq!(
                        refusal,
                        state::DeletionScheduleRefusal::WindowDays(days),
                        "case {case:?}: the day count the request named is its own fault, got \
                         {refusal:?}"
                    );
                    assert_eq!(
                        error.shape_name(),
                        "ValidationException",
                        "case {case:?}: expected a client refusal, got {error:?}"
                    );
                    assert_eq!(
                        error.http_status(),
                        400,
                        "case {case:?}: expected status 400, got {}",
                        error.http_status()
                    );
                    assert_eq!(
                        message, window_sentence,
                        "case {case:?}: expected {window_sentence:?}, got {message:?}"
                    );
                }
                ScheduleAnswer::ServerFault => {
                    assert_eq!(
                        refusal,
                        state::DeletionScheduleRefusal::Uncomputable,
                        "case {case:?}: an instant the clock cannot represent is this service's \
                         own condition, got {refusal:?}"
                    );
                    assert_eq!(
                        error.shape_name(),
                        "InternalServerException",
                        "case {case:?}: expected the server error this operation declares, got \
                         {error:?}"
                    );
                    assert_eq!(
                        error.http_status(),
                        500,
                        "case {case:?}: expected status 500, got {}",
                        error.http_status()
                    );
                    assert_eq!(
                        message,
                        state::UNCOMPUTABLE_DELETION_SCHEDULE,
                        "case {case:?}: expected {:?}, got {message:?}",
                        state::UNCOMPUTABLE_DELETION_SCHEDULE
                    );
                    assert!(
                        !message.contains("PendingWindowDays"),
                        "case {case:?}: a failure this service owes must not blame a request \
                         member, got {message:?}"
                    );
                    assert_ne!(
                        message, window_sentence,
                        "case {case:?}: this service's own failure must not be worded as the \
                         request's fault, got {message:?}"
                    );
                }
                ScheduleAnswer::Scheduled => unreachable!("handled above"),
            }
        }
    }
}

/// Over the wire, the cause a request can actually reach — a day count outside the window
/// this service records — is answered as the REQUEST's own fault: 400, the client refusal
/// that names the member and its bound, never the sentence this service words its own
/// failures with. Each refusal leaves the team askable, so the bound's own value is still
/// served.
#[tokio::test]
async fn a_window_this_service_will_not_record_is_answered_as_the_requests_own_fault() {
    let harness = Harness::new();
    let (status, created) = harness
        .create(&create_team_body("schedule-refusal-team", 1, 1))
        .await;
    assert_eq!(status, 200, "create returned {created:?}");
    let arn = text(&created, "Arn");
    wait_until_team_is_active(&harness, &arn).await;

    for (label, days) in window_day_counts()
        .into_iter()
        .filter(|(_, days)| !window_is_recorded(*days))
    {
        let case = format!("{label} ({days})");
        let (status, body) = harness
            .start_deletion(&arn, Some(json!({ "PendingWindowDays": days })))
            .await;
        assert_eq!(
            status, 400,
            "case {case:?}: a day count this service will not record is the request's own \
             fault, got {status} with {body:?}"
        );
        assert_eq!(
            error_code(&body),
            "ValidationException",
            "case {case:?}: wrong error code, got {body:?}"
        );
        let expected = format!(
            "PendingWindowDays ({days}) must be between 1 and {} days.",
            state::MAX_PENDING_WINDOW_DAYS
        );
        assert_eq!(
            text(&body, "Message"),
            expected,
            "case {case:?}: expected {expected:?}, got {body:?}"
        );
        assert_ne!(
            text(&body, "Message"),
            state::UNCOMPUTABLE_DELETION_SCHEDULE,
            "case {case:?}: the request's own fault must not be worded as this service's \
             failure, got {body:?}"
        );
    }

    // Every refusal left the team exactly as it was, so the longest window this service
    // DOES record is still served on it.
    let (status, started) = harness
        .start_deletion(
            &arn,
            Some(json!({ "PendingWindowDays": state::MAX_PENDING_WINDOW_DAYS })),
        )
        .await;
    assert_eq!(
        status, 200,
        "the longest window this service records must be served, got {status} with \
         {started:?}"
    );
}

/// One row of the end-to-end table.
struct WireCase {
    case: &'static str,
    /// How many approvers the team is created with. `Approvers` is `length(min: 1, max:
    /// 20)`.
    approvers: usize,
    /// Whether the change asked for after the team is active ADDS an approver.
    adds_an_approver: bool,
    /// Tags on the identity source the row creates.
    source_tags: usize,
    /// `PendingWindowDays` the row's deletion asks for, or `None` for the default
    /// (`state::DEFAULT_PENDING_WINDOW_DAYS`).
    pending_window_days: Option<i32>,
}

/// Rows differ along the approver count, whether a change adds an approver, the number of
/// tags the identity source carries and the pending window the deletion asks for.
fn wire_cases() -> Vec<WireCase> {
    vec![
        WireCase {
            case: "one approver, no change, an untagged source, the default window",
            approvers: 1,
            adds_an_approver: false,
            source_tags: 0,
            pending_window_days: None,
        },
        WireCase {
            case: "three approvers, a change that adds one, three tags, the shortest window",
            approvers: 3,
            adds_an_approver: true,
            source_tags: 3,
            // `PendingWindowDays` is `range(min: 1, max: 36500)` — the minimum.
            pending_window_days: Some(1),
        },
        WireCase {
            case: "the maximum approvers, a change that adds one, the maximum tags, the \
                   longest window",
            // `Approvers` is `length(min: 1, max: 20)` — the maximum.
            approvers: MAX_APPROVERS,
            adds_an_approver: true,
            // `state::MAX_TAGS_PER_RESOURCE`: the ceiling this service enforces,
            // corroborated by `UntagResource$TagKeys`' `length(min: 0, max: 50)`.
            source_tags: state::MAX_TAGS_PER_RESOURCE,
            // `state::MAX_PENDING_WINDOW_DAYS` — the longest window this service records.
            pending_window_days: Some(state::MAX_PENDING_WINDOW_DAYS),
        },
    ]
}

/// The `CreateApprovalTeam` body for a row.
fn create_team_body(name: &str, approvers: usize, min_approvals: usize) -> Value {
    json!({
        "Name": name,
        "Description": "clock arithmetic",
        "ApprovalStrategy": { "MofN": { "MinApprovalsRequired": min_approvals } },
        "Approvers": (1..=approvers)
            .map(approver)
            .map(|(id, source)| json!({
                "PrimaryIdentityId": id,
                "PrimaryIdentitySourceArn": source,
            }))
            .collect::<Vec<_>>(),
        "Policies": [{ "PolicyArn": policy_arn() }],
    })
}

/// The `CreateIdentitySource` body for a row.
fn create_source_body(n: usize, tags: usize) -> Value {
    let mut body = json!({
        "IdentitySourceParameters": {
            "IamIdentityCenter": {
                "InstanceArn": instance_arn(n),
                "Region": REGION,
            }
        }
    });
    if tags > 0 {
        body["Tags"] = Value::Object(
            (1..=tags)
                .map(|t| (format!("key{t:02}"), json!(format!("value{t:02}"))))
                .collect(),
        );
    }
    body
}

/// The team the store holds, cloned so the assertions do not hold the store's lock.
fn stored_team(harness: &Harness, arn: &str) -> state::ApprovalTeam {
    let store = state::service_state(&*harness.engine).expect("the service store");
    let guard = store.lock();
    guard.team(arn).expect("a stored team").clone()
}

/// The identity source the store holds, if it still holds one.
fn stored_source(harness: &Harness, arn: &str) -> Option<state::IdentitySource> {
    let store = state::service_state(&*harness.engine).expect("the service store");
    let guard = store.lock();
    guard.identity_source(arn).cloned()
}

/// `POST /identity-sources/?List`: the status reported for `arn`, or `None` when the
/// listing no longer carries it.
async fn listed_source_status(harness: &Harness, arn: &str) -> Option<String> {
    let (status, body) = harness.call("POST", "/identity-sources/?List", None).await;
    assert_eq!(status, 200, "ListIdentitySources returned {body:?}");
    body.get("IdentitySources")
        .and_then(Value::as_array)
        .and_then(|sources| {
            sources
                .iter()
                .find(|source| text(source, "IdentitySourceArn") == arn)
                .map(|source| text(source, "Status"))
        })
}

/// Wait out a clock-owed transition of `span`.
fn wait_for_the_clock(span: Duration) {
    std::thread::sleep(span + CLOCK_SLACK);
}

/// End to end: every instant these write paths record is one span after the instant the
/// same write stamped on the record, and the transition it owes is materialised once it
/// falls due.
#[tokio::test]
async fn every_write_records_its_due_instant_one_span_after_its_own_stamp() {
    for (index, case) in wire_cases().into_iter().enumerate() {
        let label = case.case;
        let harness = Harness::new();

        // 1. A created team: every approver it invites is owed a response one
        //    INVITATION_RESPONSE_DELAY after the instant the team was created at.
        let (status, created) = harness
            .create(&create_team_body(
                &format!("clock-arithmetic-{index}"),
                case.approvers,
                1,
            ))
            .await;
        assert_eq!(status, 200, "case {label}: create returned {created:?}");
        let team_arn = text(&created, "Arn");
        let team = stored_team(&harness, &team_arn);
        assert_eq!(
            team.approvers.len(),
            case.approvers,
            "case {label}: expected {} invited approvers, got {:?}",
            case.approvers,
            team.approvers.len()
        );
        for approver in &team.approvers {
            assert_eq!(
                approver.invitation_response_due,
                Some(team.creation_time + state::INVITATION_RESPONSE_DELAY),
                "case {label}: expected approver {:?} to be owed a response one span after \
                 {:?}, got {:?}",
                approver.approver_id,
                team.creation_time,
                approver.invitation_response_due
            );
        }

        // The transition that instant owes is materialised once it falls due, and the
        // team reads back ACTIVE through GetApprovalTeam.
        wait_for_the_clock(state::INVITATION_RESPONSE_DELAY);
        let (status, read_back) = harness.get(&team_arn).await;
        assert_eq!(status, 200, "case {label}: get returned {read_back:?}");
        assert_eq!(
            text(&read_back, "Status"),
            state::TeamStatus::Active.as_wire(),
            "case {label}: the invited approvers' responses were due, so the team is \
             active, got {read_back:?}"
        );

        // 2. A change an ACTIVE team's approvers are asked to approve: the approval is
        //    owed one UPDATE_APPROVAL_DELAY after the instant the change was requested
        //    at, and an approver the change ADDS is owed a response one
        //    INVITATION_RESPONSE_DELAY after that same instant.
        if case.adds_an_approver {
            let (added_id, added_source) = approver(case.approvers + 1);
            // A team already carrying the maximum `Approvers` keeps one fewer than it has,
            // to make room for the approver the change adds.
            let kept = case.approvers.min(MAX_APPROVERS - 1);
            let requested: Vec<Value> = (1..=kept)
                .map(approver)
                .chain(std::iter::once((added_id.clone(), added_source)))
                .map(|(id, source)| {
                    json!({
                        "PrimaryIdentityId": id,
                        "PrimaryIdentitySourceArn": source,
                    })
                })
                .collect();
            let (status, updated) = harness
                .update(&team_arn, &json!({ "Approvers": requested }))
                .await;
            assert_eq!(status, 200, "case {label}: update returned {updated:?}");

            let team = stored_team(&harness, &team_arn);
            let pending = team
                .pending_update
                .as_ref()
                .unwrap_or_else(|| panic!("case {label}: the change must be recorded"));
            assert_eq!(
                pending.approval_due,
                Some(pending.update_initiation_time + state::UPDATE_APPROVAL_DELAY),
                "case {label}: expected the approval one span after {:?}, got {:?}",
                pending.update_initiation_time,
                pending.approval_due
            );
            for approver in &pending.approvers {
                let expected = if approver.primary_identity_id == added_id {
                    // The approver the change adds is newly invited.
                    Some(pending.update_initiation_time + state::INVITATION_RESPONSE_DELAY)
                } else {
                    // An approver the change keeps keeps the response it already gave:
                    // nothing is owed for it any more.
                    None
                };
                assert_eq!(
                    approver.invitation_response_due, expected,
                    "case {label}: expected approver {:?} to be owed {expected:?}, got {:?}",
                    approver.primary_identity_id, approver.invitation_response_due
                );
            }
        }

        // 3. A created identity source: its activation is owed one
        //    IDENTITY_SOURCE_ACTIVATION_DELAY after the instant it was created at.
        let (status, created) = harness
            .call(
                "POST",
                "/identity-sources",
                Some(create_source_body(index + 1, case.source_tags)),
            )
            .await;
        assert_eq!(status, 200, "case {label}: create source returned {created:?}");
        let source_arn = text(&created, "IdentitySourceArn");
        let source = stored_source(&harness, &source_arn)
            .unwrap_or_else(|| panic!("case {label}: the source must be stored"));
        assert_eq!(
            source.activation_due,
            Some(source.creation_time + state::IDENTITY_SOURCE_ACTIVATION_DELAY),
            "case {label}: expected the activation one span after {:?}, got {:?}",
            source.creation_time,
            source.activation_due
        );

        wait_for_the_clock(state::IDENTITY_SOURCE_ACTIVATION_DELAY);
        let listed = listed_source_status(&harness, &source_arn).await;
        assert_eq!(
            listed.as_deref(),
            Some(state::IdentitySourceStatus::Active.as_wire()),
            "case {label}: the activation was due, so the source is active, got {listed:?}"
        );

        // 4. A started identity-source deletion: the removal is owed one
        //    IDENTITY_SOURCE_DELETION_DELAY after the call, which is the only instant here
        //    no response carries — so it is bracketed by the call itself.
        let asked_from = SystemTime::now();
        let (status, body) = harness
            .call(
                "DELETE",
                &format!(
                    "/identity-sources/{}",
                    crate::approval_team_lifecycle::encode_label(&source_arn)
                ),
                None,
            )
            .await;
        let asked_until = SystemTime::now();
        assert_eq!(status, 200, "case {label}: delete source returned {body:?}");
        let source = stored_source(&harness, &source_arn)
            .unwrap_or_else(|| panic!("case {label}: the source must still be stored"));
        assert_eq!(
            source.status,
            state::IdentitySourceStatus::Deleting,
            "case {label}: expected the source to be DELETING, got {:?}",
            source.status
        );
        let due = source
            .deletion_due
            .unwrap_or_else(|| panic!("case {label}: the removal must be owed at an instant"));
        assert!(
            due >= asked_from + state::IDENTITY_SOURCE_DELETION_DELAY
                && due <= asked_until + state::IDENTITY_SOURCE_DELETION_DELAY,
            "case {label}: expected the removal one span after an instant inside the call \
             ({asked_from:?}..{asked_until:?}), got {due:?}"
        );
        assert_eq!(
            source.activation_due, None,
            "case {label}: a source being removed waits on no activation, got {:?}",
            source.activation_due
        );

        wait_for_the_clock(state::IDENTITY_SOURCE_DELETION_DELAY);
        let listed = listed_source_status(&harness, &source_arn).await;
        assert_eq!(
            listed, None,
            "case {label}: the removal was due, so the source is gone, got {listed:?}"
        );

        // 5. A requested deletion of the team: the approval is owed one
        //    DELETION_APPROVAL_DELAY after the instant the request was recorded at, and
        //    the window the request asked for runs from that approval.
        let deletion_team = format!("clock-arithmetic-deletion-{index}");
        let (status, created) = harness
            .create(&create_team_body(&deletion_team, case.approvers, 1))
            .await;
        assert_eq!(status, 200, "case {label}: create returned {created:?}");
        let deleted_arn = text(&created, "Arn");
        wait_for_the_clock(state::INVITATION_RESPONSE_DELAY);
        let body = case
            .pending_window_days
            .map(|days| json!({ "PendingWindowDays": days }));
        let (status, started) = harness.start_deletion(&deleted_arn, body).await;
        assert_eq!(
            status, 200,
            "case {label}: start deletion returned {status} with {started:?}"
        );
        let team = stored_team(&harness, &deleted_arn);
        let deletion = team
            .pending_deletion
            .as_ref()
            .unwrap_or_else(|| panic!("case {label}: the deletion must be recorded"));
        assert_eq!(
            deletion.approval_due,
            Some(deletion.start_time + state::DELETION_APPROVAL_DELAY),
            "case {label}: expected the approval one span after {:?}, got {:?}",
            deletion.start_time,
            deletion.approval_due
        );
        let window = state::pending_window(
            case.pending_window_days
                .unwrap_or(state::DEFAULT_PENDING_WINDOW_DAYS),
        )
        .unwrap_or_else(|| panic!("case {label}: the window must be a duration"));
        assert_eq!(
            Some(deletion.completion_time),
            deletion.approval_due.map(|due| due + window),
            "case {label}: expected the removal one window after the approval, got {:?}",
            deletion.completion_time
        );
    }
}

/// One row of the update-schedule table: an instant a change to a team's configuration
/// could be asked for at.
struct ScheduleCase {
    case: &'static str,
    now: SystemTime,
    /// Whether this platform's clock represents EVERY instant a change asked for at `now`
    /// schedules, and so whether this service can record such a change at all.
    schedulable: bool,
    /// Whether the FIRST instant of that schedule — the approvers' answer — is
    /// representable on its own. A row that carries this and is not `schedulable` is the
    /// one a handshake guarding only its first instant would record and then never finish.
    answer_alone: bool,
}

/// Every row of the update-schedule table: the instants the rule's two halves meet at,
/// around the two near the ceiling where only part of the schedule fits.
fn schedule_cases() -> Vec<ScheduleCase> {
    let ceiling = last_representable_instant();
    let whole = state::UPDATE_APPROVAL_DELAY + state::UPDATE_ACTIVATION_DELAY;
    vec![
        ScheduleCase {
            case: "the epoch",
            now: SystemTime::UNIX_EPOCH,
            schedulable: true,
            answer_alone: true,
        },
        ScheduleCase {
            case: "the real clock",
            now: SystemTime::now(),
            schedulable: true,
            answer_alone: true,
        },
        ScheduleCase {
            case: "a century after the epoch",
            now: SystemTime::UNIX_EPOCH + Duration::from_secs(100 * 365 * 24 * 60 * 60),
            schedulable: true,
            answer_alone: true,
        },
        ScheduleCase {
            case: "the last instant a whole schedule fits inside",
            now: ceiling - whole,
            schedulable: true,
            answer_alone: true,
        },
        ScheduleCase {
            case: "a nanosecond past the last instant a whole schedule fits inside",
            now: ceiling - whole + Duration::from_nanos(1),
            schedulable: false,
            answer_alone: true,
        },
        ScheduleCase {
            case: "the last instant the approvers' answer alone fits inside",
            now: ceiling - state::UPDATE_APPROVAL_DELAY,
            schedulable: false,
            answer_alone: true,
        },
        ScheduleCase {
            case: "the last instant this clock represents",
            now: ceiling,
            schedulable: false,
            answer_alone: false,
        },
    ]
}

/// The whole schedule a requested change records is computed before anything is written:
/// each instant is the checked sum of the instant the change was asked for and the spans
/// that come before it, and an instant this clock cannot represent the whole schedule from
/// schedules NOTHING — however much of that schedule does fit.
#[test]
fn a_requested_change_schedules_every_instant_of_its_handshake_or_none_of_them() {
    let ceiling = last_representable_instant();
    let partial = schedule_cases()
        .iter()
        .filter(|case| case.answer_alone && !case.schedulable)
        .count();
    assert!(
        partial >= 2,
        "the table must span the instants where only the FIRST instant of the schedule is \
         representable, got {partial} such rows against a ceiling of {ceiling:?}"
    );

    for case in schedule_cases() {
        let ScheduleCase {
            case: label,
            now,
            schedulable,
            answer_alone,
        } = case;
        let answer = now.checked_add(state::UPDATE_APPROVAL_DELAY);
        assert_eq!(
            answer.is_some(),
            answer_alone,
            "case {label:?}: the row disagrees with the clock about the approvers' answer \
             on its own, got {answer:?}"
        );

        let scheduled = state::update_schedule(now);
        if !schedulable {
            assert!(
                scheduled.is_none(),
                "case {label:?}: a change this clock cannot represent every instant of \
                 must schedule none of them, got {scheduled:?}"
            );
            continue;
        }
        let schedule = scheduled
            .unwrap_or_else(|| panic!("case {label:?}: expected a schedule, got {scheduled:?}"));
        let answer = answer.unwrap_or_else(|| panic!("case {label:?}: expected an answer"));
        assert_eq!(
            schedule.approval_due, answer,
            "case {label:?}: the approvers' answer is owed one approval span after the \
             request, expected {answer:?}, got {:?}",
            schedule.approval_due
        );
        let activation = answer
            .checked_add(state::UPDATE_ACTIVATION_DELAY)
            .unwrap_or_else(|| panic!("case {label:?}: expected an activation"));
        assert_eq!(
            schedule.activation_time, activation,
            "case {label:?}: the activation is owed one activation span after the answer, \
             expected {activation:?}, got {:?}",
            schedule.activation_time
        );
        assert!(
            schedule.approval_due < schedule.activation_time,
            "case {label:?}: the activation must fall due after the answer that starts it, \
             got {schedule:?}"
        );
    }
}

/// The other half of the rule on this handshake: the record a schedulable change is
/// written as carries both instants from the start — the activation is simply not OWED
/// until the approval is recorded — so the approval the clock records computes no instant
/// of its own and every change this service records does reach its activation.
#[tokio::test]
async fn the_approval_a_recorded_change_waits_on_always_owes_an_activation() {
    let harness = Harness::new();
    let (status, created) = harness
        .create(&create_team_body("schedule-record-team", 1, 1))
        .await;
    assert_eq!(status, 200, "create returned {created:?}");
    let arn = text(&created, "Arn");
    wait_until_team_is_active(&harness, &arn).await;

    for case in schedule_cases().into_iter().filter(|case| case.schedulable) {
        let label = case.case;
        let schedule = state::update_schedule(case.now)
            .unwrap_or_else(|| panic!("case {label:?}: expected a schedule"));
        let recorded = state::PendingTeamUpdate::requested(
            2,
            "a requested change".to_string(),
            state::StoredApprovalStrategy::MofN {
                min_approvals_required: 1,
            },
            Vec::new(),
            state::session_arn(REGION, "schedule-record-team", 1),
            case.now,
            schedule,
        );
        assert_eq!(
            recorded.approval_due,
            Some(schedule.approval_due),
            "case {label:?}: a recorded change waits on the answer its schedule named, got \
             {:?}",
            recorded.approval_due
        );
        assert_eq!(
            recorded.activation_time, schedule.activation_time,
            "case {label:?}: a recorded change carries the activation its schedule named, \
             got {:?}",
            recorded.activation_time
        );
        assert_eq!(
            recorded.activation_due(),
            None,
            "case {label:?}: no activation is OWED before the approvers answer, got {:?}",
            recorded.activation_due()
        );

        // The approval the clock owes, recorded through the one store path that records
        // it, stamped with the instant it was due.
        let store = state::service_state(&*harness.engine).expect("the service store");
        let mut guard = store.lock();
        let team = guard.team_mut(&arn).expect("a stored team to arrange");
        team.pending_update = Some(recorded);
        team.record_update_approval(schedule.approval_due, &[]);
        let approved = team.outstanding_update().unwrap_or_else(|| {
            panic!("case {label:?}: the approved change must still be outstanding")
        });
        assert_eq!(
            approved.activation_due(),
            Some(schedule.activation_time),
            "case {label:?}: an approved change must owe its activation at the instant its \
             schedule named, got {:?}",
            approved.activation_due()
        );
        assert_eq!(
            approved.status_code.map(state::TeamStatusCode::as_wire),
            Some(state::TeamStatusCode::UpdatePendingActivation.as_wire()),
            "case {label:?}: an approved change waits on its activation, got {:?}",
            approved.status_code
        );
        // Leave the team as this row found it, so the next row arranges its own change.
        team.pending_update = None;
        team.status = state::TeamStatus::Active;
        team.status_code = None;
    }
}

/// One row of the end-to-end handshake table: the configuration member the change names.
struct HandshakeCase {
    case: &'static str,
    /// The `UpdateApprovalTeam` body, which the team's approvers have to approve.
    patch: Value,
}

/// Rows differ along the configuration member the change asks to change — each of the
/// three `UpdateApprovalTeam` carries (`Description`, `ApprovalStrategy`, `Approvers`).
fn handshake_cases() -> Vec<HandshakeCase> {
    let added = {
        let (id, source) = approver(MAX_APPROVERS + 1);
        json!({ "PrimaryIdentityId": id, "PrimaryIdentitySourceArn": source })
    };
    let kept: Vec<Value> = (1..=3)
        .map(approver)
        .map(|(id, source)| json!({ "PrimaryIdentityId": id, "PrimaryIdentitySourceArn": source }))
        .collect();
    vec![
        HandshakeCase {
            case: "a description",
            patch: json!({ "Description": "the scheduled change" }),
        },
        HandshakeCase {
            case: "a strategy",
            patch: json!({ "ApprovalStrategy": { "MofN": { "MinApprovalsRequired": 2 } } }),
        },
        HandshakeCase {
            case: "an added approver",
            patch: json!({
                "Approvers": kept.into_iter().chain(std::iter::once(added)).collect::<Vec<_>>(),
            }),
        },
    ]
}

/// End to end on the handler's own clock: the change a request records carries both
/// instants of its schedule, and the handshake runs all the way through — the approval
/// falls due, the activation it owes falls due after it, the requested version becomes the
/// live one, the session reports the change as carried out, and the team takes a further
/// change afterwards instead of staying wedged on the one it was asked to approve.
#[tokio::test]
async fn a_requested_change_runs_its_whole_handshake_through_to_its_activation() {
    for (index, HandshakeCase { case, patch }) in handshake_cases().into_iter().enumerate() {
        let harness = Harness::new();
        let (status, created) = harness
            .create(&create_team_body(&format!("scheduled-handshake-{index}"), 3, 1))
            .await;
        assert_eq!(status, 200, "case {case:?}: create returned {created:?}");
        let arn = text(&created, "Arn");
        let live = wait_until_team_is_active(&harness, &arn).await;
        let live_version = text(&live, "VersionId");

        let (status, requested) = harness.update(&arn, &patch).await;
        assert_eq!(
            status, 200,
            "case {case:?}: update returned {status} with {requested:?}"
        );
        let requested_version = text(&requested, "VersionId");

        // The schedule the change was recorded with, read off the store before any further
        // call: both instants are there, one activation span apart, and the activation is
        // not owed yet because the approvers have not answered.
        let team = stored_team(&harness, &arn);
        let update = team
            .outstanding_update()
            .unwrap_or_else(|| panic!("case {case:?}: the change must be recorded"));
        let answer = update
            .approval_due
            .unwrap_or_else(|| panic!("case {case:?}: the change waits on no answer at all"));
        assert_eq!(
            answer,
            update.update_initiation_time + state::UPDATE_APPROVAL_DELAY,
            "case {case:?}: the answer is owed one approval span after the request, got \
             {answer:?} against a request at {:?}",
            update.update_initiation_time
        );
        assert_eq!(
            update.activation_time,
            answer + state::UPDATE_ACTIVATION_DELAY,
            "case {case:?}: the activation is scheduled one activation span after the \
             answer, got {:?} against an answer owed at {answer:?}",
            update.activation_time
        );
        assert_eq!(
            update.activation_due(),
            None,
            "case {case:?}: no activation is owed before the approvers answer, got {:?}",
            update.activation_due()
        );
        let session_arn = update.update_session_arn.clone();

        // The clock owes the approval and then the activation; the CONDITION is what this
        // waits for, so a slower host only looks more often.
        let activated = wait_until_update_is_activated(&harness, &arn).await;
        assert_eq!(
            text(&activated, "VersionId"),
            requested_version,
            "case {case:?}: the approved version must be the live one, got {activated:?}"
        );
        assert_ne!(
            text(&activated, "VersionId"),
            live_version,
            "case {case:?}: the live version must have moved off the one the approvers \
             left, got {activated:?}"
        );
        assert_eq!(
            text(&activated, "Status"),
            state::TeamStatus::Active.as_wire(),
            "case {case:?}: the team is active again once the change is live, got \
             {activated:?}"
        );

        let (status, session) = get_session(&harness, &session_arn).await;
        assert_eq!(
            status, 200,
            "case {case:?}: get session returned {status} with {session:?}"
        );
        assert_eq!(
            text(&session, "ExecutionStatus"),
            state::SessionExecutionStatus::Executed.as_wire(),
            "case {case:?}: the activation IS the approved action being carried out, got \
             {session:?}"
        );

        // Nothing is outstanding any more, so the team takes a further change rather than
        // refusing one for the version it was asked to approve.
        let (status, again) = harness
            .update(&arn, &json!({ "Description": "a further change" }))
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: a team with nothing pending must take a further change, got \
             {status} with {again:?}"
        );
    }
}
