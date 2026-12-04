// SPDX-License-Identifier: CC0-1.0

//! The state a session REPORTS while work is on it, driven end to end over the same router
//! the emulator boots (awsJson1_1, `x-amz-target: AmazonAthena.<Operation>`), so every
//! assertion is about what an SDK client observes.
//!
//! THE RULE UNDER TEST: a session whose resources are up reports `BUSY` for exactly as long as
//! a calculation submitted into it has not reached a terminal state — "BUSY - The session is
//! processing another task and is unable to accept a calculation" — and `IDLE` again once no
//! such calculation is left, "IDLE - The session is able to accept a calculation"
//! (`SessionStatus$State`). That one state is what EVERY read of the session reports:
//! `GetSession`, `GetSessionStatus` and the `SessionSummary` of `ListSessions`, which also
//! filters on it (`ListSessionsInput$StateFilter`); and a session whose resources are not up —
//! acquiring them, shutting down, gone — keeps the state its own lifecycle puts it in, because
//! nothing is processing on a session that is not running. The work of ONE session decides
//! only that session's state.
//!
//! Each rule is asserted over a TABLE rather than one request: the rows differ along the state
//! each calculation on the session is in (running, completed, failed, cancelled), how many
//! calculations it holds, which session holds them, and the session's own lifecycle state.
//!
//! Nothing here waits on a span of the host's own speed: a session or a calculation that must
//! sit at a point of its lifecycle is seeded with the instants that put it there, and the one
//! transition that is waited for — a calculation of the wire-driven case settling — is waited
//! on by POLLING for the state itself under a deadline far above the span it is due after.
//! That wire-driven case compares the two reads in the order that makes the comparison sound:
//! the session's state is read FIRST and the calculation's after it, so a calculation still in
//! flight at the later read was in flight at the earlier one too.

use std::time::{Duration, SystemTime};

use serde_json::{json, Value};
use service_com_amazonaws_athena_amazonathena::state::{
    self, CalculationOutcome, CalculationRecord, SessionRecord, CALCULATION_STATE_CANCELED,
    CALCULATION_STATE_COMPLETED, CALCULATION_STATE_FAILED, CALCULATION_STATE_RUNNING,
    PYSPARK_ENGINE_VERSION, SESSION_STATE_BUSY, SESSION_STATE_CREATING, SESSION_STATE_IDLE,
    SESSION_STATE_TERMINATED, SESSION_STATE_TERMINATING,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{call, engine_and_router};

/// The Spark enabled workgroup every session below runs in.
const WORK_GROUP: &str = "spark-session-occupancy";

/// The execution role a Spark workgroup accesses user resources through, inside the modelled
/// `RoleArn` pattern.
const EXECUTION_ROLE: &str = "arn:aws:iam::000000000000:role/AthenaSparkExecution";

/// Where that workgroup writes, which is the working directory a session started in it runs
/// under.
const OUTPUT_LOCATION: &str = "s3://athena-results/session-occupancy/";

/// A span long enough that a record seeded with it is past every span this emulator owes — or,
/// used the other way, nowhere near due — for as long as any test run takes.
const WELL_PAST_ANY_RUN: Duration = Duration::from_secs(3_600);

/// The states a calculation no longer runs in, so the session that ran it is free again.
const TERMINAL_CALCULATION_STATES: &[&str] = &[
    CALCULATION_STATE_COMPLETED,
    CALCULATION_STATE_FAILED,
    CALCULATION_STATE_CANCELED,
];

/// How long a poll for a transition the clock owes keeps looking, and how long it waits
/// between looks. The deadline is far above the span any of them is due after, so what is
/// waited on is the CONDITION rather than a span of the host's own speed.
const POLL_INTERVAL: Duration = Duration::from_millis(50);
/// See [`POLL_INTERVAL`].
const POLL_LOOKS: u32 = 2_400;

/// Create the Spark enabled workgroup the sessions below run in.
async fn given_spark_work_group(router: &MultiServiceRouter) {
    let (status, created) = call(
        router,
        "CreateWorkGroup",
        &json!({
            "Name": WORK_GROUP,
            "Configuration": {
                "EngineVersion": { "SelectedEngineVersion": PYSPARK_ENGINE_VERSION },
                "ExecutionRole": EXECUTION_ROLE,
                "ResultConfiguration": { "OutputLocation": OUTPUT_LOCATION }
            }
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "the Spark workgroup {WORK_GROUP} must be created, got {status} with {created:?}"
    );
}

/// Seed one session into `engine`'s store sitting at the lifecycle state `state` names, and
/// hand back its `SessionId`.
///
/// Seeding the stored INSTANTS is what puts a session at an exact point of its lifecycle
/// without waiting for the spans this emulator owes; every call under test is made over the
/// wire. The seed is checked against the record's own lifecycle projection, so a mis-seeded row
/// cannot pass by accident.
fn given_session(engine: &engine::InMemoryEngine, state: &str) -> String {
    let id = state::new_session_id(None);
    let now = SystemTime::now();
    let long_ago = now
        .checked_sub(WELL_PAST_ANY_RUN)
        .expect("an instant this far back exists");
    let mut record = SessionRecord::started(id.clone(), WORK_GROUP.to_string(), None, long_ago);
    match state {
        // Resources not acquired for another hour, so the session stays acquiring them
        // however long the row takes.
        SESSION_STATE_CREATING => {
            record.created_at = now;
            record.resources_due_at = now
                .checked_add(WELL_PAST_ANY_RUN)
                .expect("an instant this far ahead exists");
        }
        SESSION_STATE_IDLE => {}
        SESSION_STATE_TERMINATING => record.terminate(now),
        SESSION_STATE_TERMINATED => record.terminate(long_ago),
        other => panic!("a session cannot be seeded in the state {other:?}"),
    }
    let seeded = record.state_at(SystemTime::now());
    assert_eq!(
        seeded, state,
        "a session seeded as {state:?} must report that lifecycle state, got {seeded:?}"
    );
    let store = state::service_state(engine).expect("this service's state");
    store.lock().sessions.insert(record);
    id
}

/// The reading a run of the code block left: the two streams are saved under the session's
/// working directory, and a seeded row asserts nothing about them — what it needs is an
/// outcome, which is what lets the calculation reach a terminal state at all.
fn reported_outcome(failed: bool) -> CalculationOutcome {
    CalculationOutcome {
        failed,
        run_time: Duration::from_millis(5),
        stdout_uri: None,
        stderr_uri: None,
        result_uri: None,
    }
}

/// Seed one calculation of `session_id` sitting in the `CalculationExecutionState` `state`
/// names, and hand back its `CalculationExecutionId`.
///
/// The instants are placed so the state the row wants is the one the record's own projection
/// reports for the whole row, however long it takes: a calculation still in flight has reported
/// no outcome at all — which is what keeps it running — and one that settled reported its
/// outcome, or was asked to stop, a span ago that is well past due.
fn given_calculation(engine: &engine::InMemoryEngine, session_id: &str, state: &str) -> String {
    let now = SystemTime::now();
    let long_ago = now
        .checked_sub(WELL_PAST_ANY_RUN)
        .expect("an instant this far back exists");
    let mut record = CalculationRecord::submitted(
        state::new_calculation_execution_id(),
        session_id.to_string(),
        WORK_GROUP.to_string(),
        "print('seeded')".to_string(),
        long_ago,
    );
    match state {
        CALCULATION_STATE_RUNNING => {}
        CALCULATION_STATE_COMPLETED => record.outcome = Some(reported_outcome(false)),
        CALCULATION_STATE_FAILED => record.outcome = Some(reported_outcome(true)),
        CALCULATION_STATE_CANCELED => record.stop_requested_at = Some(long_ago),
        other => panic!("a calculation cannot be seeded in the state {other:?}"),
    }
    let seeded = record.state_at(SystemTime::now());
    assert_eq!(
        seeded, state,
        "a calculation seeded as {state:?} must report it, got {seeded:?}"
    );
    let id = record.id.clone();
    let store = state::service_state(engine).expect("this service's state");
    store.lock().calculations.insert(record, None);
    id
}

/// The `State` `GetSession` reports for `session_id`.
async fn get_session_state(router: &MultiServiceRouter, case: &str, session_id: &str) -> String {
    let (status, read) = call(router, "GetSession", &json!({ "SessionId": session_id })).await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetSession({session_id}) must answer 200, got {status} with {read:?}"
    );
    read["Status"]["State"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: a read must report a state, got {read:?}"))
        .to_string()
}

/// The whole `SessionStatus` `GetSessionStatus` reports for `session_id`.
async fn get_session_status(router: &MultiServiceRouter, case: &str, session_id: &str) -> Value {
    let (status, read) = call(
        router,
        "GetSessionStatus",
        &json!({ "SessionId": session_id }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetSessionStatus({session_id}) must answer 200, got {status} with \
         {read:?}"
    );
    read["Status"].clone()
}

/// The sessions `ListSessions` reports for the workgroup, by `SessionId`, narrowed by
/// `state_filter` where the request carries one.
async fn listed_sessions(
    router: &MultiServiceRouter,
    case: &str,
    state_filter: Option<&str>,
) -> Vec<(String, String)> {
    let mut request = json!({ "WorkGroup": WORK_GROUP, "MaxResults": 100 });
    if let Some(filter) = state_filter {
        request["StateFilter"] = json!(filter);
    }
    let (status, listed) = call(router, "ListSessions", &request).await;
    assert_eq!(
        status, 200,
        "case {case:?}: ListSessions({request}) must answer 200, got {status} with {listed:?}"
    );
    listed["Sessions"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|entry| {
            let id = entry["SessionId"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: every entry names its session, got \
                     {entry:?}"))
                .to_string();
            let state = entry["Status"]["State"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: every entry reports a state, got \
                     {entry:?}"))
                .to_string();
            (id, state)
        })
        .collect()
}

/// The state the listing reports for `session_id`, or `None` when the listing does not carry
/// that session at all.
fn listed_state(listed: &[(String, String)], session_id: &str) -> Option<String> {
    listed
        .iter()
        .find(|(id, _)| id == session_id)
        .map(|(_, state)| state.clone())
}

/// The `State` a read of the calculation `id` reports.
async fn calculation_state(router: &MultiServiceRouter, case: &str, id: &str) -> String {
    let (status, read) = call(
        router,
        "GetCalculationExecutionStatus",
        &json!({ "CalculationExecutionId": id }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetCalculationExecutionStatus({id}) must answer 200, got {status} with \
         {read:?}"
    );
    read["Status"]["State"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: a read must report a state, got {read:?}"))
        .to_string()
}

/// Assert that every read of `session_id` reports `expected`, and that the state is reported
/// with the instants that state follows from: an idle instant exactly while the session is
/// idle ("Can be empty if the session is not currently idle").
async fn assert_every_read_reports(
    router: &MultiServiceRouter,
    case: &str,
    session_id: &str,
    expected: &str,
) {
    let read = get_session_state(router, case, session_id).await;
    assert_eq!(
        read, expected,
        "case {case:?}: GetSession must report {expected:?}, got {read:?}"
    );
    let status = get_session_status(router, case, session_id).await;
    assert_eq!(
        status["State"].as_str(),
        Some(expected),
        "case {case:?}: GetSessionStatus must report {expected:?}, got {status:?}"
    );
    assert_eq!(
        status["IdleSinceDateTime"].is_null(),
        expected != SESSION_STATE_IDLE,
        "case {case:?}: an idle instant is reported exactly while the session is idle, got \
         {status:?}"
    );
    let listed = listed_sessions(router, case, None).await;
    assert_eq!(
        listed_state(&listed, session_id).as_deref(),
        Some(expected),
        "case {case:?}: the listing must report {expected:?} for {session_id}, got {listed:?}"
    );
}

/// RULE: a session whose resources are up reports BUSY for exactly as long as a calculation of
/// it has not settled, and IDLE once none is left — in every read of the session, and in the
/// state a listing filters on.
#[tokio::test]
async fn a_session_reports_busy_exactly_while_a_calculation_of_it_is_in_flight() {
    let (engine, router) = engine_and_router();
    given_spark_work_group(&router).await;

    // (case, the calculations seeded onto that row's session, the state every read must then
    // report for it)
    let rows: &[(&str, &[&str], &str)] = &[
        ("a session nothing was submitted into", &[], SESSION_STATE_IDLE),
        (
            "a session with one calculation still running",
            &[CALCULATION_STATE_RUNNING],
            SESSION_STATE_BUSY,
        ),
        (
            "a session whose calculation completed",
            &[CALCULATION_STATE_COMPLETED],
            SESSION_STATE_IDLE,
        ),
        (
            "a session whose calculation failed",
            &[CALCULATION_STATE_FAILED],
            SESSION_STATE_IDLE,
        ),
        (
            "a session whose calculation was cancelled",
            &[CALCULATION_STATE_CANCELED],
            SESSION_STATE_IDLE,
        ),
        (
            "a session whose three calculations all settled",
            &[
                CALCULATION_STATE_COMPLETED,
                CALCULATION_STATE_FAILED,
                CALCULATION_STATE_CANCELED,
            ],
            SESSION_STATE_IDLE,
        ),
        (
            "a session holding settled calculations and one still running",
            &[
                CALCULATION_STATE_COMPLETED,
                CALCULATION_STATE_FAILED,
                CALCULATION_STATE_CANCELED,
                CALCULATION_STATE_RUNNING,
            ],
            SESSION_STATE_BUSY,
        ),
    ];

    // Every session of the workgroup, with the state it must keep reporting: a row's own work
    // decides that row's session alone, so each earlier session is asserted again on every
    // later row.
    let mut sessions: Vec<(String, &str, &str)> = Vec::new();
    for &(case, calculations, expected) in rows {
        let session_id = given_session(&engine, SESSION_STATE_IDLE);
        let mut ids = Vec::new();
        for calculation in calculations {
            ids.push(given_calculation(&engine, &session_id, calculation));
        }
        sessions.push((session_id.clone(), case, expected));

        for (held, held_case, held_expected) in &sessions {
            let case = format!("{case} (reading {held_case})");
            assert_every_read_reports(&router, &case, held, held_expected).await;
        }

        // The listing FILTERS on that same state: the session is reported under the state it
        // is in and under no other.
        for filter in [SESSION_STATE_IDLE, SESSION_STATE_BUSY] {
            let case = format!("{case}, filtered on {filter}");
            let listed = listed_sessions(&router, &case, Some(filter)).await;
            assert_eq!(
                listed_state(&listed, &session_id).is_some(),
                filter == expected,
                "case {case:?}: the session must be listed under {expected:?} and under no \
                 other state, got {listed:?}"
            );
        }

        // The reads changed nothing a later caller sees: the session reports the same state
        // again, and every calculation of it is in the state it was seeded in.
        let again = get_session_state(&router, case, &session_id).await;
        assert_eq!(
            again, expected,
            "case {case:?}: reading the session must not move it on, got {again:?}"
        );
        for (calculation, state) in ids.iter().zip(calculations.iter()) {
            let read = calculation_state(&router, case, calculation).await;
            assert_eq!(
                read, *state,
                "case {case:?}: reading the session must not move its calculation on, got \
                 {read:?}"
            );
        }
    }
}

/// RULE: a session whose resources are not up reports the state its own lifecycle puts it in,
/// whatever was submitted into it — nothing is processing on a session that is not running —
/// and a listing reports the active ones alone.
#[tokio::test]
async fn work_on_a_session_does_not_override_its_own_lifecycle() {
    let (engine, router) = engine_and_router();
    given_spark_work_group(&router).await;

    // (case, the lifecycle state the session is seeded at, whether a listing reports it)
    let rows = [
        (
            "a session still acquiring its resources",
            SESSION_STATE_CREATING,
            true,
        ),
        ("a session shutting down", SESSION_STATE_TERMINATING, false),
        (
            "a session whose resources are gone",
            SESSION_STATE_TERMINATED,
            false,
        ),
    ];
    for (case, seeded, listed_at_all) in rows {
        let session_id = given_session(&engine, seeded);
        given_calculation(&engine, &session_id, CALCULATION_STATE_RUNNING);

        let read = get_session_state(&router, case, &session_id).await;
        assert_eq!(
            read, seeded,
            "case {case:?}: a session that is not running must report {seeded:?}, got {read:?}"
        );
        let listed = listed_sessions(&router, case, None).await;
        assert_eq!(
            listed_state(&listed, &session_id).is_some(),
            listed_at_all,
            "case {case:?}: expected the listing to report this session: {listed_at_all}, got \
             {listed:?}"
        );
    }
}

/// RULE: the same rule over the WIRE-driven path — a calculation a client submits occupies its
/// session until it settles, and the session reads IDLE again from then on.
///
/// The implication is what is asserted, in the order that makes it sound: the session's state
/// is read first and the calculation's after it, so a calculation still in flight at the later
/// read was in flight at the earlier one too and the session must have been BUSY then.
#[tokio::test]
async fn a_submitted_calculation_occupies_its_session_until_it_settles() {
    let (engine, router) = engine_and_router();
    given_spark_work_group(&router).await;

    // (case, the cell submitted, whether the calculation is asked to stop before it settles)
    let rows = [
        ("a cell that runs to its end", "print('occupied')", false),
        ("a cell whose calculation is cancelled", "print('stopped')", true),
    ];
    for (case, code_block, stopped) in rows {
        let session_id = given_session(&engine, SESSION_STATE_IDLE);
        let (status, submitted) = call(
            &router,
            "StartCalculationExecution",
            &json!({ "SessionId": session_id, "CodeBlock": code_block }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the submission must be accepted, got {status} with {submitted:?}"
        );
        let calculation = submitted["CalculationExecutionId"]
            .as_str()
            .unwrap_or_else(|| {
                panic!("case {case:?}: a submission must answer with an id, got {submitted:?}")
            })
            .to_string();
        if stopped {
            let (status, answer) = call(
                &router,
                "StopCalculationExecution",
                &json!({ "CalculationExecutionId": calculation }),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: the cancellation must be accepted, got {status} with {answer:?}"
            );
        }

        let mut settled = None;
        for _ in 0..POLL_LOOKS {
            // The session FIRST, the calculation after it: that order is what lets a reading
            // of the calculation stand for the instant the session was read at.
            let session_state = get_session_state(&router, case, &session_id).await;
            let state = calculation_state(&router, case, &calculation).await;
            if TERMINAL_CALCULATION_STATES.contains(&state.as_str()) {
                settled = Some(state);
                break;
            }
            assert_eq!(
                session_state, SESSION_STATE_BUSY,
                "case {case:?}: a session whose calculation was still in {state:?} must report \
                 {SESSION_STATE_BUSY:?}, got {session_state:?}"
            );
            ::tokio::time::sleep(POLL_INTERVAL).await;
        }
        let settled = settled.unwrap_or_else(|| {
            panic!("case {case:?}: the calculation {calculation} never settled")
        });

        // Once nothing is in flight the session is able to accept a calculation again, in
        // every read of it — derived from the calculation's own instants, so no poll is owed
        // for it.
        assert_every_read_reports(&router, case, &session_id, SESSION_STATE_IDLE).await;
        assert!(
            TERMINAL_CALCULATION_STATES.contains(&settled.as_str()),
            "case {case:?}: expected the calculation to have settled, got {settled:?}"
        );
    }
}
