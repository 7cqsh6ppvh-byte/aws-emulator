// SPDX-License-Identifier: CC0-1.0

//! What a SPARK SESSION of Athena admits, driven end to end over the same router the emulator
//! boots (`restJson1`: the method and URI the model binds each operation to), so every
//! assertion is about what an SDK client observes.
//!
//! THE RULES UNDER TEST:
//!
//! 1. A session runs ONE calculation at a time: "IDLE - The session is able to accept a
//!    calculation", "BUSY - The session is processing another task and is unable to accept a
//!    calculation", so a submission into a session with work still in flight on it is refused
//!    with `InvalidRequestException` (HTTP 400), naming the state the session is in beside the
//!    state it would have to be in
//!    ([`service_com_amazonaws_athena_amazonathena::state::session_not_accepting_calculations`]),
//!    and creates NOTHING — the session goes on listing only the work it already holds. The
//!    identical submission is accepted once the session is idle again.
//! 2. `StartSession` holds no tags: every session this service starts is a Spark session, so a
//!    start that lists any `Tags` is refused
//!    ([`service_com_amazonaws_athena_amazonathena::state::SESSION_TAGS_NOT_ALLOWED`]) and
//!    starts NO session — the workgroup's session inventory is unchanged by the refused call.
//! 3. A repeated `ClientRequestToken` answers with the session that token already started:
//!    "If another StartSessionRequest is received, the same response is returned and another
//!    session is not created." The `Description` does not discriminate — it annotates the
//!    session rather than naming anything the session RUNS — so a retry that only re-words it
//!    is answered with the first session, which keeps the description its own start persisted;
//!    a parameter of what the session runs is what makes the repeat describe another session.
//!
//! Each rule is asserted over a TABLE: the rows differ along what the refused second
//! submission carries, which tags a start lists, and which member a repeat under one token
//! changed.
//!
//! Nothing here waits on the wall clock: every transition the clock owes is waited on by
//! POLLING the service for the state itself, under a deadline far above the span it is due
//! after.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use serde_json::{json, Value};
use service_com_amazonaws_athena_amazonathena::state::{
    self, CalculationRecord, CALCULATION_STATE_RUNNING, ERROR_CODE_INVALID_INPUT,
    PYSPARK_ENGINE_VERSION, SESSION_STATE_BUSY, SESSION_STATE_IDLE, SESSION_TAGS_NOT_ALLOWED,
};
use service_com_amazonaws_athena_amazonathena::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{assert_refusal, call, request_token};

/// The Spark enabled workgroup every session below runs in.
const WORK_GROUP: &str = "spark-session-admission";

/// The execution role that workgroup accesses user resources through, inside the modelled
/// `RoleArn` pattern.
const EXECUTION_ROLE: &str = "arn:aws:iam::000000000000:role/AthenaSparkExecution";

/// Where that workgroup writes its results, which is the working directory its sessions run
/// under.
const OUTPUT_LOCATION: &str = "s3://athena-results/session-admission/";

/// How long a wait for a transition the clock owes keeps looking, and how long it waits
/// between looks. The deadline is far above every span this emulator owes, so the CONDITION is
/// what is waited on rather than the host's own speed.
const POLL_INTERVAL: Duration = Duration::from_millis(50);
/// See [`POLL_INTERVAL`].
const POLL_LOOKS: u32 = 1_200;

/// Athena mounted on its own engine, with the bucket its sessions write under held. The
/// engine comes back as well, for the one calculation a row seeds.
fn engine_and_router() -> (Arc<engine::InMemoryEngine>, MultiServiceRouter) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    crate::results_bucket::hold_results_bucket(&engine, OUTPUT_LOCATION);
    router.register_service(EmulatedService::new(Arc::clone(&engine)));
    (engine, router)
}

/// A router over a fresh engine, for a test that seeds nothing.
fn router() -> MultiServiceRouter {
    engine_and_router().1
}

/// A span long enough that a record seeded with it is nowhere near due for as long as any
/// test run takes.
const WELL_PAST_ANY_RUN: Duration = Duration::from_secs(3_600);

/// Seed one calculation of `session_id` whose completion is nowhere near due, so the session
/// it occupies is BUSY for as long as the rows below take — however loaded the host is — and
/// hand back its `CalculationExecutionId`.
///
/// Seeded through this service's own [`CalculationRecord`] so the work in flight does not
/// depend on how fast this host runs; every call under test is made over the wire.
fn given_calculation_in_flight(engine: &engine::InMemoryEngine, session_id: &str) -> String {
    let now = SystemTime::now();
    let mut record = CalculationRecord::submitted(
        state::new_calculation_execution_id(),
        session_id.to_string(),
        WORK_GROUP.to_string(),
        "print('in flight')".to_string(),
        now,
    );
    record.submitted_at = now
        .checked_sub(WELL_PAST_ANY_RUN)
        .expect("an instant this far back exists");
    record.completion_due_at = now
        .checked_add(WELL_PAST_ANY_RUN)
        .expect("an instant this far ahead exists");
    let seeded = record.state_at(SystemTime::now());
    assert_eq!(
        seeded, CALCULATION_STATE_RUNNING,
        "a seeded calculation must be work in flight, got {seeded:?}"
    );
    let id = record.id.clone();
    let store = state::service_state(engine).expect("this service's state");
    store.lock().calculations.insert(record, None);
    id
}

/// Create the Spark enabled workgroup the sessions below run in, carrying a tag of its own —
/// which is the only way a session comes to carry one.
async fn given_spark_work_group(router: &MultiServiceRouter) {
    let (status, created) = call(
        router,
        "CreateWorkGroup",
        &json!({
            "Name": WORK_GROUP,
            "Configuration": {
                "EngineVersion": { "SelectedEngineVersion": PYSPARK_ENGINE_VERSION },
                "ExecutionRole": EXECUTION_ROLE,
                "ResultConfiguration": { "OutputLocation": OUTPUT_LOCATION },
            },
            "Tags": [{ "Key": "team", "Value": "analytics" }],
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "the Spark workgroup {WORK_GROUP} must be created, got {status} with {created:?}"
    );
}

/// The engine configuration a start that is not about the configuration itself carries.
fn some_engine_configuration() -> Value {
    json!({ "CoordinatorDpuSize": 1, "MaxConcurrentDpus": 4, "DefaultExecutorDpuSize": 1 })
}

/// One `StartSession` call carrying `extra` beside the workgroup and the engine configuration.
async fn start_session(router: &MultiServiceRouter, extra: &Value) -> (u16, Value) {
    let mut body = json!({
        "WorkGroup": WORK_GROUP,
        "EngineConfiguration": some_engine_configuration(),
    });
    if let (Some(body), Some(extra)) = (body.as_object_mut(), extra.as_object()) {
        for (member, value) in extra {
            body.insert(member.clone(), value.clone());
        }
    }
    call(router, "StartSession", &body).await
}

/// Start one session that must be accepted and hand back its `SessionId`.
async fn given_session(router: &MultiServiceRouter, case: &str, extra: &Value) -> String {
    let (status, started) = start_session(router, extra).await;
    assert_eq!(
        status, 200,
        "case {case:?}: StartSession must be accepted, got {status} with {started:?}"
    );
    started["SessionId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: a start must answer with a SessionId, got {started:?}"))
        .to_string()
}

/// The state `GetSessionStatus` reports for `session_id`.
async fn session_state(router: &MultiServiceRouter, session_id: &str) -> String {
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

/// Wait until `session_id` reports `wanted`, by POLLING the service for the state.
async fn until_state(router: &MultiServiceRouter, session_id: &str, wanted: &str) {
    for _ in 0..POLL_LOOKS {
        if session_state(router, session_id).await == wanted {
            return;
        }
        ::tokio::time::sleep(POLL_INTERVAL).await;
    }
    panic!("the session {session_id} never reported {wanted}");
}

/// Submit one calculation into `session_id` and hand back `(status, body)`.
async fn submit(router: &MultiServiceRouter, session_id: &str, extra: &Value) -> (u16, Value) {
    let mut body = json!({ "SessionId": session_id });
    if let (Some(body), Some(extra)) = (body.as_object_mut(), extra.as_object()) {
        for (member, value) in extra {
            body.insert(member.clone(), value.clone());
        }
    }
    call(router, "StartCalculationExecution", &body).await
}

/// The calculation ids `ListCalculationExecutions` reports for `session_id`.
async fn listed_calculations(router: &MultiServiceRouter, session_id: &str) -> Vec<String> {
    let (status, listed) = call(
        router,
        "ListCalculationExecutions",
        &json!({ "SessionId": session_id, "MaxResults": 50 }),
    )
    .await;
    assert_eq!(
        status, 200,
        "ListCalculationExecutions({session_id}) must answer 200, got {status} with {listed:?}"
    );
    listed["Calculations"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|entry| entry["CalculationExecutionId"].as_str().map(str::to_string))
        .collect()
}

/// The session ids `ListSessions` reports for the workgroup.
async fn listed_sessions(router: &MultiServiceRouter) -> Vec<String> {
    let (status, listed) = call(
        router,
        "ListSessions",
        &json!({ "WorkGroup": WORK_GROUP, "MaxResults": 50 }),
    )
    .await;
    assert_eq!(
        status, 200,
        "ListSessions({WORK_GROUP}) must answer 200, got {status} with {listed:?}"
    );
    listed["Sessions"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|entry| entry["SessionId"].as_str().map(str::to_string))
        .collect()
}

/// RULE 1: a session processing a calculation accepts no second one, creates nothing by
/// refusing, and takes the identical submission once it is idle again.
#[tokio::test]
async fn a_session_processing_a_calculation_accepts_no_second_one() {
    let (engine, router) = engine_and_router();
    given_spark_work_group(&router).await;
    let session = given_session(&router, "the session work is submitted into", &json!({})).await;
    // A start hands back a session that is still acquiring its resources; it accepts work from
    // the instant it is idle, waited on by POLLING for that state.
    until_state(&router, &session, SESSION_STATE_IDLE).await;

    // The work in flight is SEEDED as nowhere near finished, so the rows below address a BUSY
    // session for as long as they take rather than racing the span a completion is due after.
    let in_flight = given_calculation_in_flight(&engine, &session);
    // The work in flight is what occupies the session, which is the state every read reports.
    assert_eq!(
        session_state(&router, &session).await,
        SESSION_STATE_BUSY,
        "a session processing a calculation must report {SESSION_STATE_BUSY:?}"
    );

    // The rows differ along what the SECOND submission carries: each one is refused the same
    // way, because what refuses it is the state of the session rather than anything it asked
    // for.
    let rows: Vec<(&str, Value)> = vec![
        ("another code block", json!({ "CodeBlock": "print('second')" })),
        (
            "the same code block again",
            json!({ "CodeBlock": "print('first')" }),
        ),
        (
            "a code block carried by the deprecated configuration",
            json!({ "CalculationConfiguration": { "CodeBlock": "print('third')" } }),
        ),
        (
            "a submission carrying a description",
            json!({ "CodeBlock": "1", "Description": "the second cell" }),
        ),
        (
            "a submission carrying an idempotency token of its own",
            json!({ "CodeBlock": "1", "ClientRequestToken": request_token("busy-session") }),
        ),
        (
            "an empty code block, which the model admits",
            json!({ "CodeBlock": "" }),
        ),
    ];
    for (case, extra) in &rows {
        let (status, refused) = submit(&router, &session, extra).await;
        assert_refusal(
            case,
            status,
            &refused,
            ERROR_CODE_INVALID_INPUT,
            &state::session_not_accepting_calculations(SESSION_STATE_BUSY),
        );
        // Nothing was created by the refusal: the session goes on listing only the work it
        // already holds.
        assert_eq!(
            listed_calculations(&router, &session).await,
            vec![in_flight.clone()],
            "case {case:?}: a refused submission must create nothing"
        );
    }

    // Once the work in flight is over the session is idle again, and the submission the rows
    // above were refused is accepted — so the refusal was about the state and not about the
    // request. The seeded work is stopped to end it, which is what a caller does to free a
    // session: the cancellation is a transition the clock owes, waited on by polling.
    let (status, stopped) = call(
        &router,
        "StopCalculationExecution",
        &json!({ "CalculationExecutionId": in_flight }),
    )
    .await;
    assert_eq!(
        status, 200,
        "the work in flight must take the cancellation, got {status} with {stopped:?}"
    );
    until_state(&router, &session, SESSION_STATE_IDLE).await;
    let (status, admitted) = submit(
        &router,
        &session,
        &json!({ "CodeBlock": "print('second')" }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"the same submission once the session is idle\": it must be accepted, got \
         {status} with {admitted:?}"
    );
    let second = admitted["CalculationExecutionId"]
        .as_str()
        .unwrap_or_else(|| panic!("a submission must answer with an id, got {admitted:?}"))
        .to_string();
    let mut listed = listed_calculations(&router, &session).await;
    listed.sort();
    let mut expected = vec![in_flight, second];
    expected.sort();
    assert_eq!(
        listed, expected,
        "case \"the same submission once the session is idle\": the session must hold both \
         calculations"
    );
}

/// RULE 2: a start that lists tags is refused and starts no session.
#[tokio::test]
async fn a_start_listing_tags_starts_no_session() {
    let router = router();
    given_spark_work_group(&router).await;

    // The rows differ along the tag list the start carried: one tag, several, a key with an
    // empty value (which a tag list admits), and a list sent beside the request to copy the
    // workgroup's own tags.
    let rows: Vec<(&str, Value)> = vec![
        (
            "one tag",
            json!({ "Tags": [{ "Key": "owner", "Value": "analytics" }] }),
        ),
        (
            "several tags",
            json!({ "Tags": [
                { "Key": "owner", "Value": "analytics" },
                { "Key": "env", "Value": "dev" },
            ] }),
        ),
        (
            "a tag whose value is empty",
            json!({ "Tags": [{ "Key": "purpose", "Value": "" }] }),
        ),
        (
            "a tag list beside the request to copy the workgroup's tags",
            json!({
                "CopyWorkGroupTags": true,
                "Tags": [{ "Key": "owner", "Value": "analytics" }],
            }),
        ),
        (
            "a tag list beside an idempotency token",
            json!({
                "ClientRequestToken": request_token("tagged-session"),
                "Tags": [{ "Key": "owner", "Value": "analytics" }],
            }),
        ),
    ];
    for (case, extra) in &rows {
        let before = listed_sessions(&router).await;
        let (status, refused) = start_session(&router, extra).await;
        assert_refusal(
            case,
            status,
            &refused,
            ERROR_CODE_INVALID_INPUT,
            SESSION_TAGS_NOT_ALLOWED,
        );
        assert_eq!(
            listed_sessions(&router).await,
            before,
            "case {case:?}: a refused start must start no session"
        );
    }

    // The contrast: a start that lists NO tag is accepted — including one asking for the
    // workgroup's own tags to be copied onto the session, which is how a session comes to
    // carry a tag at all.
    let accepted: Vec<(&str, Value)> = vec![
        ("no tags at all", json!({})),
        ("an empty tag list", json!({ "Tags": [] })),
        (
            "asking for the workgroup's tags to be copied",
            json!({ "CopyWorkGroupTags": true }),
        ),
    ];
    for (case, extra) in &accepted {
        let before = listed_sessions(&router).await;
        let session = given_session(&router, case, extra).await;
        let after = listed_sessions(&router).await;
        assert!(
            after.contains(&session) && after.len() == before.len() + 1,
            "case {case:?}: the started session must be the one the workgroup gained, got \
             {after:?} after {before:?}"
        );
    }
}

/// RULE 3: a repeated token answers with the session it already started, whatever the repeat
/// says ABOUT that session, and a changed parameter of what it RUNS is refused.
#[tokio::test]
async fn a_repeated_token_replays_the_session_whatever_it_is_described_as() {
    let router = router();
    given_spark_work_group(&router).await;

    let token = request_token("replayed-session");
    let first = given_session(
        &router,
        "the start that created the session",
        &json!({ "ClientRequestToken": token, "Description": "first request" }),
    )
    .await;
    let held = listed_sessions(&router).await;

    // The rows differ along what the repeat says about the session: the same description, a
    // changed one, none at all, and one at the modelled maximum length — none of which names
    // anything the session runs under.
    let longest = "d".repeat(MAX_DESCRIPTION_LENGTH);
    let rows: Vec<(&str, Value)> = vec![
        (
            "a byte-identical repeat",
            json!({ "ClientRequestToken": token, "Description": "first request" }),
        ),
        (
            "a repeat whose description changed",
            json!({ "ClientRequestToken": token, "Description": "changed request" }),
        ),
        (
            "a repeat carrying no description",
            json!({ "ClientRequestToken": token }),
        ),
        (
            "a repeat describing the session at the modelled maximum length",
            json!({ "ClientRequestToken": token, "Description": longest }),
        ),
    ];
    for (case, extra) in &rows {
        let (status, replayed) = start_session(&router, extra).await;
        assert_eq!(
            (status, replayed["SessionId"].as_str()),
            (200, Some(first.as_str())),
            "case {case:?}: the repeat must answer with the session the token started, got \
             {status} with {replayed:?}"
        );
        assert_eq!(
            listed_sessions(&router).await,
            held,
            "case {case:?}: a repeat must start no second session"
        );
        // And the session keeps the description the start that CREATED it persisted.
        let (status, read) = call(&router, "GetSession", &json!({ "SessionId": first })).await;
        assert_eq!(
            (status, read["Description"].as_str()),
            (200, Some("first request")),
            "case {case:?}: the session must keep its own description, got {status} with \
             {read:?}"
        );
    }

    // A parameter of what the session RUNS is another session under a token that is not free.
    let changed: Vec<(&str, Value)> = vec![
        (
            "another idle timeout",
            json!({
                "ClientRequestToken": token,
                "Description": "first request",
                "SessionIdleTimeoutInMinutes": 30,
            }),
        ),
        (
            "another execution role",
            json!({
                "ClientRequestToken": token,
                "Description": "first request",
                "ExecutionRole": "arn:aws:iam::000000000000:role/AthenaSparkOther",
            }),
        ),
    ];
    for (case, extra) in &changed {
        let (status, refused) = start_session(&router, extra).await;
        assert_refusal(
            case,
            status,
            &refused,
            ERROR_CODE_INVALID_INPUT,
            state::IDEMPOTENT_PARAMETERS_DO_NOT_MATCH,
        );
    }

    // And a token this account has not used starts a session of its own, so the replays above
    // are about the token.
    let second = given_session(
        &router,
        "another token",
        &json!({ "ClientRequestToken": request_token("another-session"), "Description": "first request" }),
    )
    .await;
    assert_ne!(
        second, first,
        "case \"another token\": a free token must start a session of its own"
    );
}

/// The longest `Description` a start may carry: the modelled `DescriptionString` length
/// (1..1024), from `smithy_query(query="operation",operation="StartSession")`.
const MAX_DESCRIPTION_LENGTH: usize = 1_024;
