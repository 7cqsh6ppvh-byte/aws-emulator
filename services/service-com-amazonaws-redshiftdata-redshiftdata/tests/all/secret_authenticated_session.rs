// SPDX-License-Identifier: CC0-1.0

//! A statement that authenticates with SECRETS MANAGER runs as the database user
//! that secret holds, driven end-to-end over the wire: every call below is a real
//! `POST /` dispatched through a router carrying this service beside Secrets
//! Manager, so the secret a submission names is the secret that service holds.
//!
//! The RULE: `SecretArn` selects Secrets Manager authorization, and "the
//! specified secret contains credentials to connect to the database you specify"
//! — so the database user the statement runs as, and the one its session
//! functions report, is the `username` that secret's value carries. A submission
//! whose secret holds no user name, and one whose secret Secrets Manager holds
//! nothing for, resolve to NO user: nothing is claimed from silence.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_redshiftdata_redshiftdata::EmulatedService;

/// The Region every call of this suite is signed for.
const REGION: &str = "us-east-1";

/// One router carrying the Data API beside Secrets Manager, over one shared
/// engine — the way the assembled emulator runs them.
fn mounted() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(Arc::clone(&engine)));
    router.register_service(
        service_com_amazonaws_secretsmanager_secretsmanager::EmulatedService::new(engine),
    );
    router
}

/// One `awsJson1_1` call to the service whose signing name and target prefix are
/// given.
async fn call(
    router: &MultiServiceRouter,
    service: &str,
    prefix: &str,
    operation: &str,
    body: &Value,
) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{service}.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("{prefix}.{operation}"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 \
                 Credential=AKIAEMULATORTEST/20260101/{REGION}/{service}/aws4_request, \
                 SignedHeaders=host;x-amz-target, Signature=00"
            ),
        )
        .body(bytes::Bytes::from(body.to_string()))
        .expect("build the request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let raw = response.into_body();
    let parsed = if raw.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&raw).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// Create a secret holding `value` and answer its ARN, through Secrets Manager's
/// own operation.
///
/// `ClientRequestToken` is required by that service and has to be a version id of
/// its modelled length (32..64), so it is built from the secret's own name.
async fn secret_arn(router: &MultiServiceRouter, name: &str, value: &str) -> String {
    let token = format!("{:0<36}", name.replace('/', "-"));
    let (status, created) = call(
        router,
        "secretsmanager",
        "secretsmanager",
        "CreateSecret",
        &json!({"Name": name, "SecretString": value, "ClientRequestToken": token}),
    )
    .await;
    assert_eq!(
        status, 200,
        "CreateSecret {name}: expected 200, got {status} {created}"
    );
    created["ARN"]
        .as_str()
        .unwrap_or_else(|| panic!("a created secret carries its ARN: {created}"))
        .to_string()
}

/// Submit `sql` authenticating with `secret`, wait for it and read the single
/// value it produced.
async fn session_value(router: &MultiServiceRouter, case: &str, secret: &str, sql: &str) -> Value {
    let (status, submitted) = call(
        router,
        "redshift-data",
        "RedshiftData",
        "ExecuteStatement",
        &json!({
            "WorkgroupName": "secret-workgroup",
            "Database": "dev",
            "SecretArn": secret,
            "Sql": sql,
            "WaitTimeSeconds": 30,
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case}: ExecuteStatement must be accepted, got {status} {submitted}"
    );
    let id = submitted["Id"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case}: a submission carries its Id: {submitted}"))
        .to_string();
    let (status, described) = call(
        router,
        "redshift-data",
        "RedshiftData",
        "DescribeStatement",
        &json!({"Id": &id}),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case}: DescribeStatement must answer, got {status} {described}"
    );
    assert_eq!(
        described["Status"], "FINISHED",
        "case {case}: {sql} must finish, got {described}"
    );
    let (status, fetched) = call(
        router,
        "redshift-data",
        "RedshiftData",
        "GetStatementResult",
        &json!({"Id": &id}),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case}: GetStatementResult must answer, got {status} {fetched}"
    );
    fetched["Records"][0][0].clone()
}

/// A statement authenticating with a secret runs as the user that secret holds,
/// and reads that user back through the session functions.
///
/// The rows differ in the user the secret names, in what else its document
/// carries, and in whether it names a user at all — so what is asserted is the
/// mapping from the secret's value onto the session, not one recorded user name.
#[tokio::test]
async fn a_statement_runs_as_the_user_its_secret_holds() {
    let router = mounted();

    let rows = [
        (
            "a credentials document naming a user",
            "warehouse/analyst",
            r#"{"username":"analyst","password":"Probe-Passw0rd"}"#,
            Some("analyst"),
        ),
        (
            "another user, with more in the document",
            "warehouse/loader",
            r#"{"username":"etl_loader","password":"Probe-Passw0rd","engine":"redshift"}"#,
            Some("etl_loader"),
        ),
        (
            // Nothing is claimed from a document that names no user: the
            // session has no database user, which the function answers NULL
            // for.
            "a document naming no user at all",
            "warehouse/anonymous",
            r#"{"password":"Probe-Passw0rd"}"#,
            None,
        ),
    ];

    for (case, name, value, expected) in rows {
        let arn = secret_arn(&router, name, value).await;
        for sql in ["select current_user", "select session_user"] {
            let cell = session_value(&router, case, &arn, sql).await;
            let expected = match expected {
                Some(user) => json!({"stringValue": user}),
                None => json!({"isNull": true}),
            };
            assert_eq!(
                cell, expected,
                "case {case}: {sql} must read the secret's user {expected}, got {cell}"
            );
        }
    }

    // A `SecretArn` Secrets Manager holds no secret for establishes no user
    // either, and the statement still runs.
    let absent = format!("arn:aws:secretsmanager:{REGION}:000000000000:secret:never-made-AbCdEf");
    let cell = session_value(
        &router,
        "a secret that does not exist",
        &absent,
        "select current_user",
    )
    .await;
    assert_eq!(
        cell,
        json!({"isNull": true}),
        "a secret nothing holds establishes no database user, got {cell}"
    );
}
