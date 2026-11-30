// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for `GetSessionEndpoint`, driven over the same router the emulator boots
//! (awsJson1_1, `x-amz-target: AmazonAthena.<Operation>`): it "Gets a connection endpoint and
//! authentication token for a given session Id".
//!
//! THE RULE UNDER TEST: Athena hands that connection out through its own notebook interface
//! and to no caller of this API, so the call is REFUSED for every session — including one this
//! account holds whose resources are up and that is running work — in the one sentence this
//! service states about a session-addressed request it will not act on, and it is refused
//! consistently rather than on some attempts. The request's own input is judged first, so each
//! condition keeps its own words: a session id this account holds no session under is refused
//! as a reference this service will not act on, and a session whose resources are not up — one
//! still being started, one shutting down, one whose resources are gone — is refused for the
//! STATE it is in, in the sentence Athena words for that class.
//!
//! The rows differ along what the rule generalises over: how many times the endpoint is asked
//! for, which notebook the session was started in (one, or none at all), which session of
//! several the request names, whether a calculation of that session is running, the shape of an
//! id that names no session, and which non-running state the session is in.
//!
//! Nothing here waits for a fixed span: a test that needs a transition the clock owes POLLS
//! for the state it is waiting on, under a deadline far above the span that transition is due
//! after, and a session that must SIT at a point of its lifecycle is seeded with the instants
//! that put it there.

use std::time::{Duration, SystemTime};

use serde_json::{json, Value};
use service_com_amazonaws_athena_amazonathena::state::{
    self, session_endpoint_unavailable, SessionRecord, CALCULATION_STATE_RUNNING,
    ERROR_CODE_INVALID_INPUT, ERROR_CODE_UNAUTHORIZED, NOTEBOOK_ID_CONFIG, PYSPARK_ENGINE_VERSION,
    SESSION_NOT_FOUND, SESSION_STATE_CREATING, SESSION_STATE_IDLE, SESSION_STATE_TERMINATED,
    SESSION_STATE_TERMINATING,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{assert_refusal, call, engine_and_router};

/// The Spark enabled workgroup every session below runs in.
const WORK_GROUP: &str = "spark-session-endpoint";

/// How long a poll for a transition the clock owes keeps looking, and how long it waits
/// between looks. The deadline is far above the span a session's shutdown is due after, so the
/// CONDITION is what is waited on rather than a span of the host's own speed.
const POLL_INTERVAL: Duration = Duration::from_millis(50);
/// See [`POLL_INTERVAL`].
const POLL_LOOKS: u32 = 1_200;

/// Create the Spark enabled workgroup every session below is started in.
async fn given_spark_work_group(router: &MultiServiceRouter) {
    let (status, created) = call(
        router,
        "CreateWorkGroup",
        &json!({
            "Name": WORK_GROUP,
            "Configuration": {
                "EngineVersion": { "SelectedEngineVersion": PYSPARK_ENGINE_VERSION },
                "ExecutionRole": "arn:aws:iam::000000000000:role/AthenaSparkExecution",
                "ResultConfiguration": { "OutputLocation": "s3://athena-spark/sessions/" }
            }
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "the Spark workgroup must be created, got {status} with {created:?}"
    );
}

/// Create the notebook `name` in [`WORK_GROUP`] and hand back its `NotebookId`.
async fn given_notebook(router: &MultiServiceRouter, name: &str) -> String {
    let (status, created) = call(
        router,
        "CreateNotebook",
        &json!({ "WorkGroup": WORK_GROUP, "Name": name }),
    )
    .await;
    assert_eq!(
        status, 200,
        "the notebook {name} must be created, got {status} with {created:?}"
    );
    created["NotebookId"]
        .as_str()
        .unwrap_or_else(|| panic!("CreateNotebook must answer with an id, got {created:?}"))
        .to_string()
}

/// Start one session in [`WORK_GROUP`], bound to `notebook_id` when one is given, and hand
/// back its `SessionId`.
async fn given_session(router: &MultiServiceRouter, notebook_id: Option<&str>) -> String {
    let engine_configuration = match notebook_id {
        Some(notebook_id) => json!({
            "CoordinatorDpuSize": 1,
            "MaxConcurrentDpus": 4,
            "DefaultExecutorDpuSize": 1,
            "AdditionalConfigs": { NOTEBOOK_ID_CONFIG: notebook_id }
        }),
        None => json!({
            "CoordinatorDpuSize": 1,
            "MaxConcurrentDpus": 4,
            "DefaultExecutorDpuSize": 1
        }),
    };
    let (status, started) = call(
        router,
        "StartSession",
        &json!({ "WorkGroup": WORK_GROUP, "EngineConfiguration": engine_configuration }),
    )
    .await;
    assert_eq!(
        status, 200,
        "StartSession must be accepted, got {status} with {started:?}"
    );
    started["SessionId"]
        .as_str()
        .unwrap_or_else(|| panic!("StartSession must answer with a SessionId, got {started:?}"))
        .to_string()
}

/// One `GetSessionEndpoint` call for `session_id`.
async fn endpoint_of(router: &MultiServiceRouter, session_id: &str) -> (u16, Value) {
    call(
        router,
        "GetSessionEndpoint",
        &json!({ "SessionId": session_id }),
    )
    .await
}

/// Poll until the session `session_id` reports `wanted`.
async fn settled_in(router: &MultiServiceRouter, session_id: &str, wanted: &str) {
    for _ in 0..POLL_LOOKS {
        let (status, body) = call(
            router,
            "GetSessionStatus",
            &json!({ "SessionId": session_id }),
        )
        .await;
        assert_eq!(
            status, 200,
            "GetSessionStatus({session_id}) must answer 200 while polling, got {status} with \
             {body:?}"
        );
        if body["Status"]["State"].as_str() == Some(wanted) {
            return;
        }
        ::tokio::time::sleep(POLL_INTERVAL).await;
    }
    panic!("the session {session_id} never reached {wanted}");
}

/// Submit one calculation into `session_id` and poll it to [`CALCULATION_STATE_RUNNING`], so
/// the session has work in flight when the endpoint is asked for.
async fn given_running_calculation(router: &MultiServiceRouter, session_id: &str) -> String {
    let (status, submitted) = call(
        router,
        "StartCalculationExecution",
        // A cell that waits far longer than any run of this suite, so it is still in flight
        // while the endpoint is asked for.
        &json!({ "SessionId": session_id, "CodeBlock": "import time\ntime.sleep(600)" }),
    )
    .await;
    assert_eq!(
        status, 200,
        "a calculation must be submitted, got {status} with {submitted:?}"
    );
    let id = submitted["CalculationExecutionId"]
        .as_str()
        .unwrap_or_else(|| panic!("a submission must answer with an id, got {submitted:?}"))
        .to_string();
    for _ in 0..POLL_LOOKS {
        let (status, read) = call(
            router,
            "GetCalculationExecutionStatus",
            &json!({ "CalculationExecutionId": id }),
        )
        .await;
        assert_eq!(
            status, 200,
            "GetCalculationExecutionStatus({id}) must answer 200 while polling, got {status} \
             with {read:?}"
        );
        if read["Status"]["State"].as_str() == Some(CALCULATION_STATE_RUNNING) {
            return id;
        }
        ::tokio::time::sleep(POLL_INTERVAL).await;
    }
    panic!("the calculation {id} never reached {CALCULATION_STATE_RUNNING}");
}

/// RULE: a session whose resources are UP hands out no connection either — the call is refused
/// for it in the reference sentence, and refused that way on every attempt rather than on some
/// of them.
#[tokio::test]
async fn a_running_session_is_refused_the_connection_on_every_attempt() {
    let (_engine, router) = engine_and_router();
    given_spark_work_group(&router).await;
    let notebook_id = given_notebook(&router, "endpoint.ipynb").await;

    // The rows differ along which notebook the session was started in and whether a
    // calculation of it is running: the refusal is about the CALLER rather than about the
    // session, so neither changes it.
    let cases: Vec<(&str, Option<String>, bool)> = vec![
        ("a session started in a notebook", Some(notebook_id), false),
        ("a session bound to no notebook", None, false),
        ("a session with a calculation running", None, true),
    ];

    for (case, notebook, running) in &cases {
        let session_id = given_session(&router, notebook.as_deref()).await;
        // Waited on by POLLING for the state rather than by sleeping out the span it is due
        // after.
        settled_in(&router, &session_id, SESSION_STATE_IDLE).await;
        if *running {
            given_running_calculation(&router, &session_id).await;
        }

        // Five attempts for the same session: each is refused, and refused alike — a client
        // retrying is never served.
        for attempt in 1..=5 {
            let (status, refused) = endpoint_of(&router, &session_id).await;
            assert_refusal(
                &format!("{case}, attempt {attempt}"),
                status,
                &refused,
                ERROR_CODE_UNAUTHORIZED,
                SESSION_NOT_FOUND,
            );
        }

        // Asking changed nothing a later caller sees: the session still reads, in the state it
        // was in.
        let (status, read) = call(&router, "GetSession", &json!({ "SessionId": session_id })).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the session must still read, got {status} with {read:?}"
        );
        assert_eq!(
            read["SessionId"].as_str(),
            Some(session_id.as_str()),
            "case {case:?}: the read must be of that same session, got {read:?}"
        );
        assert_ne!(
            read["Status"]["State"].as_str(),
            Some(SESSION_STATE_TERMINATED),
            "case {case:?}: asking for an endpoint must not shut the session down, got {read:?}"
        );
    }
}

/// RULE: the request's own input is judged BEFORE that refusal, so a session id this account
/// holds no session under and a session whose resources are not up each keep the words of
/// their own condition.
#[tokio::test]
async fn an_unknown_and_a_closed_session_keep_the_words_of_their_own_condition() {
    let (_engine, router) = engine_and_router();
    given_spark_work_group(&router).await;
    let session_id = given_session(&router, None).await;
    settled_in(&router, &session_id, SESSION_STATE_IDLE).await;

    // Rows differ along the shape of an id that names no session: a UUID nothing minted, a
    // single character, the longest `SessionId` the model admits, and one character away from
    // a session this account does hold.
    let flipped = format!(
        "{}{}",
        if session_id.starts_with('a') { "b" } else { "a" },
        &session_id[1..]
    );
    let unknown: Vec<(&str, String)> = vec![
        (
            "a UUID nothing minted",
            "00000000-0000-4000-8000-000000000000".to_string(),
        ),
        ("a single character", "s".to_string()),
        ("the longest id the model admits", "s".repeat(256)),
        ("one character from a held id", flipped),
    ];
    for (case, id) in unknown {
        let (status, refused) = endpoint_of(&router, &id).await;
        assert_refusal(
            case,
            status,
            &refused,
            ERROR_CODE_UNAUTHORIZED,
            SESSION_NOT_FOUND,
        );
    }

    // Once the session has been asked to shut down there is nothing left to connect to, from
    // the instant the shutdown is asked for through the state it settles in — and the refusal
    // names the state the session is in, which is a DIFFERENT sentence from the reference one
    // above.
    let (status, terminated) = call(
        &router,
        "TerminateSession",
        &json!({ "SessionId": session_id }),
    )
    .await;
    assert_eq!(
        status, 200,
        "the terminate must be accepted, got {status} with {terminated:?}"
    );
    let (status, refused) = endpoint_of(&router, &session_id).await;
    assert_refusal(
        "a session that is shutting down",
        status,
        &refused,
        ERROR_CODE_INVALID_INPUT,
        &expected_refusal(SESSION_STATE_TERMINATING),
    );

    settled_in(&router, &session_id, SESSION_STATE_TERMINATED).await;
    let (status, refused) = endpoint_of(&router, &session_id).await;
    assert_refusal(
        "a session whose resources are gone",
        status,
        &refused,
        ERROR_CODE_INVALID_INPUT,
        &expected_refusal(SESSION_STATE_TERMINATED),
    );

    // The two refusals are different sentences: a client branching on them can tell a session
    // it must not ask about again from one it closed itself.
    assert_ne!(
        SESSION_NOT_FOUND,
        expected_refusal(SESSION_STATE_TERMINATED),
        "the reference and the closed-session refusals must not read alike"
    );
}

/// The sentence a session whose resources are not up is refused with, built here from the
/// fixed text and the state it names — so a message that dropped either part fails the row,
/// and the state a session being STARTED is named by is the one Athena's own lifecycle gives
/// it rather than the `SessionState` a status read reports.
fn expected_refusal(state: &str) -> String {
    let named = if state == SESSION_STATE_CREATING {
        "PROVISIONING"
    } else {
        state
    };
    format!("Can not generate Session endpoint URL for Session in {named} state")
}

/// RULE: a session's resources have to be UP for the state gate to be past, so a session that
/// is still being started is refused for its state as surely as one that is shutting down —
/// and a session that IS up is refused in the reference sentence instead.
///
/// Each row SEEDS a session at one point of its lifecycle, with the instants that hold it
/// there for as long as any test run takes, so which state the row is about does not depend on
/// how fast the host runs.
#[tokio::test]
async fn a_session_whose_resources_are_not_up_is_refused_for_its_state() {
    let (engine, router) = engine_and_router();
    given_spark_work_group(&router).await;

    // A span long enough that a seeded instant is nowhere near due — or well past due — for as
    // long as any test run takes.
    const WELL_PAST_ANY_RUN: Duration = Duration::from_secs(3_600);

    // (case, the state the seeded session must report)
    let rows = [
        ("a session being started", SESSION_STATE_CREATING),
        ("a session shutting down", SESSION_STATE_TERMINATING),
        (
            "a session whose resources are gone",
            SESSION_STATE_TERMINATED,
        ),
        ("a session able to take work", SESSION_STATE_IDLE),
    ];
    for (case, wanted) in rows {
        let now = SystemTime::now();
        let long_ago = now
            .checked_sub(WELL_PAST_ANY_RUN)
            .expect("an instant this far back exists");
        let far_off = now
            .checked_add(WELL_PAST_ANY_RUN)
            .expect("an instant this far ahead exists");
        let id = state::new_session_id();
        let mut record =
            SessionRecord::started(id.clone(), WORK_GROUP.to_string(), None, long_ago);
        match wanted {
            SESSION_STATE_CREATING => record.resources_due_at = far_off,
            SESSION_STATE_TERMINATING => record.terminate_requested_at = Some(far_off),
            SESSION_STATE_TERMINATED => record.terminate(long_ago),
            _ => {}
        }
        let seeded = record.state_at(SystemTime::now());
        assert_eq!(
            seeded, wanted,
            "case {case:?}: the seeded session must report {wanted:?}, got {seeded:?}"
        );
        let store = state::service_state(&*engine).expect("the Athena store is reachable");
        store.lock().sessions.insert(record);

        let (status, answered) = endpoint_of(&router, &id).await;
        if wanted == SESSION_STATE_IDLE {
            // Past the state gate, and still refused — in the reference sentence rather than
            // in the one that names a state.
            assert_refusal(
                case,
                status,
                &answered,
                ERROR_CODE_UNAUTHORIZED,
                SESSION_NOT_FOUND,
            );
            continue;
        }
        assert_refusal(
            case,
            status,
            &answered,
            ERROR_CODE_INVALID_INPUT,
            &expected_refusal(wanted),
        );
        // The service's own wording is the one asserted above, for every state a row covers.
        assert_eq!(
            session_endpoint_unavailable(wanted),
            expected_refusal(wanted),
            "case {case:?}: the service's own sentence must be the one this row asserts"
        );
    }
}
