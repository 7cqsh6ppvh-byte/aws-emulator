// SPDX-License-Identifier: CC0-1.0

//! What a snapshot lock REPORTS about the span the request fixed, driven over the wire the
//! service speaks — `ec2Query`, through the crate's shared [`super::ec2_query`] harness.
//!
//! The rule under test: a lock's reported instants are DERIVED FROM THE SPAN THE REQUEST
//! STATED — the lock ends at the expiration date the request named, or exactly the requested
//! number of days after the lock duration started, and a compliance mode cooling-off period
//! ends exactly the requested number of hours after the lock was created — every member the
//! request did not state is left out rather than defaulted, and reading the lock back reports
//! the same record rather than a second one.
//!
//! The rows differ along what the rule generalises over: the lock mode, whether the span was
//! given as a duration or as an expiration date, whether a compliance lock carries a
//! cooling-off period, and the size of each number — including the published bound of each
//! range the members declare (`RetentionPeriodRequestDays` 1..36500,
//! `CoolOffPeriodRequestHours` 1..72; a value OUTSIDE either range is
//! `super::refusal_class_matches_the_condition`'s subject). So no single call is the
//! specification.

use super::ec2_query::{as_timestamp, element, elements, error_code, error_message, member};
use super::snapshot_lock_lifecycle::{expiration_date, ok, op, snapshot, REFUSAL_STATUS};
use super::volume_lifecycle::p;

use ec2::state::{
    missing_required_parameter_message, DRY_RUN_OPERATION, DRY_RUN_OPERATION_MESSAGE,
    DRY_RUN_OPERATION_STATUS, LOCK_MODE_COMPLIANCE, LOCK_MODE_GOVERNANCE, MISSING_PARAMETER,
};
use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

/// How many seconds one lock-duration day is ("the period of time for which to lock the
/// snapshot, in days", `LockSnapshotRequest$LockDuration`).
const SECONDS_PER_DAY: f64 = 86_400.0;

/// How many seconds one cooling-off period hour is ("the cooling-off period … in hours",
/// `LockSnapshotRequest$CoolOffPeriod`).
const SECONDS_PER_HOUR: f64 = 3_600.0;

/// How far two instants the SERVICE derived from one another may differ from the span between
/// them and still be the same instant: the slack of rendering a millisecond timestamp and
/// reading it back, not a wait of any kind.
const RENDERING_SLACK_SECONDS: f64 = 0.002;

/// The timestamp member `name` of an answer, as the instant it names.
fn instant(case: &str, body: &str, name: &str) -> f64 {
    let text = member(body, name)
        .unwrap_or_else(|| panic!("case {case:?}: expected a <{name}> member, got {body}"));
    as_timestamp(&text)
        .unwrap_or_else(|| panic!("case {case:?}: <{name}> is no ISO 8601 instant: {text:?}"))
}

/// The span one row asks the snapshot to be locked for.
enum Span {
    /// "The period of time for which to lock the snapshot, in days", as the member spells it.
    Days(&'static str),
    /// "The date and time at which the snapshot lock is to automatically expire", a number of
    /// days out from now.
    Until(i64),
}

/// One row: how the snapshot is locked, and what the lock must then report.
struct Row {
    /// The case name every assertion of the row names.
    case: &'static str,
    /// The mode the lock is taken in.
    mode: &'static str,
    /// The span the request states.
    span: Span,
    /// The cooling-off period the request states, in hours, where it states one.
    cool_off_period: Option<&'static str>,
}

/// THE RULE: every instant and every number a lock reports is derived from the span the
/// request stated, the members the request did not state are absent, and the report of the
/// account's locked snapshots answers the same record.
#[tokio::test]
async fn a_lock_reports_the_span_the_request_stated() {
    let (router, _engine) = super::ec2_query::emulator();
    let rows = [
        Row {
            case: "governance mode for the shortest duration the member publishes",
            mode: LOCK_MODE_GOVERNANCE,
            span: Span::Days("1"),
            cool_off_period: None,
        },
        Row {
            case: "governance mode until an expiration date",
            mode: LOCK_MODE_GOVERNANCE,
            span: Span::Until(3),
            cool_off_period: None,
        },
        Row {
            case: "compliance mode for the longest duration the member publishes",
            mode: LOCK_MODE_COMPLIANCE,
            span: Span::Days("36500"),
            cool_off_period: None,
        },
        Row {
            case: "compliance mode with the shortest cooling-off period the member publishes",
            mode: LOCK_MODE_COMPLIANCE,
            span: Span::Days("7"),
            cool_off_period: Some("1"),
        },
        Row {
            case: "compliance mode until an expiration date, with the longest cooling-off period",
            mode: LOCK_MODE_COMPLIANCE,
            span: Span::Until(400),
            cool_off_period: Some("72"),
        },
    ];

    for row in &rows {
        let case = row.case;
        let snapshot_id = snapshot(case, &router).await;
        let mut params = vec![p("SnapshotId", &snapshot_id), p("LockMode", row.mode)];
        let expiration = match row.span {
            Span::Days(days) => {
                params.push(p("LockDuration", days));
                None
            }
            Span::Until(days) => {
                let at = expiration_date(days);
                params.push(p("ExpirationDate", &at));
                Some(at)
            }
        };
        if let Some(hours) = row.cool_off_period {
            params.push(p("CoolOffPeriod", hours));
        }
        let locked = ok(case, &router, "LockSnapshot", &params).await;

        // "The period of time for which the snapshot is locked, in days" is reported for a
        // lock taken with a duration and for no other: a lock that ends on a date was taken
        // for no number of days, so the member says nothing rather than a number the request
        // never stated.
        let reported_duration = member(&locked, "lockDuration");
        match row.span {
            Span::Days(days) => assert_eq!(
                reported_duration.as_deref(),
                Some(days),
                "case {case:?}: expected the lock duration {days:?} back, got {locked}"
            ),
            Span::Until(_) => assert_eq!(
                reported_duration, None,
                "case {case:?}: a lock that ends on a date reports no lock duration, got \
                 {locked}"
            ),
        }

        // The lock's END: the date the request named, or exactly the requested number of days
        // after the duration started.
        let expires_on = instant(case, &locked, "lockExpiresOn");
        let duration_start = instant(case, &locked, "lockDurationStartTime");
        match row.span {
            Span::Days(days) => {
                let asked: f64 = days.parse().expect("the row states a number of days");
                let held = expires_on - duration_start;
                assert!(
                    (held - asked * SECONDS_PER_DAY).abs() <= RENDERING_SLACK_SECONDS,
                    "case {case:?}: expected the lock to end {asked} days after its duration \
                     started ({} seconds), got {held} seconds apart in {locked}",
                    asked * SECONDS_PER_DAY
                );
            }
            Span::Until(_) => {
                let named = expiration.as_deref().expect("the row named a date");
                let asked = as_timestamp(named)
                    .unwrap_or_else(|| panic!("case {case:?}: {named:?} is an instant"));
                assert!(
                    (expires_on - asked).abs() <= RENDERING_SLACK_SECONDS,
                    "case {case:?}: expected the lock to end at the date the request named \
                     ({asked}), got {expires_on} in {locked}"
                );
            }
        }

        // The COOLING-OFF period: reported, and ending the requested number of hours after the
        // lock was created, for a compliance lock that asked for one — and absent for every
        // other lock, which has no window its lock can still be taken off in.
        let created_on = instant(case, &locked, "lockCreatedOn");
        match row.cool_off_period {
            Some(hours) => {
                assert_eq!(
                    member(&locked, "coolOffPeriod").as_deref(),
                    Some(hours),
                    "case {case:?}: expected the cooling-off period {hours:?} back, got {locked}"
                );
                let asked: f64 = hours.parse().expect("the row states a number of hours");
                let cools_off = instant(case, &locked, "coolOffPeriodExpiresOn");
                let window = cools_off - created_on;
                assert!(
                    (window - asked * SECONDS_PER_HOUR).abs() <= RENDERING_SLACK_SECONDS,
                    "case {case:?}: expected the cooling-off period to end {asked} hours after \
                     the lock was created ({} seconds), got {window} seconds apart in {locked}",
                    asked * SECONDS_PER_HOUR
                );
            }
            None => {
                assert_eq!(
                    (
                        member(&locked, "coolOffPeriod"),
                        member(&locked, "coolOffPeriodExpiresOn")
                    ),
                    (None, None),
                    "case {case:?}: a lock the request asked no cooling-off period for reports \
                     neither the period nor its end, got {locked}"
                );
            }
        }

        // One lock, one record: the report of the account's locked snapshots answers the same
        // members for this snapshot, and answers them again unchanged — reading a lock moves
        // nothing.
        for read in ["the first read", "the second read"] {
            let described = ok(
                case,
                &router,
                "DescribeLockedSnapshots",
                &[p("SnapshotId.1", &snapshot_id)],
            )
            .await;
            assert_eq!(
                elements(&described, "snapshotId"),
                vec![snapshot_id.clone()],
                "case {case:?} / {read}: expected exactly the snapshot this row locked, got \
                 {described}"
            );
            for name in [
                "lockState",
                "lockDuration",
                "coolOffPeriod",
                "coolOffPeriodExpiresOn",
                "lockCreatedOn",
                "lockDurationStartTime",
                "lockExpiresOn",
            ] {
                assert_eq!(
                    element(&described, name).as_deref(),
                    member(&locked, name).as_deref(),
                    "case {case:?} / {read}: expected the report's <{name}> to be the one the \
                     lock answered ({:?}), got {described}",
                    member(&locked, name)
                );
            }
        }
    }
}

/// THE OTHER HALF: a lock or unlock request that states no snapshot or no mode names no lock
/// to take or to take off, and a lock request that only PROBES the caller's permissions takes
/// none — so none of them writes a record the report then has to answer for.
#[tokio::test]
async fn a_lock_request_that_states_too_little_or_only_probes_writes_nothing() {
    let (router, _engine) = super::ec2_query::emulator();
    let snapshot_id = snapshot("the snapshot nothing locks", &router).await;

    // Both `@required` members are modelled `clientOptional`, so a member can reach the
    // handler EMPTY as well as be resolved ABSENT at the boundary — the same mistake, and
    // therefore one code and one wording whichever side of dispatch found it, read from the
    // crate's one definition of the sentence this surface words rather than written out here.
    // The rows differ along WHICH member is missing, along which operation of the pair takes
    // it, and along how it is missing (left out, or carried empty). An empty `LockMode` is not
    // among them: that value is outside the modelled `LockMode` enum, so the boundary refuses
    // it for the value it carried rather than for the member being absent.
    let rows = [
        (
            "a lock that names no snapshot",
            "LockSnapshot",
            vec![p("LockMode", LOCK_MODE_GOVERNANCE), p("LockDuration", "1")],
            "SnapshotId",
        ),
        (
            "a lock whose snapshot is empty",
            "LockSnapshot",
            vec![
                p("SnapshotId", ""),
                p("LockMode", LOCK_MODE_GOVERNANCE),
                p("LockDuration", "1"),
            ],
            "SnapshotId",
        ),
        (
            "a lock that names no mode",
            "LockSnapshot",
            vec![p("SnapshotId", &snapshot_id), p("LockDuration", "1")],
            "LockMode",
        ),
        (
            "an unlock that names no snapshot",
            "UnlockSnapshot",
            vec![],
            "SnapshotId",
        ),
        (
            "an unlock whose snapshot is empty",
            "UnlockSnapshot",
            vec![p("SnapshotId", "")],
            "SnapshotId",
        ),
    ];
    for (case, action, params, missing) in rows {
        let (status, body) = op(&router, action, &params).await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (REFUSAL_STATUS, MISSING_PARAMETER),
            "case {case:?}: expected HTTP {REFUSAL_STATUS} {MISSING_PARAMETER}, got {status} \
             with body {body}"
        );
        assert_eq!(
            error_message(&body),
            missing_required_parameter_message(missing),
            "case {case:?}: expected the sentence EC2 words for a required parameter the \
             request did not state, got {body}"
        );
    }

    // "Checks whether you have the required permissions for the action, WITHOUT ACTUALLY
    // MAKING THE REQUEST" (`DryRun`): the probe is answered, and no lock is taken.
    let (status, body) = op(
        &router,
        "LockSnapshot",
        &[
            p("SnapshotId", &snapshot_id),
            p("LockMode", LOCK_MODE_COMPLIANCE),
            p("LockDuration", "30"),
            p("CoolOffPeriod", "24"),
            p("DryRun", "true"),
        ],
    )
    .await;
    assert_eq!(
        (status, error_code(&body).as_str(), error_message(&body)),
        (
            DRY_RUN_OPERATION_STATUS,
            DRY_RUN_OPERATION,
            DRY_RUN_OPERATION_MESSAGE.to_string()
        ),
        "a probed lock is answered EC2's dry-run verdict, got {status} with body {body}"
    );

    assert_no_lock(&router, &snapshot_id).await;

    // ... and a snapshot no lock holds can be deleted, which is the state a request that wrote
    // nothing must have left it in.
    ok(
        "after the refusals",
        &router,
        "DeleteSnapshot",
        &[p("SnapshotId", &snapshot_id)],
    )
    .await;
}

/// Assert that no lock of the account holds `snapshot_id`.
async fn assert_no_lock(router: &MultiServiceRouter, snapshot_id: &str) {
    let described = ok("no lock", router, "DescribeLockedSnapshots", &[]).await;
    assert!(
        !elements(&described, "snapshotId").contains(&snapshot_id.to_string()),
        "the refused and probed requests must have locked nothing, got {described}"
    );
}
