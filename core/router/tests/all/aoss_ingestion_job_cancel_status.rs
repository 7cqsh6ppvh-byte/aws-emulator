// SPDX-License-Identifier: CC0-1.0

//! What an OpenSearch Serverless ingestion job's STATUS admits of a `CancelIngestionJob`, on
//! the assembled emulator, where the job's Amazon S3 source is the Amazon S3 this emulator
//! serves.
//!
//! RULE: a cancel of an ingestion job is accepted only while the job stands in one of the
//! statuses a cancel resolves — `ACTIVE`, `CREATE_FAILED` or `CANCEL_FAILED` — where it
//! answers the job's identity and the cancellation status the job is now in and the job
//! settles at `CANCELLED`; in every other status the call is refused as a conflict, with one
//! fixed sentence naming that same list, and the refusal changes nothing: a later read and a
//! later listing report the job exactly as it stood, statistics included.
//!
//! The rows span the statuses a job of this emulator reaches: `ACTIVE` (the accepted cancel),
//! and `COMPLETED`, `FAILED` and `CANCELLED` (the refused ones). A job reaches `COMPLETED`
//! only by reading the objects of a real source and `FAILED` only on a source the object
//! store itself answers for, so the suite needs Amazon S3 mounted beside the service and
//! lives in the cross-service target.
//!
//! What the sibling suites pin and this one does not repeat: what an ingestion READS and the
//! documents it indexes (`core/router/tests/all/aoss_ingestion_from_amazon_s3.rs`), and the
//! control plane of these resources
//! (`services/service-com-amazonaws-opensearchserverless-opensearchserverless/tests/all/\
//! ingestion_resources.rs`).
//!
//! Every wait is a poll for the CONDITION, bounded by how many times it LOOKS; nothing here
//! asserts how long a step took.

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every call of this suite is signed for.
const REGION: &str = "us-east-1";

/// The HTTP status aoss answers every modelled client error with: it speaks `awsJson1_0`,
/// where the body's `__type` is what a client discriminates an error by.
const CLIENT_ERROR: u16 = 400;

/// How many times a read looks again for work the clock or the ingestion owes, and how long
/// one look waits. The deadline is generous — a host running every suite of this workspace at
/// once is far slower than one running this file alone — while one look is short, so a
/// transient status is seen while it lasts.
const SETTLE_ATTEMPTS: usize = 2_000;
const SETTLE_PAUSE: Duration = Duration::from_millis(5);

/// The `IngestionJobStatus` members this suite drives a job into
/// (`smithy_query(query="shape", shape="IngestionJobStatus")` -> `values`).
const ACTIVE: &str = "ACTIVE";
const COMPLETED: &str = "COMPLETED";
const FAILED: &str = "FAILED";
const CANCELLING: &str = "CANCELLING";
const CANCELLED: &str = "CANCELLED";

/// How this service refuses a cancel the job's status does not admit: one fixed sentence
/// naming the statuses a cancel IS accepted in, with no part of it taken from the request or
/// from the job.
const NOT_CANCELLABLE: &str = "Ingestion job cannot be cancelled because it is not in \
     ACTIVE, CREATE_FAILED, or CANCEL_FAILED status.";

/// The emulator as it is ASSEMBLED, on one engine: the ingestion's own calls are dispatched
/// back into this same router, so the bucket it reads is the one this suite writes to.
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = aws_emulator_router::build_router(engine);
    router.set_request_authentication(false);
    router
}

/// A SigV4 `Authorization` header whose credential scope names `service`, which is what
/// routes the request. The signature is never checked: request authentication is off.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDTEST/20260101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host, Signature=not-verified"
    )
}

/// One OpenSearch Serverless control-plane call over the `awsJson1_0` wire its model
/// declares: the HTTP status, the error code the body names and the parsed answer.
async fn aoss(router: &MultiServiceRouter, operation: &str, body: Value) -> (u16, String, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("aoss.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.0")
        .header("x-amz-target", format!("OpenSearchServerless.{operation}"))
        .header("authorization", authorization("aoss"))
        .body(Bytes::from(
            serde_json::to_vec(&body).expect("the request body serializes"),
        ))
        .expect("a well-formed control-plane request");
    let response = Box::pin(router.dispatch(request)).await;
    let status = response.status().as_u16();
    let parsed: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    let code = parsed
        .get("__type")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .rsplit('#')
        .next()
        .unwrap_or_default()
        .to_string();
    (status, code, parsed)
}

/// [`aoss`], asserting the call was accepted.
async fn aoss_ok(router: &MultiServiceRouter, case: &str, operation: &str, body: Value) -> Value {
    let (status, code, answer) = aoss(router, operation, body).await;
    assert_eq!(
        status, 200,
        "case {case}: expected 200 from {operation}, got {status} {code} with {answer}"
    );
    answer
}

/// Dispatch one request against Amazon S3's REST surface, path-style.
async fn s3(router: &MultiServiceRouter, method: &str, path: &str, body: &str) -> (u16, String) {
    let host = format!("s3.{REGION}.amazonaws.com");
    let request = http::Request::builder()
        .method(method)
        .uri(format!("https://{host}{path}"))
        .header("host", host)
        .header("authorization", authorization("s3"))
        .header("content-type", "application/octet-stream")
        .body(Bytes::from(body.to_owned()))
        .expect("a well-formed request");
    let response = Box::pin(router.dispatch(request)).await;
    (
        response.status().as_u16(),
        String::from_utf8_lossy(response.body()).into_owned(),
    )
}

/// `PUT /<bucket>` — `CreateBucket`.
async fn given_bucket(router: &MultiServiceRouter, bucket: &str) {
    let (status, answered) = s3(router, "PUT", &format!("/{bucket}"), "").await;
    assert_eq!(
        status, 200,
        "setup CreateBucket({bucket}): expected 200, got {status} with {answered}"
    );
}

/// `PUT /<bucket>/<key>` — `PutObject`.
async fn put_object(router: &MultiServiceRouter, bucket: &str, key: &str, body: &str) {
    let (status, answered) = s3(router, "PUT", &format!("/{bucket}/{key}"), body).await;
    assert_eq!(
        status, 200,
        "setup PutObject({bucket}, {key}): expected 200, got {status} with {answered}"
    );
}

/// The value at a dotted path of a JSON document, or `Value::Null` where there is none.
fn at(document: &Value, path: &str) -> Value {
    let mut here = document;
    for segment in path.split('.') {
        match here.get(segment) {
            Some(next) => here = next,
            None => return Value::Null,
        }
    }
    here.clone()
}

/// The string at a dotted path, or the empty string.
fn text(document: &Value, path: &str) -> String {
    at(document, path).as_str().unwrap_or_default().to_string()
}

/// An `encryption` security policy for every collection, which a collection cannot be created
/// without.
async fn encrypt_collections(router: &MultiServiceRouter) {
    aoss_ok(
        router,
        "the encryption policy",
        "CreateSecurityPolicy",
        json!({
            "type": "encryption",
            "name": "enc-every-collection",
            "policy": json!({
                "Rules": [{ "ResourceType": "collection", "Resource": ["collection/*"] }],
                "AWSOwnedKey": true,
            })
            .to_string(),
        }),
    )
    .await;
}

/// Create a collection and poll until it reports `ACTIVE`, answering its id.
async fn active_collection(router: &MultiServiceRouter, name: &str) -> String {
    let created = aoss_ok(
        router,
        "the collection",
        "CreateCollection",
        json!({ "name": name, "type": "SEARCH" }),
    )
    .await;
    let id = text(&created, "createCollectionDetail.id");
    for _ in 0..SETTLE_ATTEMPTS {
        let read = aoss_ok(
            router,
            "the collection read",
            "BatchGetCollection",
            json!({ "ids": [&id] }),
        )
        .await;
        let status = at(&read, "collectionDetails")
            .as_array()
            .and_then(|details| details.first())
            .map(|detail| text(detail, "status"))
            .unwrap_or_default();
        if status == ACTIVE {
            return id;
        }
        tokio::time::sleep(SETTLE_PAUSE).await;
    }
    panic!("setup: the collection {name} never reached ACTIVE");
}

/// Create the index an ingestion writes its documents into.
async fn given_index(router: &MultiServiceRouter, collection: &str, index: &str) {
    aoss_ok(
        router,
        "the index",
        "CreateIndex",
        json!({
            "id": collection,
            "indexName": index,
            "indexSchema": { "mappings": { "properties": { "sku": { "type": "keyword" } } } },
        }),
    )
    .await;
}

/// Start one bulk ingestion job over `source`, answering its minted id.
async fn given_job(
    router: &MultiServiceRouter,
    collection: &str,
    name: &str,
    source: Value,
) -> String {
    let created = aoss_ok(
        router,
        name,
        "CreateIngestionJob",
        json!({
            "collectionId": collection,
            "ingestionJobName": name,
            "indexName": "orders",
            "source": source,
        }),
    )
    .await;
    text(&created, "ingestionJobDetail.ingestionJobId")
}

/// The `ingestionJobDetail` the job `(collection, id)` addresses reads back as.
async fn job_detail(router: &MultiServiceRouter, collection: &str, id: &str) -> Value {
    let read = aoss_ok(
        router,
        "the job read",
        "GetIngestionJob",
        json!({ "collectionId": collection, "ingestionJobId": id }),
    )
    .await;
    at(&read, "ingestionJobDetail")
}

/// Poll `GetIngestionJob` until the job reports one of `wanted`, answering that detail.
async fn await_job_status(
    router: &MultiServiceRouter,
    collection: &str,
    id: &str,
    wanted: &[&str],
) -> Value {
    for _ in 0..SETTLE_ATTEMPTS {
        let detail = job_detail(router, collection, id).await;
        if wanted.contains(&text(&detail, "status").as_str()) {
            return detail;
        }
        tokio::time::sleep(SETTLE_PAUSE).await;
    }
    panic!("the job {id} never reported one of {wanted:?}");
}

/// Cancel the job `(collection, id)` addresses.
async fn cancel(router: &MultiServiceRouter, collection: &str, id: &str) -> (u16, String, Value) {
    aoss(
        router,
        "CancelIngestionJob",
        json!({ "collectionId": collection, "ingestionJobId": id }),
    )
    .await
}

/// Assert that the cancel of the job `(collection, id)` addresses is refused as the conflict
/// its status owes, and that the refusal left the job exactly as `before` reported it.
async fn assert_refused(router: &MultiServiceRouter, case: &str, collection: &str, id: &str) {
    let before = job_detail(router, collection, id).await;
    let (status, code, answer) = cancel(router, collection, id).await;
    assert_eq!(
        (status, code.as_str()),
        (CLIENT_ERROR, "ConflictException"),
        "case {case}: a cancel the job's status does not admit must be refused as a conflict, \
         got {status} {code} with {answer}"
    );
    assert_eq!(
        text(&answer, "message"),
        NOT_CANCELLABLE,
        "case {case}: the refusal must be worded as this service words it, got {answer}"
    );

    // The refused cancel is a NO-OP: the job stands as it did, statistics included, and the
    // listing still holds it exactly once.
    let after = job_detail(router, collection, id).await;
    assert_eq!(
        (
            text(&after, "status"),
            at(&after, "statistics"),
            at(&after, "revision"),
        ),
        (
            text(&before, "status"),
            at(&before, "statistics"),
            at(&before, "revision"),
        ),
        "case {case}: the refusal must change nothing about the job, got {after} after \
         {before}"
    );
    let listed = aoss_ok(
        router,
        case,
        "ListIngestionJobs",
        json!({ "collectionId": collection }),
    )
    .await;
    let rows: Vec<Value> = at(&listed, "ingestionJobSummaries")
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|row| text(row, "ingestionJobId") == id)
        .collect();
    assert_eq!(
        rows.len(),
        1,
        "case {case}: the listing must hold the job exactly once, got {listed}"
    );
    assert_eq!(
        text(&rows[0], "status"),
        text(&after, "status"),
        "case {case}: the listed row must report the status the job stands in, got {listed}"
    );
}

#[tokio::test]
async fn a_cancel_is_accepted_only_while_the_job_is_in_a_status_a_cancel_resolves() {
    let router = build_router();
    encrypt_collections(&router).await;
    let collection = active_collection(&router, "cancel-status").await;
    given_index(&router, &collection, "orders").await;

    let bucket = "aoss-cancel-status-source";
    given_bucket(&router, bucket).await;
    put_object(&router, bucket, "catalog/items.json", r#"{"sku":"alpha"}"#).await;

    // Row 1 — COMPLETED: the job read the one object under its prefix and finished, so there
    // is no ingestion a cancel could stop.
    let completed = given_job(
        &router,
        &collection,
        "completed-job",
        json!({ "s3": { "bucket": bucket, "keyPrefix": "catalog/" } }),
    )
    .await;
    let detail = await_job_status(&router, &collection, &completed, &[COMPLETED, FAILED]).await;
    assert_eq!(
        text(&detail, "status"),
        COMPLETED,
        "case the completed job: a job that read its source completes, got {detail}"
    );
    assert_eq!(
        (
            at(&detail, "statistics.s3.objectsIngested"),
            at(&detail, "statistics.s3.objectsFailed"),
        ),
        (json!(1), json!(0)),
        "case the completed job: it must account for the one object under its prefix, got \
         {detail}"
    );
    assert_refused(&router, "the completed job", &collection, &completed).await;

    // Row 2 — FAILED: the object store itself answers that it holds no bucket there, so the
    // job fails terminally and a cancel has nothing to stop either.
    let failed = given_job(
        &router,
        &collection,
        "failed-job",
        json!({ "s3": { "bucket": "aoss-no-such-cancel-source" } }),
    )
    .await;
    let detail = await_job_status(&router, &collection, &failed, &[FAILED, COMPLETED]).await;
    assert_eq!(
        text(&detail, "status"),
        FAILED,
        "case the failed job: a job whose source cannot be read fails terminally, got {detail}"
    );
    assert_refused(&router, "the failed job", &collection, &failed).await;

    // Row 3 — ACTIVE: a job that is provisioned and ingesting is the one a cancel IS accepted
    // for, and the job settles at CANCELLED afterwards.
    let ingesting = given_job(
        &router,
        &collection,
        "ingesting-job",
        json!({ "s3": { "bucket": bucket } }),
    )
    .await;
    let detail = await_job_status(&router, &collection, &ingesting, &[ACTIVE]).await;
    assert_eq!(
        text(&detail, "status"),
        ACTIVE,
        "case the ingesting job: the clock must carry a created job to ACTIVE, got {detail}"
    );
    let (status, code, answer) = cancel(&router, &collection, &ingesting).await;
    assert_eq!(
        status, 200,
        "case the ingesting job: its cancel must be accepted, got {status} {code} with {answer}"
    );
    assert_eq!(
        (
            text(&answer, "ingestionJobId"),
            text(&answer, "collectionId"),
            text(&answer, "ingestionJobName"),
        ),
        (
            ingesting.clone(),
            collection.clone(),
            "ingesting-job".to_string()
        ),
        "case the ingesting job: the cancel must answer the job's identity, got {answer}"
    );
    let reported = text(&answer, "status");
    assert!(
        [CANCELLING, CANCELLED].contains(&reported.as_str()),
        "case the ingesting job: an accepted cancel reports a cancellation status, got \
         {reported:?} in {answer}"
    );
    let detail = await_job_status(&router, &collection, &ingesting, &[CANCELLED]).await;
    assert_eq!(
        text(&detail, "status"),
        CANCELLED,
        "case the ingesting job: it must settle at CANCELLED, got {detail}"
    );

    // Row 4 — CANCELLED: the cancellation already happened, so cancelling again is refused
    // exactly as the terminal rows above are.
    assert_refused(&router, "the cancelled job", &collection, &ingesting).await;
}
