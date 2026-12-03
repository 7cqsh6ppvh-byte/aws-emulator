// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for `GetSessionEndpoint`, driven over the same router the emulator boots
//! (awsJson1_1, `x-amz-target: AmazonAthena.<Operation>`): it "Gets a connection endpoint and
//! authentication token for a given session Id".
//!
//! THE RULE UNDER TEST: a session whose resources are UP has an engine behind it to connect
//! to, so the call is SERVED for it — with the presigned address of the connection endpoint
//! that session serves, an authentication token of the connection grant's own kind naming that
//! session, and the instant that token expires — and it is served on every attempt rather than
//! on some of them, each issue minting a token of its own. The request's own input is judged
//! first, so each other condition keeps its own words: a session id this account holds no
//! session under is refused as a reference this service will not act on, and a session whose
//! resources are not up — one still being started, one shutting down, one whose resources are
//! gone — is refused for the STATE it is in, in the sentence Athena words for that class.
//!
//! The rows differ along what the rule generalises over: how many times the endpoint is asked
//! for, which notebook the session was started in (one, or none at all), which session of
//! several the request names, whether a calculation of that session is running, the shape of an
//! id that names no session, and which state the session is in.
//!
//! Nothing here waits for a fixed span: a test that needs a transition the clock owes POLLS
//! for the state it is waiting on, under a deadline far above the span that transition is due
//! after, and a session that must SIT at a point of its lifecycle is seeded with the instants
//! that put it there.

use std::collections::BTreeMap;
use std::time::{Duration, SystemTime};

use serde_json::{json, Value};
use service_com_amazonaws_athena_amazonathena::state::{
    self, session_endpoint_unavailable, SessionRecord, CALCULATION_STATE_RUNNING,
    ERROR_CODE_INVALID_INPUT, ERROR_CODE_UNAUTHORIZED, NOTEBOOK_ID_CONFIG, PYSPARK_ENGINE_VERSION,
    AUTH_TOKEN_QUERY_FIELD, SESSION_CONNECTION_GRANT_VALIDITY, SESSION_CONNECTION_PATH,
    SESSION_NOT_FOUND, SESSION_STATE_CREATING, SESSION_STATE_IDLE, SESSION_STATE_TERMINATED,
    SESSION_STATE_TERMINATING,
};
use smithy_server_runtime::{MultiServiceRouter, UNSERVED_URL_BASE};

use crate::harness::{assert_refusal, call, engine_and_router, fetch};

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

/// RULE: the address the grant hands out is SERVED by this emulator — it answers the session
/// the connection is for, read out of the same store the API reports from — while an address
/// carrying a token this store minted for no connection to that session is not served, and
/// neither is the address of a session whose resources have gone.
#[tokio::test]
async fn the_address_the_grant_hands_out_serves_that_sessions_connection() {
    let (_engine, router) = engine_and_router();
    given_spark_work_group(&router).await;
    let notebook_id = given_notebook(&router, "connect.ipynb").await;

    // The rows differ along which notebook the session was started in: the connection is the
    // session's own either way.
    let rows: Vec<(&str, Option<String>)> = vec![
        ("a session started in a notebook", Some(notebook_id)),
        ("a session bound to no notebook", None),
    ];

    for (case, notebook) in &rows {
        let session_id = given_session(&router, notebook.as_deref()).await;
        settled_in(&router, &session_id, SESSION_STATE_IDLE).await;
        let (status, served) = endpoint_of(&router, &session_id).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the connection must be served, got {status} with {served:?}"
        );
        let endpoint_url = served["EndpointUrl"]
            .as_str()
            .unwrap_or_default()
            .to_string();

        // Followed as handed out, the address answers THIS session, in the state the API
        // reports it in.
        let opened = fetch(&router, &endpoint_url).await;
        let body = String::from_utf8_lossy(&opened.body).to_string();
        assert_eq!(
            opened.status, 200,
            "case {case:?}: the address handed out must be served, got {} with {body}",
            opened.status
        );
        assert_eq!(
            opened.content_type.as_deref(),
            Some("application/json"),
            "case {case:?}: the connection is a JSON document, got {:?}",
            opened.content_type
        );
        let connection: Value = ::serde_json::from_slice(&opened.body).unwrap_or_else(|error| {
            panic!("case {case:?}: expected a JSON connection, got {error} in {body}")
        });
        let (status, read) = call(&router, "GetSession", &json!({ "SessionId": session_id })).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the session must read back, got {status} with {read:?}"
        );
        assert_eq!(
            (
                connection["sessionId"].as_str(),
                connection["state"].as_str(),
                connection["workGroup"].as_str(),
            ),
            (
                Some(session_id.as_str()),
                read["Status"]["State"].as_str(),
                read["WorkGroup"].as_str(),
            ),
            "case {case:?}: the connection must report the session the API reports, got \
             {connection:?} beside {read:?}"
        );

        // An address carrying a token this store minted for no connection to that session is
        // not served, and says nothing about the session either.
        let altered = with_altered_token(&endpoint_url);
        let refused = fetch(&router, &altered).await;
        let refused_body = String::from_utf8_lossy(&refused.body).to_string();
        assert!(
            refused.status != 200 && !refused_body.contains(session_id.as_str()),
            "case {case:?}: an altered grant must not be served, got {} with {refused_body}",
            refused.status
        );

        // Once the session's resources are gone there is nothing to connect to, so the address
        // it was handed stops serving one — waited on by POLLING for the state.
        let (status, terminated) = call(
            &router,
            "TerminateSession",
            &json!({ "SessionId": session_id }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the terminate must be accepted, got {status} with {terminated:?}"
        );
        settled_in(&router, &session_id, SESSION_STATE_TERMINATED).await;
        let gone = fetch(&router, &endpoint_url).await;
        let gone_body = String::from_utf8_lossy(&gone.body).to_string();
        assert!(
            gone.status != 200 && !gone_body.contains(session_id.as_str()),
            "case {case:?}: the address of a session whose resources are gone must serve no \
             connection, got {} with {gone_body}",
            gone.status
        );
    }
}

/// The same address with the authentication token it carries ALTERED: one character of the
/// token's own value changed, which leaves a value of a token's shape that this store minted
/// for nothing.
fn with_altered_token(url: &str) -> String {
    let field = format!("{AUTH_TOKEN_QUERY_FIELD}=");
    let (head, rest) = url
        .split_once(&field)
        .unwrap_or_else(|| panic!("the address carries its authentication token, got {url}"));
    let (token, tail) = match rest.split_once('&') {
        Some((token, tail)) => (token, format!("&{tail}")),
        None => (rest, String::new()),
    };
    let altered: String = token
        .chars()
        .enumerate()
        .map(|(at, ch)| {
            if at == 0 && ch == 'a' {
                'b'
            } else if at == 0 {
                'a'
            } else {
                ch
            }
        })
        .collect();
    format!("{head}{field}{altered}{tail}")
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

/// RULE: a session whose resources are UP is SERVED the connection — on every attempt, each
/// issue minting a token of its own — and the grant is the address of that session's
/// connection endpoint, presigned against this emulator, beside a token of the connection
/// grant's own kind naming that session and the instant it expires.
#[tokio::test]
async fn a_running_session_is_served_the_connection_on_every_attempt() {
    let (engine, router) = engine_and_router();
    given_spark_work_group(&router).await;
    let notebook_id = given_notebook(&router, "endpoint.ipynb").await;

    // The rows differ along which notebook the session was started in and whether a
    // calculation of it is running: a session whose resources are up serves a connection
    // either way, so neither changes the answer.
    let cases: Vec<(&str, Option<String>, bool)> = vec![
        ("a session started in a notebook", Some(notebook_id), false),
        ("a session bound to no notebook", None, false),
        ("a session with a calculation running", None, true),
    ];

    let store = state::service_state(&*engine).expect("the Athena store is reachable");
    for (case, notebook, running) in &cases {
        let session_id = given_session(&router, notebook.as_deref()).await;
        // Waited on by POLLING for the state rather than by sleeping out the span it is due
        // after.
        settled_in(&router, &session_id, SESSION_STATE_IDLE).await;
        if *running {
            given_running_calculation(&router, &session_id).await;
        }

        // Three attempts for the same session: each is served, and each hands out a grant of
        // its own, which is what a client refreshing an expiring token asks for.
        let mut tokens: Vec<String> = Vec::new();
        for attempt in 1..=3 {
            let case = format!("{case}, attempt {attempt}");
            let asked_at = SystemTime::now();
            let (status, served) = endpoint_of(&router, &session_id).await;
            assert_eq!(
                status, 200,
                "case {case:?}: a session whose resources are up must be served the connection, \
                 got {status} with {served:?}"
            );

            // The address: this session's connection endpoint, presigned against this
            // emulator so a caller that follows it reaches the emulator that answered.
            let endpoint_url = served["EndpointUrl"].as_str().unwrap_or_default();
            assert_presigned_against_this_emulator(&case, endpoint_url);
            let opened = endpoint_url.split('?').next().unwrap_or(endpoint_url);
            assert!(
                opened.contains(&session_id) && opened.ends_with(&format!("/{SESSION_CONNECTION_PATH}/")),
                "case {case:?}: expected the connection endpoint of the session {session_id}, \
                 got {endpoint_url}"
            );

            // The token: of the connection grant's own kind, naming the session it was issued
            // for, and of no other grant's kind.
            let auth_token = served["AuthToken"].as_str().unwrap_or_default().to_string();
            let named = store.lock().session_connection_auth_token_session(&auth_token);
            assert_eq!(
                named.as_deref(),
                Some(session_id.as_str()),
                "case {case:?}: the token must name the session it was issued for, got \
                 {served:?}"
            );
            assert_eq!(
                store.lock().notebook_auth_token_session(&auth_token),
                None,
                "case {case:?}: a connection token must not resolve as a notebook address's \
                 authenticator, got {served:?}"
            );
            assert!(
                !tokens.contains(&auth_token),
                "case {case:?}: each issue must mint its own token, got {auth_token:?} again"
            );
            tokens.push(auth_token);

            // The expiry: the instant this issue stops working, which is ahead of the call and
            // no further off than the validity this service gives the grant (plus a second's
            // room, the resolution the timestamp is reported at).
            let expires_at = served["AuthTokenExpirationTime"].as_f64().unwrap_or_default();
            let asked_at_epoch = epoch_seconds(asked_at);
            let furthest =
                asked_at_epoch + SESSION_CONNECTION_GRANT_VALIDITY.as_secs() as f64 + 1.0;
            assert!(
                expires_at > asked_at_epoch && expires_at <= furthest,
                "case {case:?}: the token must expire after the call ({asked_at_epoch}) and no \
                 later than {furthest}, got {expires_at}"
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

/// `at` as the epoch seconds a modelled timestamp is carried as on this wire.
fn epoch_seconds(at: SystemTime) -> f64 {
    at.duration_since(SystemTime::UNIX_EPOCH)
        .expect("the host clock is at or after the epoch")
        .as_secs_f64()
}

/// The query fields a URL carries, `name` to `value`, each as the URL spells it.
fn query_fields(case: &str, url: &str) -> BTreeMap<String, String> {
    let query = url
        .split_once('?')
        .unwrap_or_else(|| {
            panic!("case {case:?}: expected a presigned URL carrying a query, got {url}")
        })
        .1;
    query
        .split('&')
        .map(|field| {
            let (name, value) = field.split_once('=').unwrap_or_else(|| {
                panic!("case {case:?}: expected name=value query fields, got {query:?} in {url}")
            });
            (name.to_string(), value.to_string())
        })
        .collect()
}

/// The fields a SigV4 query-signed URL carries: what makes it verifiable, and what bounds how
/// long it verifies for.
const SIGNATURE_FIELDS: [&str; 5] = [
    "X-Amz-Algorithm",
    "X-Amz-Credential",
    "X-Amz-Date",
    "X-Amz-SignedHeaders",
    "X-Amz-Signature",
];

/// THE RULE's presigning half, asserted on one address: an address this emulator hands a
/// caller to open later leads BACK to this emulator rather than to the vendor's own domain, is
/// signed for this service, and declares the bounded validity this service gives the grant, so
/// it stops working instead of opening a connection for ever.
fn assert_presigned_against_this_emulator(case: &str, url: &str) {
    assert!(
        url.starts_with(UNSERVED_URL_BASE),
        "case {case:?}: a presigned address leads back to this emulator ({UNSERVED_URL_BASE}), \
         got {url}"
    );
    let fields = query_fields(case, url);
    for field in SIGNATURE_FIELDS {
        assert!(
            fields.get(field).is_some_and(|value| !value.is_empty()),
            "case {case:?}: a presigned address carries {field}, got {url}"
        );
    }
    assert!(
        fields
            .get("X-Amz-Credential")
            .is_some_and(|scope| scope.contains("athena")),
        "case {case:?}: the address is signed for this service, got {url}"
    );
    let expires = fields
        .get("X-Amz-Expires")
        .unwrap_or_else(|| panic!("case {case:?}: a presigned address carries X-Amz-Expires, got {url}"))
        .parse::<u64>()
        .unwrap_or_else(|error| {
            panic!("case {case:?}: X-Amz-Expires counts seconds, got {error} in {url}")
        });
    assert_eq!(
        expires,
        SESSION_CONNECTION_GRANT_VALIDITY.as_secs(),
        "case {case:?}: the address declares the validity this service gives a connection \
         grant, got {url}"
    );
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
/// and a session that IS up is served the connection instead.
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
        let id = state::new_session_id(None);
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
            // Past the state gate: the connection is served, with the grant's own two parts.
            assert_eq!(
                status, 200,
                "case {case:?}: expected the connection to be served, got {status} with \
                 {answered:?}"
            );
            assert_presigned_against_this_emulator(case, answered["EndpointUrl"].as_str().unwrap_or_default());
            assert_eq!(
                store
                    .lock()
                    .session_connection_auth_token_session(
                        answered["AuthToken"].as_str().unwrap_or_default()
                    )
                    .as_deref(),
                Some(id.as_str()),
                "case {case:?}: the token must name the session it was issued for, got \
                 {answered:?}"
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
