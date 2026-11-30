// SPDX-License-Identifier: CC0-1.0

//! The grants Athena hands out over one session, driven end to end over the same router the
//! emulator boots (awsJson1_1, `x-amz-target: AmazonAthena.<Operation>`):
//! `CreatePresignedNotebookUrl` "gets an authentication token and the URL at which the
//! notebook can be accessed", and `GetSessionEndpoint` "gets a connection endpoint and
//! authentication token for a given session Id".
//!
//! THE RULE UNDER TEST: of the two, this API vends only the notebook address. Its token is a
//! token of that grant's own kind — it resolves as a notebook address's authenticator and as
//! nothing else — and its URL names the session it was issued for; the connection endpoint is
//! refused to a caller of this API altogether, in the one sentence this service states about a
//! session-addressed request it will not act on, so no connection token is minted at all.
//!
//! The rows differ along which resolver is asked of the token the served grant minted, so both
//! answers are asserted rather than one, and along how many times each call is made.
//!
//! Nothing here waits for a fixed span: the one transition the clock owes is waited on by
//! POLLING for the state itself, under a deadline far above the span it is due after.

use std::time::Duration;

use serde_json::{json, Value};
use service_com_amazonaws_athena_amazonathena::state::{
    self, ERROR_CODE_UNAUTHORIZED, NOTEBOOK_ID_CONFIG, PYSPARK_ENGINE_VERSION, SESSION_NOT_FOUND,
    SESSION_STATE_IDLE,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{assert_refusal, call, engine_and_router};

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
                "EngineVersion": { "SelectedEngineVersion": PYSPARK_ENGINE_VERSION },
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

/// RULE: the notebook address is the grant this API vends, and its token is of that grant's
/// own kind — it resolves as a notebook address's authenticator and as nothing else — while
/// the connection endpoint is refused to this caller, so no token of that kind is minted.
#[tokio::test]
async fn the_notebook_grant_is_vended_and_the_connection_endpoint_is_refused() {
    let (engine, router) = engine_and_router();
    let notebook_id = given_notebook_work_group(&router).await;
    let session_id = given_running_session(&router, &notebook_id).await;

    // The connection endpoint is refused, however often it is asked for.
    for attempt in 1..=3 {
        let (status, refused) = call(
            &router,
            "GetSessionEndpoint",
            &json!({ "SessionId": session_id }),
        )
        .await;
        assert_refusal(
            &format!("the connection endpoint, attempt {attempt}"),
            status,
            &refused,
            ERROR_CODE_UNAUTHORIZED,
            SESSION_NOT_FOUND,
        );
    }

    let notebook = granted(&router, "CreatePresignedNotebookUrl", &session_id).await;
    let notebook_token = notebook["AuthToken"].as_str().unwrap_or_default().to_string();
    assert!(
        !notebook_token.is_empty(),
        "the notebook grant must carry a token, got {notebook:?}"
    );

    // The token the served grant minted is of that grant's own kind: it resolves as a notebook
    // address's authenticator, naming the session it was issued for.
    let store = state::service_state(&*engine).expect("the Athena store is reachable");
    let names = store.lock().notebook_auth_token_session(&notebook_token);
    assert_eq!(
        names.as_deref(),
        Some(session_id.as_str()),
        "case \"as a notebook address's authenticator\": the token must name the session it was \
         issued for"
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
