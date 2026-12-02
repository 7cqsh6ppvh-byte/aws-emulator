// SPDX-License-Identifier: CC0-1.0

//! The CONNECTION grant of `GetSessionEndpoint` across the engine versions a session can run
//! on, driven end to end over the same router the emulator boots (awsJson1_1,
//! `x-amz-target: AmazonAthena.<Operation>`), and the address it hands out FOLLOWED as a client
//! follows it.
//!
//! THE RULE UNDER TEST: what decides the grant is the session's own READINESS, not which engine
//! version its workgroup selected — a session whose resources are up is served the connection on
//! either Spark offer this service publishes (`ListEngineVersions`), with an address presigned
//! against this emulator that answers that very session, and the two offers differ in nothing
//! this call reports. A workgroup outside the Spark family starts no session at all, which is
//! why only those two offers have a connection to grant.
//!
//! The crate's other connection suites (`tests/all/session_connection_endpoint.rs`,
//! `tests/all/session_endpoint_grant.rs`) drive one engine version; the rows here differ along
//! what the rule generalises over — which engine version the workgroup selected, over every
//! entry of the service's own published catalog.
//!
//! Nothing here waits for a fixed span: the transition a start owes is waited on by POLLING for
//! the state itself, under a deadline far above the span it is due after.

use std::time::{Duration, SystemTime};

use serde_json::{json, Value};
use service_com_amazonaws_athena_amazonathena::state::{
    APACHE_SPARK_ENGINE_VERSION, DEFAULT_EFFECTIVE_ENGINE_VERSION, ENGINE_VERSION_AUTO,
    ERROR_CODE_INVALID_INPUT, PYSPARK_ENGINE_VERSION, SELECTABLE_ENGINE_VERSIONS,
    SESSION_STATE_IDLE, WORK_GROUP_ENGINE_VERSION_NOT_SPARK,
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

/// Start one session in `work_group` and hand back its `SessionId` once its resources are up.
async fn given_running_session(router: &MultiServiceRouter, work_group: &str) -> String {
    let (status, started) = call(
        router,
        "StartSession",
        &json!({
            "WorkGroup": work_group,
            "EngineConfiguration": { "MaxConcurrentDpus": 2 }
        }),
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

/// `at` as the epoch seconds a timestamp member carries on this wire.
fn epoch_seconds(at: SystemTime) -> f64 {
    at.duration_since(SystemTime::UNIX_EPOCH)
        .expect("an instant after the epoch")
        .as_secs_f64()
}

/// RULE: a session whose resources are up is served the connection on EITHER Spark offer the
/// service publishes, and the address it is handed answers that session on both.
#[tokio::test]
async fn the_connection_is_served_on_either_spark_engine_line() {
    let (_engine, router) = engine_and_router();

    // (case, the workgroup, the engine version it selects) — both Spark offers of the catalog.
    let rows = [
        (
            "the Apache Spark line",
            "engine-line-apache",
            APACHE_SPARK_ENGINE_VERSION,
        ),
        (
            "the PySpark line",
            "engine-line-pyspark",
            PYSPARK_ENGINE_VERSION,
        ),
    ];

    for (case, work_group, engine_version) in rows {
        given_spark_work_group(&router, work_group, engine_version).await;
        let session_id = given_running_session(&router, work_group).await;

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
        let endpoint_url = granted["EndpointUrl"].as_str().unwrap_or_default().to_string();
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
        // reports, so the two readings cannot disagree whichever engine line it runs.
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
            "case {case:?}: the session must read back, got {status} with {read:?}"
        );
        assert_eq!(
            (
                connection["sessionId"].as_str(),
                connection["workGroup"].as_str(),
                connection["engineVersion"].as_str(),
            ),
            (
                Some(session_id.as_str()),
                Some(work_group),
                Some(engine_version),
            ),
            "case {case:?}: the connection must report the session it is for, got {connection:?}"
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
    // test above, these two here.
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
