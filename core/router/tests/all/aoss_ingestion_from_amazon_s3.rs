// SPDX-License-Identifier: CC0-1.0

//! An OpenSearch Serverless INGESTION reads the objects of its Amazon S3 source and indexes
//! them into the collection's own index — on the assembled emulator, where that source and
//! the queue a stream's notifications arrive on are the Amazon S3 and the Amazon SQS this
//! emulator serves.
//!
//! RULE: an ingestion job is a one-time bulk ingestion and an ingestion stream a continuous
//! one, and both account for exactly the objects they really handled: `objectsDiscovered` is
//! the keys the source listing answered, `objectsIngested` is the objects whose documents the
//! collection's index took, and `objectsFailed` is the rest. An object holds one JSON document
//! or a sequence of them, one per line, and counts as the one object it is either way. A job
//! reaches `COMPLETED` /
//! `INGESTION_COMPLETE` once it has read its source, and `FAILED` with the source failure
//! code the object store ANSWERED when the source cannot be read at all. Every document a
//! count claims is a document a client reads back out of the collection, under the object's
//! own key, with its bytes unchanged.
//!
//! Three crates have to agree for the rule to be worth anything — the ingestion and the
//! collection's REST surface are
//! `service-com-amazonaws-opensearchserverless-opensearchserverless`'s, the objects are
//! Amazon S3's and the notifications Amazon SQS's — so the suite lives in the cross-service
//! target.
//!
//! What the sibling suite pins and this one does not repeat: the CONTROL plane of these
//! resources, its refusals, its paging and its clock-owed statuses
//! (`services/service-com-amazonaws-opensearchserverless-opensearchserverless/tests/all/\
//! ingestion_resources.rs`). Here the rows differ along what the ingestion READS: an object
//! holding a JSON document, an object holding several of them one per line, and one that
//! holds no document at all, a source narrowed by a key prefix and one
//! that is not, a bucket named by name, a bucket the object store holds nothing under, an
//! index the collection already holds and one nobody declared, the
//! objects a stream's one-time initial scan takes in and the object a notification names
//! afterwards.
//!
//! Every wait is a poll for the CONDITION, bounded by how many times it LOOKS; nothing here
//! asserts how long a step took.

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every call of this suite is signed for.
pub(crate) const REGION: &str = "us-east-1";

/// The account every ARN this emulator mints carries.
pub(crate) const ACCOUNT: &str = "000000000000";

/// How many times a read looks again for work the ingestion owes, and how long one look
/// waits. Generous — a host running every suite of this workspace at once is far slower than
/// one running this file alone — while one look is short, so work that is done is seen to be
/// done at once.
const SETTLE_ATTEMPTS: usize = 1_200;
const SETTLE_PAUSE: Duration = Duration::from_millis(25);

/// The emulator as it is ASSEMBLED, on one engine: the ingestion's own calls are dispatched
/// back into this same router, so the bucket it reads and the queue it drains are the ones
/// this suite writes to.
pub(crate) fn build_router() -> MultiServiceRouter {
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

/// One OpenSearch Serverless control-plane call, over the `awsJson1_0` wire its model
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
pub(crate) async fn aoss_ok(
    router: &MultiServiceRouter,
    case: &str,
    operation: &str,
    body: Value,
) -> Value {
    let (status, code, answer) = aoss(router, operation, body).await;
    assert_eq!(
        status, 200,
        "case {case}: expected 200 from {operation}, got {status} {code} with {answer}"
    );
    answer
}

/// One Amazon SQS call (`awsJson1_0`, `AmazonSQS.<Operation>`): the status and the parsed
/// answer.
pub(crate) async fn sqs(router: &MultiServiceRouter, operation: &str, body: Value) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("sqs.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.0")
        .header("x-amz-target", format!("AmazonSQS.{operation}"))
        .header("authorization", authorization("sqs"))
        .body(Bytes::from(body.to_string()))
        .expect("a well-formed request");
    let response = Box::pin(router.dispatch(request)).await;
    let status = response.status().as_u16();
    let parsed: Value = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// Dispatch one request against Amazon S3's REST surface, path-style.
async fn s3(
    router: &MultiServiceRouter,
    method: &str,
    path: &str,
    body: &str,
) -> (u16, String) {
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
pub(crate) async fn given_bucket(router: &MultiServiceRouter, bucket: &str) {
    let (status, answered) = s3(router, "PUT", &format!("/{bucket}"), "").await;
    assert_eq!(
        status, 200,
        "setup CreateBucket({bucket}): expected 200, got {status} with {answered}"
    );
}

/// `PUT /<bucket>/<key>` — `PutObject`.
pub(crate) async fn put_object(router: &MultiServiceRouter, bucket: &str, key: &str, body: &str) {
    let (status, answered) = s3(router, "PUT", &format!("/{bucket}/{key}"), body).await;
    assert_eq!(
        status, 200,
        "setup PutObject({bucket}, {key}): expected 200, got {status} with {answered}"
    );
}

/// The value at a dotted path of a JSON document, or `Value::Null` where there is none.
pub(crate) fn at(document: &Value, path: &str) -> Value {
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
pub(crate) fn text(document: &Value, path: &str) -> String {
    at(document, path).as_str().unwrap_or_default().to_string()
}

/// A `network` security policy admitting public traffic to every collection, without which
/// the collection's endpoint answers nothing — AWS's "Network access for Amazon OpenSearch
/// Serverless": "you must have at least one network policy that applies to a collection in
/// order to access its endpoint".
pub(crate) async fn admit_network_access(router: &MultiServiceRouter) {
    aoss_ok(
        router,
        "the network policy",
        "CreateSecurityPolicy",
        json!({
            "type": "network",
            "name": "net-every-collection",
            "policy": json!({
                "Rules": [{ "ResourceType": "collection", "Resource": ["collection/*"] }],
                "AllowFromPublic": true,
            })
            .to_string(),
        }),
    )
    .await;
}

/// An `encryption` security policy for every collection, which a collection cannot be
/// created without.
pub(crate) async fn encrypt_collections(router: &MultiServiceRouter) {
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

/// Create a collection, poll until it reports `ACTIVE`, and answer its id and the endpoint
/// it publishes.
pub(crate) async fn active_collection(router: &MultiServiceRouter, name: &str) -> (String, String) {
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
        let detail = at(&read, "collectionDetails")
            .as_array()
            .and_then(|details| details.first())
            .cloned()
            .unwrap_or(Value::Null);
        if text(&detail, "status") == "ACTIVE" {
            return (id, text(&detail, "collectionEndpoint"));
        }
        tokio::time::sleep(SETTLE_PAUSE).await;
    }
    panic!("setup: the collection {name} never reached ACTIVE");
}

/// Create the index `index` of the collection `collection`, which is where an ingestion
/// writes its documents.
pub(crate) async fn given_index(router: &MultiServiceRouter, collection: &str, index: &str) {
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

/// The document `id` of the index `index`, read at the address the collection PUBLISHES, the
/// way an OpenSearch client reads one: `GET /<index>/_doc/<id>`, with no `x-amz-target`.
pub(crate) async fn read_document(
    router: &MultiServiceRouter,
    endpoint: &str,
    index: &str,
    id: &str,
) -> (u16, Value) {
    let after_scheme = endpoint
        .strip_prefix("https://")
        .or_else(|| endpoint.strip_prefix("http://"))
        .unwrap_or(endpoint);
    let (authority, prefix) = match after_scheme.find('/') {
        Some(at) => (
            after_scheme[..at].to_string(),
            after_scheme[at..].trim_end_matches('/').to_string(),
        ),
        None => (after_scheme.to_string(), String::new()),
    };
    let request = http::Request::builder()
        .method("GET")
        .uri(format!("{prefix}/{index}/_doc/{id}"))
        .header("host", authority)
        .header("content-type", "application/json")
        .header("authorization", authorization("aoss"))
        .body(Bytes::new())
        .expect("a well-formed data-plane request");
    let response = Box::pin(router.dispatch(request)).await;
    let status = response.status().as_u16();
    let parsed: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, parsed)
}

/// Poll `GetIngestionJob` until the job reports a status in `terminal`, answering the detail
/// that read reported.
pub(crate) async fn await_job_status(
    router: &MultiServiceRouter,
    collection: &str,
    id: &str,
    terminal: &[&str],
) -> Value {
    for _ in 0..SETTLE_ATTEMPTS {
        let read = aoss_ok(
            router,
            "the job read",
            "GetIngestionJob",
            json!({ "collectionId": collection, "ingestionJobId": id }),
        )
        .await;
        let detail = at(&read, "ingestionJobDetail");
        if terminal.contains(&text(&detail, "status").as_str()) {
            return detail;
        }
        tokio::time::sleep(SETTLE_PAUSE).await;
    }
    panic!("the job {id} never reached one of {terminal:?}");
}

/// The statistics a detail reports, as the three counters.
pub(crate) fn counters(detail: &Value) -> (i64, i64, i64) {
    (
        at(detail, "statistics.s3.objectsDiscovered")
            .as_i64()
            .unwrap_or(-1),
        at(detail, "statistics.s3.objectsIngested")
            .as_i64()
            .unwrap_or(-1),
        at(detail, "statistics.s3.objectsFailed")
            .as_i64()
            .unwrap_or(-1),
    )
}

/// The objects one bulk source holds: the key and the body staged under it.
///
/// Three hold a JSON document, which is what an index takes; one holds text that is no JSON
/// document at all, which is the object the ingestion accounts for as failed.
const SOURCE_OBJECTS: [(&str, &str); 4] = [
    ("order-1.json", r#"{"sku":"alpha","quantity":3}"#),
    ("order-2.json", r#"{"sku":"beta","quantity":1}"#),
    ("order-3.json", r#"{"sku":"gamma","quantity":7}"#),
    ("order-4.txt", "this object holds no JSON document"),
];

/// ONE further object of that source, holding NEWLINE-DELIMITED JSON — the form a bulk source
/// writes several documents of one object in — and the documents it holds, in their order.
///
/// The object is ONE object of the source whatever it holds, which is what the statistics
/// count, and its documents are indexed under `<key>:<n>` counted from 1.
const NDJSON_KEY: &str = "order-batch.ndjson";
const NDJSON_DOCUMENTS: [&str; 2] = [
    r#"{"sku":"delta","quantity":2}"#,
    r#"{"sku":"epsilon","quantity":5}"#,
];

#[tokio::test]
async fn a_bulk_ingestion_job_indexes_the_objects_of_its_amazon_s3_source() {
    let router = build_router();
    encrypt_collections(&router).await;
    admit_network_access(&router).await;
    let (collection, endpoint) = active_collection(&router, "bulk-ingested").await;
    given_index(&router, &collection, "orders").await;
    given_index(&router, &collection, "orders-failures").await;

    let bucket = "aoss-bulk-source";
    given_bucket(&router, bucket).await;
    for (key, body) in SOURCE_OBJECTS {
        put_object(&router, bucket, key, body).await;
    }
    let ndjson = format!("{}\n", NDJSON_DOCUMENTS.join("\n"));
    put_object(&router, bucket, NDJSON_KEY, &ndjson).await;

    let created = aoss_ok(
        &router,
        "the bulk job",
        "CreateIngestionJob",
        json!({
            "collectionId": &collection,
            "ingestionJobName": "bulk-job",
            "indexName": "orders",
            "failureIndexName": "orders-failures",
            "source": { "s3": { "bucket": bucket } },
        }),
    )
    .await;
    let id = text(&created, "ingestionJobDetail.ingestionJobId");

    let detail = await_job_status(&router, &collection, &id, &["COMPLETED", "FAILED"]).await;
    assert_eq!(
        (text(&detail, "status"), text(&detail, "state")),
        ("COMPLETED".to_string(), "INGESTION_COMPLETE".to_string()),
        "case the bulk job: a job that read its source completes, got {detail}"
    );
    assert_eq!(
        counters(&detail),
        (5, 4, 1),
        "case the bulk job: it must account for the five objects it listed — the three JSON \
         documents and the newline-delimited one indexed, and the one that is no document at \
         all — got {detail}"
    );
    assert!(
        at(&detail, "failureReasons").is_null(),
        "case the bulk job: an object it could not ingest is not a failure of the job, got \
         {detail}"
    );

    // Every document a count claims is a document a client reads back out of the
    // collection, under the object's own key, with its source unchanged.
    for (key, body) in SOURCE_OBJECTS {
        let (status, answer) = read_document(&router, &endpoint, "orders", key).await;
        let staged: Value = serde_json::from_str(body).unwrap_or(Value::Null);
        if staged.is_object() {
            assert_eq!(
                status, 200,
                "case the document of {key}: expected the collection to serve it, got \
                 {status} with {answer}"
            );
            assert_eq!(
                at(&answer, "_source"),
                staged,
                "case the document of {key}: its source must be the object's own bytes, got \
                 {answer}"
            );
        } else {
            assert_eq!(
                status, 404,
                "case the document of {key}: an object that is no JSON document is indexed \
                 nowhere, got {status} with {answer}"
            );
        }
    }

    // ... and each document of the newline-delimited object is read back under its own
    // position in that object, with its source unchanged.
    for (position, body) in NDJSON_DOCUMENTS.iter().enumerate() {
        let id = format!("{NDJSON_KEY}:{}", position + 1);
        let (status, answer) = read_document(&router, &endpoint, "orders", &id).await;
        assert_eq!(
            status, 200,
            "case the document {id}: expected the collection to serve it, got {status} with \
             {answer}"
        );
        assert_eq!(
            at(&answer, "_source"),
            serde_json::from_str::<Value>(body).expect("the staged line is a JSON document"),
            "case the document {id}: its source must be the line's own bytes, got {answer}"
        );
    }
    let (status, answer) = read_document(&router, &endpoint, "orders", NDJSON_KEY).await;
    assert_eq!(
        status, 404,
        "case the newline-delimited object's own key: it holds the documents of the object, \
         not a document of its own, got {status} with {answer}"
    );

    // ... and the object that failed is recorded in the failure index the request named,
    // under its own key.
    let (status, answer) = read_document(&router, &endpoint, "orders-failures", "order-4.txt")
        .await;
    assert_eq!(
        status, 200,
        "case the failure record: the failure index must hold the object that failed, got \
         {status} with {answer}"
    );
    assert_eq!(
        at(&answer, "_source.objectKey"),
        json!("order-4.txt"),
        "case the failure record: it must name the object it is about, got {answer}"
    );
    assert_eq!(
        at(&answer, "_source.bucket"),
        json!(bucket),
        "case the failure record: it must name the bucket the object is in, got {answer}"
    );
}

#[tokio::test]
async fn a_bulk_ingestion_job_writes_into_an_index_nobody_declared() {
    let router = build_router();
    encrypt_collections(&router).await;
    admit_network_access(&router).await;
    let (collection, endpoint) = active_collection(&router, "undeclared-index").await;
    // No `CreateIndex` here: the index the job names is one the collection does not hold, and
    // a write to such an index is what creates it.

    let bucket = "aoss-undeclared-source";
    given_bucket(&router, bucket).await;
    put_object(&router, bucket, "order-9.json", r#"{"sku":"omega"}"#).await;

    let created = aoss_ok(
        &router,
        "the job over an undeclared index",
        "CreateIngestionJob",
        json!({
            "collectionId": &collection,
            "ingestionJobName": "undeclared-index-job",
            "indexName": "arrivals",
            "source": { "s3": { "bucket": bucket } },
        }),
    )
    .await;
    let id = text(&created, "ingestionJobDetail.ingestionJobId");

    let detail = await_job_status(&router, &collection, &id, &["COMPLETED", "FAILED"]).await;
    assert_eq!(
        text(&detail, "status"),
        "COMPLETED",
        "case the undeclared index: the job must complete, got {detail}"
    );
    assert_eq!(
        counters(&detail),
        (1, 1, 0),
        "case the undeclared index: the one object it listed must be ingested, not dropped, \
         got {detail}"
    );

    // The index the write created is the index a client reads the document out of, and the
    // control plane reports it beside the ones a caller declared.
    let (status, answer) = read_document(&router, &endpoint, "arrivals", "order-9.json").await;
    assert_eq!(
        status, 200,
        "case the undeclared index: the collection must serve the ingested document, got \
         {status} with {answer}"
    );
    assert_eq!(
        at(&answer, "_source"),
        json!({ "sku": "omega" }),
        "case the undeclared index: the document's source must be the object's own bytes, got \
         {answer}"
    );
    let (status, code, read) = aoss(
        &router,
        "GetIndex",
        json!({ "id": &collection, "indexName": "arrivals" }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case the undeclared index: the control plane must report the index the write \
         created, got {status} {code} with {read}"
    );
}

#[tokio::test]
async fn a_key_prefix_narrows_what_a_bulk_ingestion_job_reads() {
    let router = build_router();
    encrypt_collections(&router).await;
    admit_network_access(&router).await;
    let (collection, endpoint) = active_collection(&router, "prefix-ingested").await;
    given_index(&router, &collection, "orders").await;

    let bucket = "aoss-prefix-source";
    given_bucket(&router, bucket).await;
    // Two objects under one prefix, one under another: the prefix is what decides which of
    // them the ingestion lists at all.
    put_object(&router, bucket, "eu.json", r#"{"sku":"eu-1"}"#).await;
    put_object(&router, bucket, "eu-2.json", r#"{"sku":"eu-2"}"#).await;
    put_object(&router, bucket, "us.json", r#"{"sku":"us-1"}"#).await;

    let created = aoss_ok(
        &router,
        "the prefixed job",
        "CreateIngestionJob",
        json!({
            "collectionId": &collection,
            "ingestionJobName": "prefixed-job",
            "indexName": "orders",
            "source": { "s3": { "bucket": bucket, "keyPrefix": "eu" } },
        }),
    )
    .await;
    let id = text(&created, "ingestionJobDetail.ingestionJobId");

    let detail = await_job_status(&router, &collection, &id, &["COMPLETED", "FAILED"]).await;
    assert_eq!(
        text(&detail, "status"),
        "COMPLETED",
        "case the prefixed job: it must complete, got {detail}"
    );
    assert_eq!(
        counters(&detail),
        (2, 2, 0),
        "case the prefixed job: the prefix must narrow the listing to the two objects under \
         it, got {detail}"
    );

    // The object outside the prefix was never read, so the index holds no document for it.
    for (key, expected) in [("eu.json", 200), ("eu-2.json", 200), ("us.json", 404)] {
        let (status, answer) = read_document(&router, &endpoint, "orders", key).await;
        assert_eq!(
            status, expected,
            "case the document of {key}: expected {expected}, got {status} with {answer}"
        );
    }
}

#[tokio::test]
async fn a_source_the_object_store_holds_nothing_under_fails_the_job_with_its_own_code() {
    let router = build_router();
    encrypt_collections(&router).await;
    let (collection, _) = active_collection(&router, "absent-source").await;
    given_index(&router, &collection, "orders").await;

    // No bucket is created under this name, so Amazon S3 ANSWERS the listing by saying it
    // holds no bucket there — which is what the job's failure reason reports.
    let created = aoss_ok(
        &router,
        "the job over an absent source",
        "CreateIngestionJob",
        json!({
            "collectionId": &collection,
            "ingestionJobName": "absent-source-job",
            "indexName": "orders",
            "source": { "s3": { "bucket": "aoss-no-such-source-bucket" } },
        }),
    )
    .await;
    let id = text(&created, "ingestionJobDetail.ingestionJobId");

    let detail = await_job_status(&router, &collection, &id, &["COMPLETED", "FAILED"]).await;
    assert_eq!(
        (text(&detail, "status"), text(&detail, "state")),
        ("FAILED".to_string(), "FAILED".to_string()),
        "case the absent source: a job whose source cannot be read fails terminally, got \
         {detail}"
    );
    assert_eq!(
        at(&detail, "failureReasons")
            .as_array()
            .and_then(|reasons| reasons.first())
            .map(|reason| text(reason, "code"))
            .unwrap_or_default(),
        "SOURCE_RESOURCE_NOT_FOUND",
        "case the absent source: the failure code must be the one the object store's own \
         answer establishes, got {detail}"
    );
    assert_eq!(
        counters(&detail),
        (0, 0, 0),
        "case the absent source: a job that read nothing counts nothing, got {detail}"
    );
}

#[tokio::test]
async fn an_ingestion_stream_takes_in_its_initial_scan_and_then_its_notifications() {
    let router = build_router();
    encrypt_collections(&router).await;
    admit_network_access(&router).await;
    let (collection, endpoint) = active_collection(&router, "stream-ingested").await;
    given_index(&router, &collection, "events").await;

    let bucket = "aoss-stream-source";
    given_bucket(&router, bucket).await;
    put_object(&router, bucket, "event-1.json", r#"{"sku":"staged-1"}"#).await;
    put_object(&router, bucket, "event-2.json", r#"{"sku":"staged-2"}"#).await;

    let (status, created) = sqs(
        &router,
        "CreateQueue",
        json!({ "QueueName": "aoss-stream-events" }),
    )
    .await;
    assert_eq!(
        status, 200,
        "setup CreateQueue: expected 200, got {status} with {created}"
    );
    let queue_url = text(&created, "QueueUrl");
    assert!(
        !queue_url.is_empty(),
        "setup CreateQueue: it must report a QueueUrl, got {created}"
    );
    let queue_arn = format!("arn:aws:sqs:{REGION}:{ACCOUNT}:aoss-stream-events");

    let created = aoss_ok(
        &router,
        "the stream",
        "CreateIngestionStream",
        json!({
            "collectionId": &collection,
            "ingestionStreamName": "event-stream",
            "indexName": "events",
            "roleArn": format!("arn:aws:iam::{ACCOUNT}:role/OpenSearchIngestionRole"),
            "source": {
                "s3": {
                    "sqsArn": &queue_arn,
                    "buckets": [{ "bucket": bucket, "initialScan": "ENABLED" }],
                },
            },
        }),
    )
    .await;
    let id = text(&created, "ingestionStreamDetail.ingestionStreamId");

    // The one-time scan of the objects the bucket ALREADY holds, which `initialScan`
    // ENABLED asks for.
    let detail = await_stream_ingested(&router, &collection, &id, 2).await;
    assert_eq!(
        (text(&detail, "status"), text(&detail, "state")),
        ("ACTIVE".to_string(), "INGESTION_IN_PROGRESS".to_string()),
        "case the initial scan: a provisioned stream is active and ingesting, got {detail}"
    );
    assert_eq!(
        counters(&detail),
        (2, 2, 0),
        "case the initial scan: it must account for the two objects the bucket held, got \
         {detail}"
    );
    for key in ["event-1.json", "event-2.json"] {
        let (status, answer) = read_document(&router, &endpoint, "events", key).await;
        assert_eq!(
            status, 200,
            "case the scanned document of {key}: expected the collection to serve it, got \
             {status} with {answer}"
        );
    }

    // ... and then the notifications: a new object, and the Amazon S3 event notification
    // that names it delivered to the stream's queue.
    put_object(&router, bucket, "event-3.json", r#"{"sku":"notified-3"}"#).await;
    let notification = json!({
        "Records": [{
            "eventName": "ObjectCreated:Put",
            "s3": {
                "bucket": { "name": bucket },
                "object": { "key": "event-3.json" },
            },
        }],
    });
    let (status, sent) = sqs(
        &router,
        "SendMessage",
        json!({ "QueueUrl": &queue_url, "MessageBody": notification.to_string() }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case the notification: expected SendMessage accepted, got {status} with {sent}"
    );

    let detail = await_stream_ingested(&router, &collection, &id, 3).await;
    assert_eq!(
        counters(&detail),
        (3, 3, 0),
        "case the notified object: the stream must account for it beside the scanned ones, \
         got {detail}"
    );
    let (status, answer) = read_document(&router, &endpoint, "events", "event-3.json").await;
    assert_eq!(
        status, 200,
        "case the notified document: expected the collection to serve it, got {status} with \
         {answer}"
    );
    assert_eq!(
        at(&answer, "_source"),
        json!({ "sku": "notified-3" }),
        "case the notified document: its source must be the object's own bytes, got {answer}"
    );

    // The notification was taken OFF the queue: a consumer that has processed a message
    // deletes it, so nothing is left to deliver again.
    for _ in 0..SETTLE_ATTEMPTS {
        let (status, read) = sqs(
            &router,
            "GetQueueAttributes",
            json!({
                "QueueUrl": &queue_url,
                "AttributeNames": ["ApproximateNumberOfMessages"],
            }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case the drained queue: expected 200, got {status} with {read}"
        );
        if text(&read, "Attributes.ApproximateNumberOfMessages") == "0" {
            return;
        }
        tokio::time::sleep(SETTLE_PAUSE).await;
    }
    panic!("case the drained queue: the notification was never taken off the queue");
}

/// Poll `GetIngestionStream` until the stream reports at least `ingested` objects ingested,
/// answering the detail that read reported.
pub(crate) async fn await_stream_ingested(
    router: &MultiServiceRouter,
    collection: &str,
    id: &str,
    ingested: i64,
) -> Value {
    for _ in 0..SETTLE_ATTEMPTS {
        let read = aoss_ok(
            router,
            "the stream read",
            "GetIngestionStream",
            json!({ "collectionId": collection, "ingestionStreamId": id }),
        )
        .await;
        let detail = at(&read, "ingestionStreamDetail");
        if counters(&detail).1 >= ingested {
            return detail;
        }
        tokio::time::sleep(SETTLE_PAUSE).await;
    }
    panic!("the stream {id} never reported {ingested} ingested objects");
}
