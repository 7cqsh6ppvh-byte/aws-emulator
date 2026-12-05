// SPDX-License-Identifier: CC0-1.0

//! What a request does with the CLAIM it took on the call a maintenance-window dispatch owes,
//! once that call has been attempted.
//!
//! The RULE pinned here: **a request that reports a run of a maintenance window takes the call
//! one of its dispatches owes the service the task's `TaskArn` names, and what it does with that
//! claim afterwards follows from what the call established. A call that was SERVED — the serving
//! service minted an id for the work, or refused it — is recorded on the invocation and owed no
//! more. A call nothing established anything about, because it was not made at all, is owed
//! AGAIN with the claim GIVEN BACK, so the very next request that reports the run takes it:
//! nothing is recorded for work nothing performed, and no caller has to wait out the span a
//! claim is held for to see the dispatch attempted again.**
//!
//! Why it matters, and why it is pinned over a SET of inputs rather than for one dispatch: the
//! call is bounded by a span of this host's clock
//! (`state::maintenance_window_dispatch::START_CEILING`), so whether it is made inside that span
//! is a property of how loaded the host is rather than of the request. A claim kept for a call
//! that was not made would hold the dispatch — and with it the task execution, the run and every
//! priority group queued behind them — where it stands for as long as a claim is held
//! (`state::maintenance_window_dispatch::START_CLAIM_LEASE`), which is longer than a caller
//! polling the run waits; the run would then get going on a fast host and not on a slow one. With
//! the claim given back, the next read attempts the call again, so what a caller sees depends on
//! the clock reaching the instants the run owes and never on how fast this host is.
//!
//! The rows differ along what the rule generalises over: WHICH KIND of call the dispatch owes —
//! one that SUBMITS the work and one that RUNS it
//! (`state::maintenance_window_dispatch::StartKind`), the two kinds a dispatch of any task type
//! is one of — and WHAT the attempt came to (an id minted, a refusal, nothing established).
//! Everything here is driven through the store's own dispatch API, which is where a claim is
//! taken and recorded; what a dispatch PERFORMS end to end is driven through real requests in
//! `all/maintenance_window_schedule_runs.rs` and in the router's own suites.

use std::time::{Duration, SystemTime};

use service_com_amazonaws_ssm_amazonssm::state::maintenance_window_dispatch::{
    OwedTaskStart, StartKind, StartOutcome, EXECUTION_ARN_PATH, START_CLAIM_LEASE,
    STEP_FUNCTIONS_SERVICE, START_EXECUTION_OPERATION, TASK_TYPE_LAMBDA, TASK_TYPE_STEP_FUNCTIONS,
};
use service_com_amazonaws_ssm_amazonssm::state::maintenance_window_execution_task_invocations::MaintenanceWindowExecutionTaskInvocationRecord;
use service_com_amazonaws_ssm_amazonssm::state::maintenance_window_executions::{
    MaintenanceWindowExecutionRecord, EXECUTION_STATUS_PENDING,
};
use service_com_amazonaws_ssm_amazonssm::state::maintenance_window_runs::{
    DispatchWork, EXECUTION_STATUS_FAILED, EXECUTION_STATUS_IN_PROGRESS, RUN_STEP,
};
use service_com_amazonaws_ssm_amazonssm::state::ComAmazonawsSsmAmazonssmState;

/// The Region every record below lives in.
const REGION: &str = "us-west-2";

/// The window every run below is a run of.
const WINDOW: &str = "mw-0123456789abcdef0";

/// The run every invocation below belongs to.
const RUN: &str = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";

/// The task execution it belongs to.
const TASK: &str = "11111111-2222-3333-4444-555555555555";

/// The invocation itself.
const INVOCATION: &str = "66666666-7777-8888-9999-aaaaaaaaaaaa";

/// The role every dispatch below runs as.
const ROLE: &str = "arn:aws:iam::123456789012:role/window";

/// A clock reading `seconds` after the epoch.
fn epoch(seconds: u64) -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(seconds)
}

/// When the run below opened.
fn opened_at() -> SystemTime {
    epoch(1_000)
}

/// When that run DISPATCHED its invocation, which is the earliest instant the call that dispatch
/// owes may be taken at — one span of a run after it opened.
fn dispatched_at() -> SystemTime {
    opened_at() + RUN_STEP
}

/// A store holding one run of [`WINDOW`] whose one invocation owes a call of `kind`, dispatched
/// and so takeable from [`dispatched_at`].
fn owing_store(kind: StartKind) -> ComAmazonawsSsmAmazonssmState {
    let mut store = ComAmazonawsSsmAmazonssmState::default();
    store.insert_maintenance_window_execution(MaintenanceWindowExecutionRecord {
        window_execution_id: RUN.to_string(),
        window_id: WINDOW.to_string(),
        region: REGION.to_string(),
        started_at: opened_at(),
        ended_at: None,
        status: EXECUTION_STATUS_PENDING.to_string(),
        status_details: None,
        task_execution_ids: vec![TASK.to_string()],
        cancelled_at: None,
        // The run was opened for the occurrence it started at.
        occurrence: opened_at(),
    });
    store.insert_maintenance_window_execution_task_invocation(
        MaintenanceWindowExecutionTaskInvocationRecord {
            region: REGION.to_string(),
            window_execution_id: RUN.to_string(),
            task_execution_id: TASK.to_string(),
            invocation_id: INVOCATION.to_string(),
            execution_id: None,
            // The task TYPE decides which call a dispatch owes, and the two kinds below are
            // the two a dispatch of any type is one of: a state machine is STARTED (the
            // serving service answers as soon as it has admitted the work) and a function is
            // INVOKED (it answers only once the run of it is over).
            task_type: match kind {
                StartKind::Submitted(_) => TASK_TYPE_STEP_FUNCTIONS.to_string(),
                StartKind::Awaited => TASK_TYPE_LAMBDA.to_string(),
            },
            parameters: None,
            status: EXECUTION_STATUS_IN_PROGRESS.to_string(),
            status_details: None,
            started_at: dispatched_at(),
            ended_at: None,
            owner_information: None,
            window_target_id: None,
            owed_start: Some(OwedTaskStart {
                service: STEP_FUNCTIONS_SERVICE,
                operation: START_EXECUTION_OPERATION,
                body: r#"{"stateMachineArn":"arn:aws:states:us-west-2:123456789012:stateMachine:ssm-probe","input":"{}"}"#
                    .to_string(),
                kind,
                service_role_arn: ROLE.to_string(),
                claimed_at: None,
            }),
            work: DispatchWork::None,
        },
    );
    store
}

/// The invocation of [`owing_store`] as that store now holds it.
fn held(store: &ComAmazonawsSsmAmazonssmState) -> MaintenanceWindowExecutionTaskInvocationRecord {
    store
        .maintenance_window_execution_task_invocation(REGION, RUN, TASK, INVOCATION)
        .expect("the invocation is still held")
        .clone()
}

/// One row of [`a_claim_is_given_back_when_the_call_established_nothing`]: the case, the kind of
/// call the dispatch owes, what the attempt came to, whether the call is owed afterwards, and
/// whether the NEXT request may take it at the same instant.
type ClaimRow = (&'static str, StartKind, StartOutcome, bool, bool);

/// RULE: a claim on the call a dispatch owes is given back the instant the attempt established
/// nothing about it, so the next request that reports the run takes it — while a call the serving
/// service answered, either way, is recorded and owed no more.
///
/// The rows differ along the two things the rule generalises over: the KIND of call the dispatch
/// owes, and what the attempt came to.
#[test]
fn a_claim_is_given_back_when_the_call_established_nothing() {
    let rows: [ClaimRow; 6] = [
        (
            "a submitted call the serving service admitted",
            StartKind::Submitted(EXECUTION_ARN_PATH),
            StartOutcome::Started(Some(
                "arn:aws:states:us-west-2:123456789012:execution:m:r".to_string(),
            )),
            false,
            false,
        ),
        (
            "a submitted call the serving service refused",
            StartKind::Submitted(EXECUTION_ARN_PATH),
            StartOutcome::Refused("An error occurred (AccessDeniedException)".to_string()),
            false,
            false,
        ),
        (
            "a submitted call nothing was established about",
            StartKind::Submitted(EXECUTION_ARN_PATH),
            StartOutcome::NotMade,
            true,
            true,
        ),
        (
            "a call that ran the work and answered for it",
            StartKind::Awaited,
            StartOutcome::Started(Some("a1b2c3d4-e5f6-7890-abcd-ef1234567890".to_string())),
            false,
            false,
        ),
        (
            "a call that ran the work and came back a failure",
            StartKind::Awaited,
            StartOutcome::Refused("Invoke reported Unhandled: {}".to_string()),
            false,
            false,
        ),
        (
            "a call that was to run the work and was not made",
            StartKind::Awaited,
            StartOutcome::NotMade,
            true,
            true,
        ),
    ];

    for (case, kind, outcome, owed, takeable_again) in rows {
        let mut store = owing_store(kind);
        let at = dispatched_at();
        let claimed = store
            .claim_maintenance_window_start(REGION, at)
            .unwrap_or_else(|| panic!("case {case:?}: the dispatched invocation's call is taken"));
        store.record_maintenance_window_start(&claimed, outcome, at);

        let record = held(&store);
        assert_eq!(
            record.owed_start.is_some(),
            owed,
            "case {case:?}: expected still owed={owed}, got {:?}",
            record.owed_start
        );
        // The claim is given back AT ONCE: the next request takes the call at the same instant,
        // rather than waiting out the span a claim is held for.
        let again = store.claim_maintenance_window_start(REGION, at);
        assert_eq!(
            again.is_some(),
            takeable_again,
            "case {case:?}: expected the next request to take the call again={takeable_again}, \
             got {again:?}"
        );
        // ...and nothing was recorded for work nothing performed: a dispatch whose call was not
        // made reports no id and no failure of its own.
        if owed {
            assert_eq!(
                record.execution_id, None,
                "case {case:?}: expected no id for work nothing performed, got {record:?}"
            );
            assert_ne!(
                record.status, EXECUTION_STATUS_FAILED,
                "case {case:?}: expected the dispatch not to be failed for a call nothing made, \
                 got {record:?}"
            );
            assert_eq!(
                record.work,
                DispatchWork::None,
                "case {case:?}: expected no work in flight for a call nothing made, got {record:?}"
            );
        }
    }
}

/// RULE (the other half of the same one): a claim a request is still holding is not taken by
/// another until that request has recorded what the call came to, or until the claim has lapsed —
/// so one dispatch performs one piece of work however many requests report the run.
///
/// The rows differ along how long after the claim the next request looks, which is what decides
/// whether the claim still stands.
#[test]
fn a_claim_still_held_is_not_taken_twice() {
    // (case, how long after the claim the next request looks, taken again)
    let rows: [(&str, Duration, bool); 4] = [
        ("the same instant", Duration::ZERO, false),
        ("a span of a run later", RUN_STEP, false),
        (
            "one second before the claim lapses",
            START_CLAIM_LEASE - Duration::from_secs(1),
            false,
        ),
        ("the instant it lapses", START_CLAIM_LEASE, true),
    ];

    for (case, elapsed, again) in rows {
        let mut store = owing_store(StartKind::Submitted(EXECUTION_ARN_PATH));
        let at = dispatched_at();
        assert!(
            store.claim_maintenance_window_start(REGION, at).is_some(),
            "case {case:?}: the first request takes the call"
        );
        let retaken = store.claim_maintenance_window_start(REGION, at + elapsed);
        assert_eq!(
            retaken.is_some(),
            again,
            "case {case:?}: expected taken again={again}, got {retaken:?}"
        );
    }
}
