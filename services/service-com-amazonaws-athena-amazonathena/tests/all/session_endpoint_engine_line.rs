// SPDX-License-Identifier: CC0-1.0

//! The CONNECTION grant of `GetSessionEndpoint` across the engine versions a session can run
//! on, driven end to end over the same router the emulator boots (awsJson1_1,
//! `x-amz-target: AmazonAthena.<Operation>`), and the address it hands out FOLLOWED as a client
//! follows it.
//!
//! THE RULE UNDER TEST: once a session's resources are up, whether it has a connection to grant
//! at all follows the engine LINE it was started on. A session of the Apache Spark line is
//! served the connection — an address presigned against this emulator that answers that very
//! session, a token of the grant's own kind and the instant it expires — while a session of the
//! line Athena runs its notebooks and their calculations on has no connection anybody may open,
//! and the request is refused as one this service will not act on, whatever else is true of the
//! session. A workgroup outside the Spark family starts no session at all, which is why the
//! grant is a question only for those two lines.
//!
//! The crate's other connection suites (`tests/all/session_connection_endpoint.rs`,
//! `tests/all/session_endpoint_grant.rs`) drive the line that grants one; the rows here differ
//! along what the rule generalises over — which engine version the workgroup selected, over
//! every entry of the service's own published catalog (`ListEngineVersions`), whether the
//! session is bound to a notebook, whether a calculation of it is in flight, and how many times
//! the call is made.
//!
//! Nothing here waits for a fixed span: the transitions a start and a submission owe are waited
//! on by POLLING for the state itself, under a deadline far above the span each is due after.

use std::time::{Duration, SystemTime};

use serde_json::{json, Value};
use service_com_amazonaws_athena_amazonathena::state::{
    APACHE_SPARK_ENGINE_VERSION, CALCULATION_STATE_RUNNING, DEFAULT_EFFECTIVE_ENGINE_VERSION,
    ENGINE_VERSION_AUTO, ERROR_CODE_INVALID_INPUT, ERROR_CODE_UNAUTHORIZED, NOTEBOOK_ID_CONFIG,
    PYSPARK_ENGINE_VERSION, SELECTABLE_ENGINE_VERSIONS, SESSION_NOT_FOUND, SESSION_STATE_IDLE,
    WORK_GROUP_ENGINE_VERSION_NOT_SPARK,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{assert_refusal, call, engine_and_router, fetch};

/// How long a poll for the transition a start owes keeps looking, and how long it waits between
/// looks. The deadline is far above the span a session's resources are due after, so the
/// CONDITION is what is waited on rather than a span of the host's own speed.
const POLL_INTERVAL: Duration = Duration::from_millis(50);
/// See [`POLL_INTERVAL`].
const POLL_LOOKS: u32 = 1_200;

/// Create the workgroup `name` on the engine version `engine_version`, with the execution role
/// and result configuration a Spark enabled workgroup carries.
async fn given_spark_work_group(router: &MultiServiceRouter, name: &str, engine_version: &str) {
    let (status, created) = call(
        router,
        "CreateWorkGroup",
        &json!({
            "Name": name,
            "Configuration": {
                "EngineVersion": { "SelectedEngineVersion": engine_version },
                "ExecutionRole": "arn:aws:iam::000000000000:role/AthenaSparkExecution",
                "ResultConfiguration": { "OutputLocation": "s3://athena-spark/engine-lines/" }
            }
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "the workgroup {name} on {engine_version:?} must be created, got {status} with {created:?}"
    );
}

/// Create the notebook `name` in `work_group` and hand back its `NotebookId`.
async fn given_notebook(router: &MultiServiceRouter, work_group: &str, name: &str) -> String {
    let (status, created) = call(
        router,
        "CreateNotebook",
        &json!({ "WorkGroup": work_group, "Name": name }),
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

/// Start one session in `work_group`, bound to `notebook_id` when one is given, and hand back
/// its `SessionId` once its resources are up.
async fn given_running_session(
    router: &MultiServiceRouter,
    work_group: &str,
    notebook_id: Option<&str>,
) -> String {
    let engine_configuration = match notebook_id {
        Some(notebook_id) => json!({
            "CoordinatorDpuSize": 1,
            "DefaultExecutorDpuSize": 1,
            "MaxConcurrentDpus": 2,
            "AdditionalConfigs": { NOTEBOOK_ID_CONFIG: notebook_id }
        }),
        None => json!({ "MaxConcurrentDpus": 2 }),
    };
    let (status, started) = call(
        router,
        "StartSession",
        &json!({ "WorkGroup": work_group, "EngineConfiguration": engine_configuration }),
    )
    .await;
    assert_eq!(
        status, 200,
        "StartSession in {work_group} must be accepted, got {status} with {started:?}"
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

/// Submit one calculation into `session_id` and poll it to [`CALCULATION_STATE_RUNNING`], so
/// the session has work in flight when the endpoint is asked for.
async fn given_running_calculation(router: &MultiServiceRouter, session_id: &str) {
    let (status, submitted) = call(
        router,
        "StartCalculationExecution",
        // A cell that waits far longer than any run of this suite, so it is still in flight
        // while the endpoint is asked for.
        &json!({ "SessionId": session_id, "CodeBlock": "import time as _t\n_t.sleep(600)" }),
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
            return;
        }
        ::tokio::time::sleep(POLL_INTERVAL).await;
    }
    panic!("the calculation {id} never reached {CALCULATION_STATE_RUNNING}");
}

/// `at` as the epoch seconds a timestamp member carries on this wire.
fn epoch_seconds(at: SystemTime) -> f64 {
    at.duration_since(SystemTime::UNIX_EPOCH)
        .expect("an instant after the epoch")
        .as_secs_f64()
}

/// RULE: a session of the engine line that serves a connection is granted one once its
/// resources are up, and the address it is handed answers that very session — whether or not it
/// was started in a notebook.
#[tokio::test]
async fn the_line_that_serves_a_connection_is_granted_one() {
    let (_engine, router) = engine_and_router();
    const WORK_GROUP: &str = "engine-line-apache";
    given_spark_work_group(&router, WORK_GROUP, APACHE_SPARK_ENGINE_VERSION).await;
    let notebook_id = given_notebook(&router, WORK_GROUP, "engine-line.ipynb").await;

    // (case, the notebook the session was started in) — the binding changes nothing the grant
    // reports.
    let rows: Vec<(&str, Option<String>)> = vec![
        ("a session started in a notebook", Some(notebook_id)),
        ("a session bound to no notebook", None),
    ];

    for (case, notebook) in &rows {
        let session_id = given_running_session(&router, WORK_GROUP, notebook.as_deref()).await;

        let before = SystemTime::now();
        let (status, granted) = call(
            &router,
            "GetSessionEndpoint",
            &json!({ "SessionId": session_id }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the connection must be served, got {status} with {granted:?}"
        );

        // The grant's three members, each one a value a client acts on.
        let endpoint_url = granted["EndpointUrl"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        let auth_token = granted["AuthToken"].as_str().unwrap_or_default();
        let expires_at = granted["AuthTokenExpirationTime"].as_f64().unwrap_or_default();
        assert!(
            endpoint_url.starts_with(::smithy_server_runtime::UNSERVED_URL_BASE),
            "case {case:?}: expected an address under the base this emulator is served at \
             ({:?}), got {endpoint_url:?}",
            ::smithy_server_runtime::UNSERVED_URL_BASE
        );
        assert!(
            !auth_token.is_empty(),
            "case {case:?}: expected a token beside the address, got {granted:?}"
        );
        assert!(
            expires_at > epoch_seconds(before),
            "case {case:?}: expected an expiry in the future, got {expires_at}"
        );

        // Followed as handed out, the address answers THIS session — the same session the API
        // reports, so the two readings cannot disagree.
        let opened = fetch(&router, &endpoint_url).await;
        let body = String::from_utf8_lossy(&opened.body).to_string();
        assert_eq!(
            opened.status, 200,
            "case {case:?}: the address handed out must be served, got {} with {body}",
            opened.status
        );
        let connection: Value = ::serde_json::from_slice(&opened.body).unwrap_or_else(|error| {
            panic!("case {case:?}: expected a JSON connection, got {error} in {body}")
        });
        let (status, read) = call(&router, "GetSession", &json!({ "SessionId": session_id })).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the session must still read, got {status} with {read:?}"
        );
        assert_eq!(
            (
                connection["sessionId"].as_str(),
                connection["workGroup"].as_str(),
                connection["engineVersion"].as_str(),
            ),
            (
                Some(session_id.as_str()),
                Some(WORK_GROUP),
                Some(APACHE_SPARK_ENGINE_VERSION),
            ),
            "case {case:?}: the connection must report the session it is for, got {connection:?}"
        );
    }
}

/// RULE: a session of the engine line Athena runs its notebooks and their calculations on has
/// no connection anybody may open, so the call is refused as a request this service will not act
/// on — however long the session has been up, whether or not it is bound to a notebook, whether
/// or not a calculation of it is in flight, and identically on every attempt.
#[tokio::test]
async fn the_notebook_line_is_refused_the_connection_in_every_state() {
    let (_engine, router) = engine_and_router();
    const WORK_GROUP: &str = "engine-line-pyspark";
    given_spark_work_group(&router, WORK_GROUP, PYSPARK_ENGINE_VERSION).await;
    let notebook_id = given_notebook(&router, WORK_GROUP, "notebook-line.ipynb").await;

    // (case, the notebook the session was started in, whether a calculation of it is running)
    let rows: Vec<(&str, Option<String>, bool)> = vec![
        ("a session bound to no notebook", None, false),
        (
            "a notebook-bound session",
            Some(notebook_id.clone()),
            false,
        ),
        (
            "a notebook-bound session with a calculation running",
            Some(notebook_id),
            true,
        ),
    ];

    for (case, notebook, running) in &rows {
        let session_id = given_running_session(&router, WORK_GROUP, notebook.as_deref()).await;
        if *running {
            given_running_calculation(&router, &session_id).await;
        }

        // Three attempts in a row, each refused the same way: a client cannot win the grant by
        // asking again.
        for attempt in 1..=3 {
            let case = format!("{case}, attempt {attempt}");
            let (status, refused) = call(
                &router,
                "GetSessionEndpoint",
                &json!({ "SessionId": session_id }),
            )
            .await;
            assert_refusal(
                &case,
                status,
                &refused,
                ERROR_CODE_UNAUTHORIZED,
                SESSION_NOT_FOUND,
            );
        }

        // The refusal changed nothing a later caller sees: the session still reads, and still
        // reports the line it runs on.
        let (status, read) = call(&router, "GetSession", &json!({ "SessionId": session_id })).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the session must still read, got {status} with {read:?}"
        );
        assert_eq!(
            read["EngineVersion"].as_str(),
            Some(PYSPARK_ENGINE_VERSION),
            "case {case:?}: the session must still report its engine version, got {read:?}"
        );
    }
}

/// RULE: a workgroup outside the Spark family starts no session at all — which is why the
/// connection grant is a question only for the two Spark offers above — and the refusal is the
/// one sentence this service states for it.
///
/// The rows are the REST of the service's own published catalog
/// (`SELECTABLE_ENGINE_VERSIONS`), so no selectable version is left unmeasured by this suite.
#[tokio::test]
async fn a_workgroup_outside_the_spark_family_starts_no_session() {
    let (_engine, router) = engine_and_router();

    // (case, the workgroup, the engine version it selects)
    let rows = [
        (
            "Athena's SQL line",
            "engine-line-sql",
            DEFAULT_EFFECTIVE_ENGINE_VERSION,
        ),
        ("the Auto option", "engine-line-auto", ENGINE_VERSION_AUTO),
    ];
    for (case, work_group, engine_version) in rows {
        let (status, created) = call(
            &router,
            "CreateWorkGroup",
            &json!({
                "Name": work_group,
                "Configuration": {
                    "EngineVersion": { "SelectedEngineVersion": engine_version },
                    "ResultConfiguration": { "OutputLocation": "s3://athena-results/lines/" }
                }
            }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the workgroup must be created, got {status} with {created:?}"
        );
        let (status, refused) = call(
            &router,
            "StartSession",
            &json!({
                "WorkGroup": work_group,
                "EngineConfiguration": { "MaxConcurrentDpus": 2 }
            }),
        )
        .await;
        assert_refusal(
            case,
            status,
            &refused,
            ERROR_CODE_INVALID_INPUT,
            WORK_GROUP_ENGINE_VERSION_NOT_SPARK,
        );
    }

    // Every version the catalog publishes is covered by this suite: the two Spark offers by the
    // tests above, these two here.
    let measured = [
        APACHE_SPARK_ENGINE_VERSION,
        PYSPARK_ENGINE_VERSION,
        DEFAULT_EFFECTIVE_ENGINE_VERSION,
        ENGINE_VERSION_AUTO,
    ];
    for selectable in SELECTABLE_ENGINE_VERSIONS {
        assert!(
            measured.contains(selectable),
            "case {selectable:?}: the catalog publishes a version this suite does not measure"
        );
    }
}
