// SPDX-License-Identifier: CC0-1.0

//! The grants Athena hands out over one session, driven end to end over the same router the
//! emulator boots (awsJson1_1, `x-amz-target: AmazonAthena.<Operation>`):
//! `CreatePresignedNotebookUrl` "gets an authentication token and the URL at which the
//! notebook can be accessed", and `GetSessionEndpoint` "gets a connection endpoint and
//! authentication token for a given session Id".
//!
//! THE RULE UNDER TEST: both grants are vended for a session whose resources are up — the
//! connection on the engine line that has one to grant
//! (`tests/all/session_endpoint_engine_line.rs`), which is the line this suite's workgroup
//! selects — and each one's token is a token of ITS OWN kind: it resolves as that grant's
//! authenticator and as nothing else, so neither can be presented as the other, while each
//! address names the session the grant was issued for.
//!
//! The rows differ along which grant the token came from and which resolver is asked of it, so
//! every pairing is asserted rather than one, and along how many times each call is made.
//!
//! Nothing here waits for a fixed span: the one transition the clock owes is waited on by
//! POLLING for the state itself, under a deadline far above the span it is due after.

use std::time::Duration;

use serde_json::{json, Value};
use service_com_amazonaws_athena_amazonathena::state::{
    self, APACHE_SPARK_ENGINE_VERSION, NOTEBOOK_ID_CONFIG, SESSION_STATE_IDLE,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{call, engine_and_router};

/// The Spark enabled workgroup the session below runs in.
const WORK_GROUP: &str = "spark-session-grants";

/// How long a poll for the transition a start owes keeps looking, and how long it waits
/// between looks. The deadline is far above the span a session's resources are due after, so
/// the CONDITION is what is waited on rather than a span of the host's own speed.
const POLL_INTERVAL: Duration = Duration::from_millis(50);
/// See [`POLL_INTERVAL`].
const POLL_LOOKS: u32 = 1_200;

/// Create the Spark enabled workgroup and the notebook the session is started in, and hand
/// back the `NotebookId`.
async fn given_notebook_work_group(router: &MultiServiceRouter) -> String {
    let (status, created) = call(
        router,
        "CreateWorkGroup",
        &json!({
            "Name": WORK_GROUP,
            "Configuration": {
                "EngineVersion": { "SelectedEngineVersion": APACHE_SPARK_ENGINE_VERSION },
                "ExecutionRole": "arn:aws:iam::000000000000:role/AthenaSparkExecution",
                "ResultConfiguration": { "OutputLocation": "s3://athena-spark/grants/" }
            }
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "the Spark workgroup must be created, got {status} with {created:?}"
    );
    let (status, created) = call(
        router,
        "CreateNotebook",
        &json!({ "WorkGroup": WORK_GROUP, "Name": "grants.ipynb" }),
    )
    .await;
    assert_eq!(
        status, 200,
        "the notebook must be created, got {status} with {created:?}"
    );
    created["NotebookId"]
        .as_str()
        .unwrap_or_else(|| panic!("CreateNotebook must answer with an id, got {created:?}"))
        .to_string()
}

/// Start one session in that workgroup, bound to `notebook_id`, and hand back its `SessionId`
/// once its resources are up.
async fn given_running_session(router: &MultiServiceRouter, notebook_id: &str) -> String {
    let (status, started) = call(
        router,
        "StartSession",
        &json!({
            "WorkGroup": WORK_GROUP,
            "EngineConfiguration": {
                "CoordinatorDpuSize": 1,
                "MaxConcurrentDpus": 4,
                "DefaultExecutorDpuSize": 1,
                "AdditionalConfigs": { NOTEBOOK_ID_CONFIG: notebook_id }
            }
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "StartSession must be accepted, got {status} with {started:?}"
    );
    let session_id = started["SessionId"]
        .as_str()
        .unwrap_or_else(|| panic!("StartSession must answer with a SessionId, got {started:?}"))
        .to_string();
    for _ in 0..POLL_LOOKS {
        let (status, read) = call(
            router,
            "GetSessionStatus",
            &json!({ "SessionId": session_id }),
        )
        .await;
        assert_eq!(
            status, 200,
            "GetSessionStatus must answer 200 while polling, got {status} with {read:?}"
        );
        if read["Status"]["State"].as_str() == Some(SESSION_STATE_IDLE) {
            return session_id;
        }
        ::tokio::time::sleep(POLL_INTERVAL).await;
    }
    panic!("the session {session_id} never reached {SESSION_STATE_IDLE}");
}

/// One grant's answer, which must be served.
async fn granted(router: &MultiServiceRouter, operation: &str, session_id: &str) -> Value {
    let (status, answer) = call(
        router,
        operation,
        &json!({ "SessionId": session_id }),
    )
    .await;
    assert_eq!(
        status, 200,
        "{operation} must be served for a running session, got {status} with {answer:?}"
    );
    answer
}

/// RULE: each grant over a session is vended, and each one's token is of its own kind — it
/// resolves as that grant's authenticator and as nothing else, so no token of one grant is
/// usable as the other's.
#[tokio::test]
async fn each_grant_is_vended_and_its_token_is_of_its_own_kind() {
    let (engine, router) = engine_and_router();
    let notebook_id = given_notebook_work_group(&router).await;
    let session_id = given_running_session(&router, &notebook_id).await;
    let store = state::service_state(&*engine).expect("the Athena store is reachable");

    // The connection endpoint is served, however often it is asked for, and its token is of
    // the connection grant's own kind.
    let mut connection_tokens: Vec<String> = Vec::new();
    for attempt in 1..=3 {
        let case = format!("the connection endpoint, attempt {attempt}");
        let served = granted(&router, "GetSessionEndpoint", &session_id).await;
        let token = served["AuthToken"].as_str().unwrap_or_default().to_string();
        assert_eq!(
            store.lock().session_connection_auth_token_session(&token).as_deref(),
            Some(session_id.as_str()),
            "case {case:?}: the connection token must name the session it was issued for, got \
             {served:?}"
        );
        assert_eq!(
            store.lock().notebook_auth_token_session(&token),
            None,
            "case {case:?}: a connection token must not resolve as a notebook address's \
             authenticator, got {served:?}"
        );
        assert!(
            served["EndpointUrl"]
                .as_str()
                .is_some_and(|url| url.contains(&session_id)),
            "case {case:?}: the address must name the session it is for, got {served:?}"
        );
        assert!(
            !connection_tokens.contains(&token),
            "case {case:?}: each issue must mint its own token, got {token:?} again"
        );
        connection_tokens.push(token);
    }

    let notebook = granted(&router, "CreatePresignedNotebookUrl", &session_id).await;
    let notebook_token = notebook["AuthToken"].as_str().unwrap_or_default().to_string();
    assert!(
        !notebook_token.is_empty(),
        "the notebook grant must carry a token, got {notebook:?}"
    );

    // The token that grant minted is of ITS own kind: it resolves as a notebook address's
    // authenticator, naming the session it was issued for, and as no connection's.
    let names = store.lock().notebook_auth_token_session(&notebook_token);
    assert_eq!(
        names.as_deref(),
        Some(session_id.as_str()),
        "case \"as a notebook address's authenticator\": the token must name the session it was \
         issued for"
    );
    assert_eq!(
        store
            .lock()
            .session_connection_auth_token_session(&notebook_token),
        None,
        "case \"as a connection's authenticator\": a notebook token must not resolve as one"
    );

    // A second issue of the same grant mints another token, which is what an expiring token
    // asks of a client.
    let again = granted(&router, "CreatePresignedNotebookUrl", &session_id).await;
    assert_ne!(
        again["AuthToken"].as_str(),
        notebook["AuthToken"].as_str(),
        "each issue of the notebook grant must mint its own token"
    );

    // The address is the notebook file the session serves, and it names that session.
    let notebook_url = notebook["NotebookUrl"].as_str().unwrap_or_default();
    assert!(
        notebook_url.contains(&session_id),
        "the address must name the session it is for, got {notebook_url:?}"
    );
}
