// SPDX-License-Identifier: CC0-1.0

//! The two addresses a client of a Spark session is handed — the CONNECTION endpoint
//! `GetSessionEndpoint` grants and the user interface `GetResourceDashboard` resolves — driven
//! over the whole LIFE of one session, on the same router the emulator boots (awsJson1_1,
//! `x-amz-target: AmazonAthena.<Operation>`).
//!
//! THE RULES UNDER TEST, each measured against what the service itself reports about the
//! session rather than against any recorded value:
//!
//! 1. `GetSessionEndpoint` grants the connection exactly when the session it names has its
//!    resources UP and runs on an engine line whose sessions serve a connection: while the
//!    state a status read reports is not one whose resources are up the call is refused FOR
//!    THAT STATE, in the sentence Athena words for the class, and once the resources are up it
//!    is either served — an address, a token and the instant that token expires — or, on the
//!    line that serves no connection, refused as a request this service will not act on. So a
//!    client is never told its credentials are wrong about a session that is merely still
//!    starting, and never told to keep waiting for a grant that will never come.
//! 2. The `SessionId` a start mints is written in the form the character constraint this
//!    service publishes for a dashboard read's `ResourceARN` admits as a session segment, on
//!    the line whose session ARNs resolve — so the ARN a client ASSEMBLES from the id the
//!    service just handed it and the workgroup it named is read, and the interface of that
//!    session is served for the whole time the session's record lives: the live one while its
//!    resources are running, the persistent one once they are gone.
//!
//! The rows differ along what the rules generalise over: which engine line the session's
//! workgroup selected (both Spark offers the service publishes), which state of its own
//! lifecycle the session is in when the call is made — every state the poll walks through, and
//! then the terminal one a shutdown reaches — how many times each call is made, and whether the
//! session id an ARN carries is one this service minted.
//!
//! Nothing here waits for a fixed span and nothing is seeded into the store: a transition the
//! clock owes is waited on by POLLING the service for the state itself, under a deadline far
//! above the span it is due after, and every pairing of a state with an answer is asserted only
//! where two reads around the call agree on the state — so no assertion of this suite depends on
//! how fast the host runs. The crate's `tests/all/session_connection_endpoint.rs` and
//! `tests/all/session_id_form_by_engine_line.rs` measure the same two rules one condition at a
//! time; this suite measures them over one session's life.

use std::time::{Duration, SystemTime};

use serde_json::{json, Value};
use service_com_amazonaws_athena_amazonathena::state::{
    session_endpoint_unavailable, APACHE_SPARK_ENGINE_VERSION, ERROR_CODE_INVALID_INPUT,
    ERROR_CODE_UNAUTHORIZED, LIVE_UI_PATH, PERSISTENCE_UI_PATH, PYSPARK_ENGINE_VERSION,
    RESOURCE_ARN_NOT_FOUND, SESSION_ID_PREFIX, SESSION_NOT_FOUND, SESSION_STATE_IDLE,
    SESSION_STATE_TERMINATED,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{assert_refusal, call, engine_and_router};

/// The Region every request of this suite is signed for, which is the Region the harness's
/// SigV4 credential scope names.
const REGION: &str = "us-east-1";

/// How long one look of a poll waits before looking again, and how many looks a poll makes.
/// The deadline the two make together is far above the span any transition of a session is due
/// after, so what is waited on is the CONDITION rather than a span of the host's own speed.
const POLL_INTERVAL: Duration = Duration::from_millis(50);
/// See [`POLL_INTERVAL`].
const POLL_LOOKS: u32 = 1_200;

/// Create the Spark enabled workgroup `name` on the engine version `engine_version`: the
/// execution role and result configuration a workgroup that starts sessions carries.
async fn given_spark_work_group(router: &MultiServiceRouter, name: &str, engine_version: &str) {
    let (status, created) = call(
        router,
        "CreateWorkGroup",
        &json!({
            "Name": name,
            "Configuration": {
                "EngineVersion": { "SelectedEngineVersion": engine_version },
                "ExecutionRole": "arn:aws:iam::000000000000:role/AthenaSparkExecution",
                "ResultConfiguration": { "OutputLocation": "s3://athena-spark/lifecycle/" }
            }
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "the workgroup {name} on {engine_version:?} must be created, got {status} with {created:?}"
    );
}

/// Start one session in `work_group` and hand back the `SessionId` the service minted for it.
async fn given_session(router: &MultiServiceRouter, work_group: &str) -> String {
    let (status, started) = call(
        router,
        "StartSession",
        &json!({
            "WorkGroup": work_group,
            "EngineConfiguration": { "MaxConcurrentDpus": 2 },
            "SessionIdleTimeoutInMinutes": 60
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "StartSession in {work_group} must be accepted, got {status} with {started:?}"
    );
    started["SessionId"]
        .as_str()
        .unwrap_or_else(|| panic!("StartSession must answer with a SessionId, got {started:?}"))
        .to_string()
}

/// The `SessionState` a status read reports for `session_id` right now.
async fn state_of(router: &MultiServiceRouter, session_id: &str) -> String {
    let (status, read) = call(
        router,
        "GetSessionStatus",
        &json!({ "SessionId": session_id }),
    )
    .await;
    assert_eq!(
        status, 200,
        "GetSessionStatus({session_id}) must answer 200, got {status} with {read:?}"
    );
    read["Status"]["State"]
        .as_str()
        .unwrap_or_else(|| panic!("a status read must report a State, got {read:?}"))
        .to_string()
}

/// Poll `session_id` until a status read reports `wanted`.
async fn await_state(router: &MultiServiceRouter, session_id: &str, wanted: &str) {
    for _ in 0..POLL_LOOKS {
        if state_of(router, session_id).await == wanted {
            return;
        }
        ::tokio::time::sleep(POLL_INTERVAL).await;
    }
    panic!("the session {session_id} never reported {wanted}");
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

/// `at` as the epoch seconds a modelled timestamp member carries on this wire.
fn epoch_seconds(at: SystemTime) -> f64 {
    at.duration_since(SystemTime::UNIX_EPOCH)
        .expect("an instant after the epoch")
        .as_secs_f64()
}

/// Assert the whole grant one served call answers with: the address, the token and the instant
/// that token expires, which are the three members the model makes required.
fn assert_granted(case: &str, granted: &Value, session_id: &str, asked_at: SystemTime) {
    let endpoint_url = granted["EndpointUrl"].as_str().unwrap_or_default();
    assert!(
        !endpoint_url.is_empty(),
        "case {case:?}: expected an address to connect to, got {granted:?}"
    );
    assert!(
        endpoint_url.contains(session_id),
        "case {case:?}: expected the address to name the session {session_id:?}, got \
         {endpoint_url:?}"
    );
    let auth_token = granted["AuthToken"].as_str().unwrap_or_default();
    assert!(
        !auth_token.is_empty(),
        "case {case:?}: expected a token beside the address, got {granted:?}"
    );
    let expires_at = granted["AuthTokenExpirationTime"].as_f64();
    assert!(
        expires_at.is_some_and(|expires_at| expires_at > epoch_seconds(asked_at)),
        "case {case:?}: expected the instant the token expires to be in the future, got \
         {expires_at:?}"
    );
}

/// RULE 1: the connection grant follows the state the service reports for the session and the
/// engine line the session runs on — refused for its STATE while its resources are not up, and
/// then served, or refused as a request this service will not act on, according to the line.
///
/// The rows are both Spark offers the service publishes, and within each row every state the
/// session's own poll walks through: the answer is paired with the state only where the reads
/// around the call agree on it, so the pairing is asserted rather than the host's speed.
#[tokio::test]
async fn the_connection_grant_follows_the_reported_state_and_the_engine_line() {
    let (_engine, router) = engine_and_router();

    // (case, the workgroup, the engine version it selected, whether that line serves a
    // connection once the session's resources are up)
    let rows = [
        (
            "the Apache Spark line",
            "grant-lifecycle-apache",
            APACHE_SPARK_ENGINE_VERSION,
            true,
        ),
        (
            "the line Athena runs its notebooks on",
            "grant-lifecycle-pyspark",
            PYSPARK_ENGINE_VERSION,
            false,
        ),
    ];

    for (case, work_group, engine_version, grants_when_up) in rows {
        given_spark_work_group(&router, work_group, engine_version).await;
        let session_id = given_session(&router, work_group).await;

        let mut looks = 0_u32;
        loop {
            looks += 1;
            assert!(
                looks <= POLL_LOOKS,
                "case {case:?}: the session {session_id} never reported {SESSION_STATE_IDLE}"
            );
            let before = state_of(&router, &session_id).await;
            let asked_at = SystemTime::now();
            let (status, answered) = endpoint_of(&router, &session_id).await;
            let after = state_of(&router, &session_id).await;
            if before != after {
                // The clock moved the session on across the call, so this look pairs the answer
                // with no single state: look again rather than assert about either.
                continue;
            }
            if before != SESSION_STATE_IDLE {
                // Not up yet: the refusal names the state the session is in, as the service's
                // own sentence for the class words it.
                assert_refusal(
                    &format!("{case}, a session reporting {before}"),
                    status,
                    &answered,
                    ERROR_CODE_INVALID_INPUT,
                    &session_endpoint_unavailable(&before),
                );
                ::tokio::time::sleep(POLL_INTERVAL).await;
                continue;
            }
            if grants_when_up {
                let case = format!("{case}, a session reporting {before}");
                assert_eq!(
                    status, 200,
                    "case {case:?}: the connection must be granted, got {status} with {answered:?}"
                );
                assert_granted(&case, &answered, &session_id, asked_at);
                // Asking again is served again, and the address still names this session: a
                // grant is not consumed by being handed out.
                for attempt in 2..=3 {
                    let case = format!("{case}, attempt {attempt}");
                    let asked_at = SystemTime::now();
                    let (status, again) = endpoint_of(&router, &session_id).await;
                    assert_eq!(
                        status, 200,
                        "case {case:?}: the connection must be granted again, got {status} with \
                         {again:?}"
                    );
                    assert_granted(&case, &again, &session_id, asked_at);
                }
            } else {
                let case = format!("{case}, a session reporting {before}");
                assert_refusal(
                    &case,
                    status,
                    &answered,
                    ERROR_CODE_UNAUTHORIZED,
                    SESSION_NOT_FOUND,
                );
            }
            break;
        }

        // Whatever the grant answered, it changed nothing a later caller sees: the session is
        // still up and still reports the line it runs on.
        assert_eq!(
            state_of(&router, &session_id).await,
            SESSION_STATE_IDLE,
            "case {case:?}: the session must still be up after the grant was asked for"
        );
        let (status, read) = call(&router, "GetSession", &json!({ "SessionId": session_id })).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the session must still read back, got {status} with {read:?}"
        );
        assert_eq!(
            read["EngineVersion"].as_str(),
            Some(engine_version),
            "case {case:?}: the session must still report the version it was started on, got \
             {read:?}"
        );
    }
}

/// The ARN a client assembles for one session of `work_group` out of the id the service handed
/// it: the value `GetResourceDashboard` takes.
fn session_arn(work_group: &str, session_id: &str) -> String {
    format!(
        "arn:aws:athena:{REGION}:{}:workgroup/{work_group}/session/{session_id}",
        ::engine::emulator_account_id()
    )
}

/// The dashboard `arn` resolves to, which must be served.
async fn dashboard_of(router: &MultiServiceRouter, case: &str, arn: &str) -> String {
    let (status, answered) = call(
        router,
        "GetResourceDashboard",
        &json!({ "ResourceARN": arn }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the dashboard of {arn:?} must be served, got {status} with {answered:?}"
    );
    let url = answered["Url"].as_str().unwrap_or_default().to_string();
    assert!(
        url.starts_with("https://"),
        "case {case:?}: expected an https address, got {url:?}"
    );
    url
}

/// Assert the dashboard `arn` resolves to addresses the interface `ui_path` of `session_id`.
async fn assert_interface(
    router: &MultiServiceRouter,
    case: &str,
    arn: &str,
    session_id: &str,
    ui_path: &str,
) {
    let url = dashboard_of(router, case, arn).await;
    assert!(
        url.contains(session_id) && url.contains(ui_path),
        "case {case:?}: expected the address of the {ui_path:?} interface of {session_id:?}, got \
         {url:?}"
    );
}

/// RULE 2: the ARN a client assembles from the `SessionId` the service minted resolves, so the
/// interface of that session is served for as long as the session's record lives — the live one
/// while its resources are running, the persistent one once they are gone — while an id of the
/// same form this service minted for nothing resolves to no dashboard at all.
#[tokio::test]
async fn the_dashboard_of_the_minted_session_id_resolves_through_the_sessions_whole_life() {
    const WORK_GROUP: &str = "dashboard-lifecycle-apache";
    let (_engine, router) = engine_and_router();
    given_spark_work_group(&router, WORK_GROUP, APACHE_SPARK_ENGINE_VERSION).await;
    let session_id = given_session(&router, WORK_GROUP).await;
    let arn = session_arn(WORK_GROUP, &session_id);

    // A session whose resources are being acquired and one whose resources are up are both
    // RUNNING, so both are addressed by the live interface: the first row is read straight after
    // the start and the second once the session reports its resources up, and neither depends on
    // which of the two states the first read caught.
    let case = "a session started a moment ago";
    assert_interface(&router, case, &arn, &session_id, LIVE_UI_PATH).await;
    await_state(&router, &session_id, SESSION_STATE_IDLE).await;
    let case = "a session whose resources are up";
    assert_interface(&router, case, &arn, &session_id, LIVE_UI_PATH).await;

    // Once the session has been shut down its resources are gone, and the interface that
    // outlives them is the one addressed — for the same ARN, unchanged.
    let (status, stopped) = call(
        &router,
        "TerminateSession",
        &json!({ "SessionId": session_id }),
    )
    .await;
    assert_eq!(
        status, 200,
        "the session must be shut down, got {status} with {stopped:?}"
    );
    await_state(&router, &session_id, SESSION_STATE_TERMINATED).await;
    let case = "a session whose resources are gone";
    assert_interface(&router, case, &arn, &session_id, PERSISTENCE_UI_PATH).await;

    // The form is a rule about the ids the SERVICE mints, not a widened reading of the ARN: an
    // ARN of the same shape carrying an id this service minted for nothing resolves to no
    // dashboard, and says so rather than quoting a constraint back.
    let unissued = [
        (
            "a body of the minted length",
            format!("{SESSION_ID_PREFIX}{}", "f".repeat(32)),
        ),
        ("a body of digits", format!("{SESSION_ID_PREFIX}90210")),
    ];
    for (case, never_issued) in unissued {
        let (status, refused) = call(
            &router,
            "GetResourceDashboard",
            &json!({ "ResourceARN": session_arn(WORK_GROUP, &never_issued) }),
        )
        .await;
        assert_refusal(
            case,
            status,
            &refused,
            ERROR_CODE_INVALID_INPUT,
            RESOURCE_ARN_NOT_FOUND,
        );
    }
}
