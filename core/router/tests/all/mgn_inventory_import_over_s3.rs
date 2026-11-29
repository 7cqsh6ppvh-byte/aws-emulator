// SPDX-License-Identifier: CC0-1.0

//! The mgn inventory import flow on the ASSEMBLED emulator: every service mounted, as the
//! production entrypoint serves them.
//!
//! RULE under test. Application Migration Service is account-scoped — `InitializeService`
//! establishes what an initialized account holds in the account's IAM, which is a service of
//! this same emulator — and an import reads its inventory sheet out of an Amazon S3 object,
//! which is another. So the flow only works when each of those hops reaches the service that
//! OWNS the state it is about: on the assembled emulator the account initializes, the gated
//! wave/application control plane serves it, and `StartImport` places the sheet staged in
//! Amazon S3 into that account's waves and applications.

use std::sync::Arc;
use std::time::{Duration, Instant};

use aws_emulator_router::build_router;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The region every request signs for.
const REGION: &str = "us-west-2";

/// The bucket the inventory sheet is staged in.
const BUCKET: &str = "assembled-migration-inventory";

/// The key it is staged under; `.csv`, as the modelled `S3Key` pattern requires.
const SHEET_KEY: &str = "inventory/servers.csv";

/// How long a settlement may take before this suite gives up: generously more than the span
/// the emulator settles an import after, so a loaded host still passes.
const SETTLE_DEADLINE: Duration = Duration::from_secs(60);

/// How long to wait between two looks at an import's status.
const POLL_INTERVAL: Duration = Duration::from_millis(100);

/// One request to one service of the assembled emulator, answered with the status and the
/// parsed JSON body (`Value::Null` for an empty one).
async fn call(
    router: &MultiServiceRouter,
    signing_name: &str,
    host: &str,
    method: &str,
    path: &str,
    content_type: &str,
    body: &[u8],
) -> (u16, Value) {
    let request = http::Request::builder()
        .method(method)
        .uri(format!("https://{host}{path}"))
        .header("host", host)
        .header("content-type", content_type)
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIAEXAMPLEEXAMPLE/20260101/{REGION}/{signing_name}/\
                 aws4_request, SignedHeaders=host, Signature=0000"
            ),
        )
        .body(bytes::Bytes::copy_from_slice(body))
        .expect("a well-formed request");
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

/// `POST /<operation>` against Application Migration Service.
async fn mgn(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    let host = format!("mgn.{REGION}.amazonaws.com");
    let payload = serde_json::to_vec(body).expect("the request body serializes");
    call(
        router,
        "mgn",
        &host,
        "POST",
        &format!("/{operation}"),
        "application/json",
        &payload,
    )
    .await
}

/// One request to the object store's own front door, path-style.
async fn s3(router: &MultiServiceRouter, method: &str, path: &str, body: &[u8]) -> u16 {
    let host = format!("s3.{REGION}.amazonaws.com");
    call(router, "s3", &host, method, path, "text/csv", body)
        .await
        .0
}

/// RULE: on the assembled emulator the account initializes through the service that owns the
/// IAM resources an initialization establishes, the gated control plane then serves it, and
/// an import places the sheet Amazon S3 holds into that account's waves and applications.
#[tokio::test]
async fn mgn_inventory_import_on_the_assembled_emulator() {
    let router = build_router(Arc::new(engine::InMemoryEngine::new()));

    let (status, body) = mgn(&router, "InitializeService", &json!({})).await;
    assert_eq!(
        status, 204,
        "InitializeService on the assembled emulator: expected 204, got {status} with {body:?}"
    );

    // The gated control plane serves the initialized account.
    let (status, body) = mgn(&router, "CreateWave", &json!({"name": "assembled-wave"})).await;
    assert_eq!(
        status, 201,
        "CreateWave after initialization: expected 201, got {status} with {body:?}"
    );

    // The sheet is staged through the object store's own front door.
    let configuration = format!(
        "<CreateBucketConfiguration><LocationConstraint>{REGION}</LocationConstraint>\
         </CreateBucketConfiguration>"
    );
    let status = s3(
        &router,
        "PUT",
        &format!("/{BUCKET}"),
        configuration.as_bytes(),
    )
    .await;
    assert_eq!(status, 200, "CreateBucket: expected 200, got {status}");
    let sheet = "mgn:wave:name,mgn:app:name,mgn:app:description\n\
                 cutover-wave,billing,the billing application\n";
    let status = s3(
        &router,
        "PUT",
        &format!("/{BUCKET}/{SHEET_KEY}"),
        sheet.as_bytes(),
    )
    .await;
    assert_eq!(status, 200, "PutObject: expected 200, got {status}");

    let (status, body) = mgn(
        &router,
        "StartImport",
        &json!({"s3BucketSource": {"s3Bucket": BUCKET, "s3Key": SHEET_KEY}}),
    )
    .await;
    assert_eq!(
        status, 202,
        "StartImport: expected 202, got {status} with {body:?}"
    );
    let import_id = body["importTask"]["importID"]
        .as_str()
        .unwrap_or_else(|| panic!("StartImport answered no importID: {body:?}"))
        .to_string();

    // The import settles: looked at again until its status is terminal, or a generous
    // deadline passes.
    let deadline = Instant::now() + SETTLE_DEADLINE;
    let settled = loop {
        let (status, body) = mgn(
            &router,
            "ListImports",
            &json!({"filters": {"importIDs": [import_id]}}),
        )
        .await;
        assert_eq!(
            status, 200,
            "ListImports: expected 200, got {status} with {body:?}"
        );
        let task = body["items"][0].clone();
        let reported = task["status"].as_str().unwrap_or_default().to_string();
        if reported != "PENDING" && reported != "STARTED" {
            break task;
        }
        assert!(
            Instant::now() < deadline,
            "the import never settled, last seen {task:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    };
    assert_eq!(
        settled["status"].as_str(),
        Some("SUCCEEDED"),
        "an import whose object the object store served settles SUCCEEDED, got {settled:?}"
    );
    assert_eq!(
        (
            settled["summary"]["waves"]["createdCount"].as_i64(),
            settled["summary"]["applications"]["createdCount"].as_i64(),
        ),
        (Some(1), Some(1)),
        "the import places the sheet's wave and application, got {settled:?}"
    );

    // The records it placed are the ones this service's own listings report, with the
    // application in the wave its row named.
    let (status, waves) = mgn(&router, "ListWaves", &json!({})).await;
    assert_eq!(
        status, 200,
        "ListWaves: expected 200, got {status} with {waves:?}"
    );
    let wave_id = waves["items"]
        .as_array()
        .and_then(|items| {
            items
                .iter()
                .find(|wave| wave["name"].as_str() == Some("cutover-wave"))
        })
        .and_then(|wave| wave["waveID"].as_str())
        .unwrap_or_else(|| panic!("the import's wave is not listed: {waves:?}"))
        .to_string();
    let (status, applications) = mgn(&router, "ListApplications", &json!({})).await;
    assert_eq!(
        status, 200,
        "ListApplications: expected 200, got {status} with {applications:?}"
    );
    let placed = applications["items"]
        .as_array()
        .and_then(|items| {
            items
                .iter()
                .find(|application| application["name"].as_str() == Some("billing"))
        })
        .cloned()
        .unwrap_or_else(|| panic!("the import's application is not listed: {applications:?}"));
    assert_eq!(
        (
            placed["description"].as_str(),
            placed["waveID"].as_str(),
        ),
        (Some("the billing application"), Some(wave_id.as_str())),
        "the application carries its row's description and sits in its row's wave, got {placed:?}"
    );

    // Nothing about the import failed, so it reports no errors.
    let (status, errors) = mgn(
        &router,
        "ListImportErrors",
        &json!({"importID": import_id}),
    )
    .await;
    assert_eq!(
        status, 200,
        "ListImportErrors: expected 200, got {status} with {errors:?}"
    );
    assert_eq!(
        errors["items"].as_array().map(Vec::len),
        Some(0),
        "an import that placed every row reports no errors, got {errors:?}"
    );
}
