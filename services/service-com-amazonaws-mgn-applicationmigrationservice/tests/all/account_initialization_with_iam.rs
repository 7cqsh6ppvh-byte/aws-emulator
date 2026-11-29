// SPDX-License-Identifier: CC0-1.0

//! `InitializeService` with the service that OWNS an initialized account's resources mounted
//! beside this one, and the gated flow that follows it.
//!
//! RULE under test. Initializing an account establishes what an initialized account holds in
//! the account's IAM, and the account this emulator serves is onboarded for as long as the
//! emulator is up — so with IAM mounted beside this service the call answers its modelled
//! empty 204, the account stays onboarded, and the operations the account gate stands in
//! front of serve it: a wave can be created and an inventory import can run against the
//! object store mounted beside both.
//!
//! The sibling suite `account_initialization.rs` is about what the call ESTABLISHES in IAM
//! and how an attempt IAM refuses is worded; this one is about the gated flow that follows a
//! successful one, over the three services it takes.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_mgn_applicationmigrationservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The region every request signs for.
const REGION: &str = "us-west-2";

/// The bucket the inventory sheet is staged in.
const BUCKET: &str = "initialized-account-inventory";

/// The key it is staged under; `.csv`, as the modelled `S3Key` pattern requires.
const SHEET_KEY: &str = "inventory/plan.csv";

/// One emulator holding this service, the IAM service that owns the resources an
/// initialization establishes, and the object store an import reads its sheet from.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(Arc::clone(&engine)));
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router
}

/// One request to one service of this emulator, answered with the status and the parsed JSON
/// body (`Value::Null` for an empty one).
async fn call(
    router: &MultiServiceRouter,
    signing_name: &str,
    method: &str,
    path: &str,
    content_type: &str,
    body: &[u8],
) -> (u16, Value) {
    let host = format!("{signing_name}.{REGION}.amazonaws.com");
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

/// `POST /<operation>` against this service.
async fn mgn(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    let payload = serde_json::to_vec(body).expect("the request body serializes");
    call(
        router,
        "mgn",
        "POST",
        &format!("/{operation}"),
        "application/json",
        &payload,
    )
    .await
}

/// RULE: with IAM beside it the initialization answers 204 and the account it initialized is
/// served by the gated operations — the wave control plane and the inventory import alike.
#[tokio::test]
async fn an_initialized_account_serves_the_gated_flow() {
    let router = emulator();

    let (status, body) = mgn(&router, "InitializeService", &json!({})).await;
    assert_eq!(
        status, 204,
        "InitializeService with IAM mounted beside this service: expected 204, got {status} \
         with {body:?}"
    );

    let (status, created) = mgn(&router, "CreateWave", &json!({"name": "initialized-wave"})).await;
    assert_eq!(
        status, 201,
        "CreateWave on the initialized account: expected 201, got {status} with {created:?}"
    );

    // The sheet is staged through the object store's own front door.
    let configuration = format!(
        "<CreateBucketConfiguration><LocationConstraint>{REGION}</LocationConstraint>\
         </CreateBucketConfiguration>"
    );
    let (status, _) = call(
        &router,
        "s3",
        "PUT",
        &format!("/{BUCKET}"),
        "text/xml",
        configuration.as_bytes(),
    )
    .await;
    assert_eq!(status, 200, "CreateBucket: expected 200, got {status}");
    let sheet = "mgn:wave:name,mgn:app:name\ninitialized-wave,billing\n";
    let (status, _) = call(
        &router,
        "s3",
        "PUT",
        &format!("/{BUCKET}/{SHEET_KEY}"),
        "text/csv",
        sheet.as_bytes(),
    )
    .await;
    assert_eq!(status, 200, "PutObject: expected 200, got {status}");

    let (status, started) = mgn(
        &router,
        "StartImport",
        &json!({"s3BucketSource": {"s3Bucket": BUCKET, "s3Key": SHEET_KEY}}),
    )
    .await;
    assert_eq!(
        status, 202,
        "StartImport on the initialized account: expected 202, got {status} with {started:?}"
    );
    // The sheet names the wave the create already placed, so the import modifies nothing and
    // creates only the application.
    assert_eq!(
        (
            started["importTask"]["summary"]["waves"]["createdCount"].as_i64(),
            started["importTask"]["summary"]["applications"]["createdCount"].as_i64(),
        ),
        (Some(0), Some(1)),
        "the import places the row's application into the wave the create placed, got \
         {started:?}"
    );

    let (status, listed) = mgn(&router, "ListApplications", &json!({})).await;
    assert_eq!(
        status, 200,
        "ListApplications: expected 200, got {status} with {listed:?}"
    );
    let placed = listed["items"]
        .as_array()
        .and_then(|items| {
            items
                .iter()
                .find(|application| application["name"].as_str() == Some("billing"))
        })
        .cloned()
        .unwrap_or_else(|| panic!("the import's application is not listed: {listed:?}"));
    assert_eq!(
        placed["waveID"].as_str(),
        created["waveID"].as_str(),
        "the application sits in the wave its row named, got {placed:?}"
    );
}
