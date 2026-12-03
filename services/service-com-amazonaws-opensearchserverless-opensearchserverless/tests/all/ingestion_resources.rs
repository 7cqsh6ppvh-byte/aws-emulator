// SPDX-License-Identifier: CC0-1.0

//! The ingestion resources of a collection — the one-time bulk `IngestionJob` and the
//! continuous `IngestionStream` — over their CONTROL plane, end to end over the wire.
//!
//! Every case drives the real request path — `MultiServiceRouter::dispatch` with `POST /`,
//! `X-Amz-Target: OpenSearchServerless.<Operation>` and an `awsJson1_0` body — through the
//! harness `collection_lifecycle` owns, so the boundary validator, the protocol codec and
//! the handler all take part exactly as they do for an SDK client.
//!
//! The rules under test:
//!
//! 1. an ingestion resource is a CHILD of one collection, addressed by the pair
//!    (`collectionId`, its own minted id): a create stores the members the request named
//!    under a minted id and an ARN derived from the collection and that id, every later read
//!    reports that stored record, and a pair naming another collection — or an id nothing
//!    holds, or a collection nothing holds — addresses no resource at all;
//! 2. the name of an ingestion resource identifies it within its collection, so the same
//!    name is free in another collection and taken in its own; a replayed `clientToken`
//!    answers the resource the first call created instead of a second one;
//! 3. the status a create answers with is a TRANSIENT one the clock moves on
//!    (`CREATING`), and a write the resource's status does not admit is refused rather
//!    than applied: a cancel of a job that has already stopped, a delete of a stream that
//!    is no longer there;
//! 4. a listing reports the resources of ONE collection, in one stable order that
//!    `maxResults` and `nextToken` are a window on.
//!
//! What the ingestion itself does with the objects of its source needs an Amazon S3 and an
//! Amazon SQS to be mounted beside this service, so it is pinned in the cross-service suite
//! `core/router/tests/all/aoss_ingestion_from_amazon_s3.rs`. Here the rows span what the
//! CONTROL plane generalises over: both resource kinds, `failureIndexName` and `tags`
//! present as well as absent, a bucket named by name and by ARN, a key prefix present and
//! absent, every `InitialScan` member plus the omitted case, one bucket up to the published
//! maximum of five, two collections side by side, and page bounds from one to past the
//! stored count.
//!
//! Every wait is a poll for the CONDITION, bounded by how many times it LOOKS; nothing here
//! asserts how long a step took.

use std::time::Duration;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::collection_lifecycle::{at, call, emulator, text, ACCOUNT, CLIENT_ERROR};

/// The region every call of this suite is signed for, which is the region the ARNs below
/// carry.
const REGION: &str = "us-east-1";

/// How many times a read looks again for a transition the clock owes, and how long one look
/// waits. Generous for the few hundred milliseconds such a transition is owed in — a host
/// running every suite of this workspace at once is far slower than one running this file
/// alone — while one look is short, so a transition that has fallen due is seen at once.
const SETTLE_ATTEMPTS: usize = 400;
const SETTLE_PAUSE: Duration = Duration::from_millis(25);

/// The `IngestionStreamStatus` / `IngestionJobStatus` member a create answers with, and the
/// `IngestionState` beside it (`smithy_query(query="shape",
/// shape="IngestionStreamStatus,IngestionJobStatus,IngestionState")`).
const CREATING: &str = "CREATING";
const STARTING: &str = "STARTING";

/// The settled `IngestionStreamStatus` a stream reaches on its own, and the
/// `IngestionJobStatus` members a cancelled job passes through.
const ACTIVE: &str = "ACTIVE";
const DELETING: &str = "DELETING";
const CANCELLING: &str = "CANCELLING";
const CANCELLED: &str = "CANCELLED";

/// Every `InitialScan` member, from the model's own value list
/// (`smithy_query(query="shape", shape="InitialScan")` -> `values`).
const INITIAL_SCANS: [&str; 2] = ["ENABLED", "DISABLED"];

/// How this service refuses a cancel the job's status does not admit: one fixed sentence
/// naming the statuses a cancel IS accepted in, with nothing taken from the request or from
/// the job.
const NOT_CANCELLABLE: &str = "Ingestion job cannot be cancelled because it is not in \
     ACTIVE, CREATE_FAILED, or CANCEL_FAILED status.";

/// The most buckets one ingestion stream's Amazon S3 source carries, from
/// `IngestionStreamS3Source$buckets`' own `@length(max: 5)`.
const MAX_STREAM_BUCKETS: usize = 5;

/// An IAM role ARN of the form `CreateIngestionStreamRequest$roleArn` states
/// (`^arn:aws:iam::\d{12}:role/.+$`).
fn role_arn() -> String {
    format!("arn:aws:iam::{ACCOUNT}:role/OpenSearchIngestionRole")
}

/// A queue ARN of the form `IngestionStreamS3Source$sqsArn` states
/// (`^arn:aws:sqs:[a-z0-9-]+:\d{12}:.+$`).
fn queue_arn(name: &str) -> String {
    format!("arn:aws:sqs:{REGION}:{ACCOUNT}:{name}")
}

/// Create a collection and poll until it reports `ACTIVE`, answering its id.
///
/// A collection's encryption setting has to come from somewhere, and these cases are not
/// about encryption, so each carries the AWS-owned key.
async fn active_collection(router: &MultiServiceRouter, name: &str) -> String {
    let (status, code, answer) = call(
        router,
        "CreateCollection",
        json!({ "name": name, "encryptionConfig": { "aWSOwnedKey": true } }),
    )
    .await;
    assert_eq!(
        status, 200,
        "setup CreateCollection({name}): expected 200, got {status} {code} with {answer}"
    );
    let id = text(&answer, "createCollectionDetail.id");
    for _ in 0..SETTLE_ATTEMPTS {
        let (status, code, answer) =
            call(router, "BatchGetCollection", json!({ "ids": [&id] })).await;
        assert_eq!(
            status, 200,
            "setup BatchGetCollection({id}): expected 200, got {status} {code} with {answer}"
        );
        let detail = at(&answer, "collectionDetails")
            .as_array()
            .and_then(|details| details.first())
            .cloned()
            .unwrap_or(Value::Null);
        if text(&detail, "status") == "ACTIVE" {
            return id;
        }
        tokio::time::sleep(SETTLE_PAUSE).await;
    }
    panic!("setup: the collection {name} never reached ACTIVE");
}

/// True when `id` satisfies `IngestionStreamId`'s and `IngestionJobId`'s own
/// `@length(min: 20, max: 64)` with `^[a-z0-9]+$`.
fn is_ingestion_id(id: &str) -> bool {
    (20..=64).contains(&id.len())
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
}

/// The `IngestionStreamSource` a stream of `buckets` reads, with `sqs` naming the queue its
/// notifications arrive on.
fn stream_source(queue: &str, buckets: &[Value]) -> Value {
    json!({ "s3": { "sqsArn": queue_arn(queue), "buckets": buckets } })
}

/// One stream-create case: the request it sends and what makes it different from its
/// siblings.
struct StreamCase {
    case: &'static str,
    name: &'static str,
    request: Value,
}

/// The stream-create cases, spanning what rule 1 generalises over.
fn stream_cases(collection_id: &str) -> Vec<StreamCase> {
    // The published maximum number of buckets, each named differently, so the longest
    // source the model admits is one of the rows.
    let every_bucket: Vec<Value> = (0..MAX_STREAM_BUCKETS)
        .map(|index| {
            json!({
                "bucket": format!("ingest-bucket-{index}"),
                "initialScan": INITIAL_SCANS[index % INITIAL_SCANS.len()],
            })
        })
        .collect();
    vec![
        StreamCase {
            case: "one bucket, nothing optional named",
            name: "stream-minimal",
            request: json!({
                "collectionId": collection_id,
                "ingestionStreamName": "stream-minimal",
                "indexName": "orders",
                "roleArn": role_arn(),
                "source": stream_source("minimal-queue", &[json!({ "bucket": "minimal-bucket" })]),
            }),
        },
        StreamCase {
            case: "a failure index, tags, and an initial scan turned on",
            name: "stream-full",
            request: json!({
                "collectionId": collection_id,
                "ingestionStreamName": "stream-full",
                "indexName": "orders.v2",
                "failureIndexName": "orders-failures",
                "roleArn": role_arn(),
                "source": stream_source(
                    "full-queue",
                    &[json!({
                        "bucket": "full-bucket",
                        "bucketOwnerAccountId": ACCOUNT,
                        "initialScan": "ENABLED",
                    })],
                ),
                "tags": [{ "key": "team", "value": "search" }, { "key": "stage", "value": "dev" }],
            }),
        },
        StreamCase {
            case: "a bucket named by ARN, with the initial scan turned off",
            name: "stream-arn-bucket",
            request: json!({
                "collectionId": collection_id,
                "ingestionStreamName": "stream-arn-bucket",
                "indexName": "logs",
                "roleArn": role_arn(),
                "source": stream_source(
                    "arn-queue",
                    &[json!({ "bucket": "arn:aws:s3:::arn-named-bucket", "initialScan": "DISABLED" })],
                ),
            }),
        },
        StreamCase {
            case: "every bucket the source admits",
            name: "stream-many-buckets",
            request: json!({
                "collectionId": collection_id,
                "ingestionStreamName": "stream-many-buckets",
                "indexName": "wide",
                "roleArn": role_arn(),
                "source": stream_source("wide-queue", &every_bucket),
            }),
        },
    ]
}

/// Read the stream `(collection, id)` addresses; answer the status, the error code and the
/// parsed answer.
async fn get_stream(
    router: &MultiServiceRouter,
    collection: &str,
    id: &str,
) -> (u16, String, Value) {
    call(
        router,
        "GetIngestionStream",
        json!({ "collectionId": collection, "ingestionStreamId": id }),
    )
    .await
}

/// Read the job `(collection, id)` addresses.
async fn get_job(router: &MultiServiceRouter, collection: &str, id: &str) -> (u16, String, Value) {
    call(
        router,
        "GetIngestionJob",
        json!({ "collectionId": collection, "ingestionJobId": id }),
    )
    .await
}

// ---------------------------------------------------------------------------
// Rule 1: a create stores the request under a minted id, and every read reports it.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn every_created_ingestion_stream_reads_back_as_the_record_the_create_stored() {
    let router = emulator();
    let collection = active_collection(&router, "ingest-streams").await;

    for StreamCase {
        case,
        name,
        request,
    } in stream_cases(&collection)
    {
        let (status, code, answer) = call(&router, "CreateIngestionStream", request.clone()).await;
        assert_eq!(
            status, 200,
            "case {case}: expected 200, got {status} {code} with {answer}"
        );
        let detail = at(&answer, "ingestionStreamDetail").clone();

        let id = text(&detail, "ingestionStreamId");
        assert!(
            is_ingestion_id(&id),
            "case {case}: the minted id must satisfy IngestionStreamId, got {id:?}"
        );
        assert_eq!(
            text(&detail, "arn"),
            format!(
                "arn:aws:aoss:{REGION}:{ACCOUNT}:collection/{collection}/ingestion-stream/{id}"
            ),
            "case {case}: the ARN must be derived from the collection and the id, got {detail}"
        );
        assert_eq!(
            text(&detail, "collectionId"),
            collection,
            "case {case}: the stream must report the collection it ingests into, got {detail}"
        );
        assert_eq!(
            text(&detail, "ingestionStreamName"),
            name,
            "case {case}: the name must be the one the request named, got {detail}"
        );
        assert_eq!(
            at(&detail, "source"),
            at(&request, "source"),
            "case {case}: the source must round-trip unchanged, got {detail}"
        );
        assert_eq!(
            at(&detail, "roleArn"),
            at(&request, "roleArn"),
            "case {case}: the role must round-trip unchanged, got {detail}"
        );
        assert_eq!(
            at(&detail, "indexName"),
            at(&request, "indexName"),
            "case {case}: the index must round-trip unchanged, got {detail}"
        );
        assert_eq!(
            at(&detail, "failureIndexName"),
            at(&request, "failureIndexName"),
            "case {case}: failureIndexName must be reported exactly when the request named \
             it, got {detail}"
        );
        assert_eq!(
            (text(&detail, "status"), text(&detail, "state")),
            (CREATING.to_string(), STARTING.to_string()),
            "case {case}: a create answers with the transient status and state, got {detail}"
        );
        assert_eq!(
            at(&detail, "statistics"),
            &json!({ "s3": { "objectsDiscovered": 0, "objectsIngested": 0, "objectsFailed": 0 } }),
            "case {case}: a stream that has ingested nothing yet counts nothing, got {detail}"
        );
        assert_eq!(
            at(&detail, "revision").as_i64(),
            Some(1),
            "case {case}: the stored record starts at its first revision, got {detail}"
        );
        assert!(
            at(&detail, "createdAt").as_f64().unwrap_or_default() > 1_600_000_000.0,
            "case {case}: createdAt must be an instant, got {detail}"
        );
        assert_eq!(
            at(&detail, "createdAt"),
            at(&detail, "updatedAt"),
            "case {case}: nothing has moved the record yet, got {detail}"
        );
        assert!(
            at(&detail, "failureReasons").is_null() && at(&detail, "activeAlerts").is_null(),
            "case {case}: a stream that reached no failure carries neither list, got {detail}"
        );

        // The round trip: the read reports the record the create stored, member for member,
        // for every member no later write moves.
        let (status, code, read) = get_stream(&router, &collection, &id).await;
        assert_eq!(
            status, 200,
            "case {case} read back: expected 200, got {status} {code} with {read}"
        );
        let read = at(&read, "ingestionStreamDetail").clone();
        for member in [
            "ingestionStreamId",
            "arn",
            "collectionId",
            "ingestionStreamName",
            "indexName",
            "failureIndexName",
            "source",
            "roleArn",
            "createdAt",
        ] {
            assert_eq!(
                at(&read, member),
                at(&detail, member),
                "case {case} read back: {member} must be what the create reported, got {read}"
            );
        }
    }
}

#[tokio::test]
async fn every_created_ingestion_job_reads_back_as_the_record_the_create_stored() {
    let router = emulator();
    let collection = active_collection(&router, "ingest-jobs").await;

    // (case, name, the `source` the request names, the failure index it names).
    let cases = vec![
        (
            "a bucket and nothing else",
            "job-minimal",
            json!({ "s3": { "bucket": "job-bucket" } }),
            None,
        ),
        (
            "a key prefix, an owner and a failure index",
            "job-prefixed",
            json!({
                "s3": {
                    "bucket": "job-bucket",
                    "bucketOwnerAccountId": ACCOUNT,
                    "keyPrefix": "exports/2026/",
                }
            }),
            Some("job-failures"),
        ),
        (
            "a bucket named by ARN",
            "job-arn-bucket",
            json!({ "s3": { "bucket": "arn:aws:s3:::job-arn-bucket" } }),
            None,
        ),
    ];

    for (case, name, source, failure_index) in cases {
        let mut request = json!({
            "collectionId": &collection,
            "ingestionJobName": name,
            "indexName": "orders",
            "source": source.clone(),
        });
        if let Some(failure_index) = failure_index {
            request["failureIndexName"] = json!(failure_index);
        }
        let (status, code, answer) = call(&router, "CreateIngestionJob", request).await;
        assert_eq!(
            status, 200,
            "case {case}: expected 200, got {status} {code} with {answer}"
        );
        let detail = at(&answer, "ingestionJobDetail").clone();

        let id = text(&detail, "ingestionJobId");
        assert!(
            is_ingestion_id(&id),
            "case {case}: the minted id must satisfy IngestionJobId, got {id:?}"
        );
        assert_eq!(
            text(&detail, "arn"),
            format!("arn:aws:aoss:{REGION}:{ACCOUNT}:collection/{collection}/ingestion-job/{id}"),
            "case {case}: the ARN must be derived from the collection and the id, got {detail}"
        );
        assert_eq!(
            at(&detail, "source"),
            &source,
            "case {case}: the source must round-trip unchanged, got {detail}"
        );
        assert_eq!(
            text(&detail, "failureIndexName"),
            failure_index.unwrap_or_default(),
            "case {case}: failureIndexName must be reported exactly when the request named \
             it, got {detail}"
        );
        assert_eq!(
            (text(&detail, "status"), text(&detail, "state")),
            (CREATING.to_string(), STARTING.to_string()),
            "case {case}: a create answers with the transient status and state, got {detail}"
        );
        assert_eq!(
            at(&detail, "statistics"),
            &json!({ "s3": { "objectsDiscovered": 0, "objectsIngested": 0, "objectsFailed": 0 } }),
            "case {case}: a job that has ingested nothing yet counts nothing, got {detail}"
        );

        let (status, code, read) = get_job(&router, &collection, &id).await;
        assert_eq!(
            status, 200,
            "case {case} read back: expected 200, got {status} {code} with {read}"
        );
        let read = at(&read, "ingestionJobDetail").clone();
        for member in [
            "ingestionJobId",
            "arn",
            "collectionId",
            "ingestionJobName",
            "indexName",
            "failureIndexName",
            "source",
            "createdAt",
        ] {
            assert_eq!(
                at(&read, member),
                at(&detail, member),
                "case {case} read back: {member} must be what the create reported, got {read}"
            );
        }
    }
}

// ---------------------------------------------------------------------------
// Rule 1, continued: the PAIR addresses the resource, and nothing else does.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_pair_that_addresses_no_ingestion_resource_is_refused() {
    let router = emulator();
    let held = active_collection(&router, "ingest-addressing").await;
    let other = active_collection(&router, "ingest-elsewhere").await;

    let (status, code, answer) = call(
        &router,
        "CreateIngestionStream",
        json!({
            "collectionId": &held,
            "ingestionStreamName": "addressed-stream",
            "indexName": "orders",
            "roleArn": role_arn(),
            "source": stream_source("addressed-queue", &[json!({ "bucket": "addressed-bucket" })]),
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "setup: expected the stream accepted, got {status} {code} with {answer}"
    );
    let stream = text(&answer, "ingestionStreamDetail.ingestionStreamId");

    let (status, code, answer) = call(
        &router,
        "CreateIngestionJob",
        json!({
            "collectionId": &held,
            "ingestionJobName": "addressed-job",
            "indexName": "orders",
            "source": { "s3": { "bucket": "addressed-bucket" } },
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "setup: expected the job accepted, got {status} {code} with {answer}"
    );
    let job = text(&answer, "ingestionJobDetail.ingestionJobId");

    // An id of a collection this account does not hold, an id nothing holds, and the right
    // id paired with the WRONG collection: each addresses no resource.
    let unheld_collection = "aaaaaaaaaaaaaaaaaaaa";
    let unheld_resource = "bbbbbbbbbbbbbbbbbbbb";
    let rows = vec![
        (
            "a stream of a collection nothing holds",
            "GetIngestionStream",
            json!({ "collectionId": unheld_collection, "ingestionStreamId": &stream }),
        ),
        (
            "a stream id nothing holds",
            "GetIngestionStream",
            json!({ "collectionId": &held, "ingestionStreamId": unheld_resource }),
        ),
        (
            "a stream id paired with another collection",
            "GetIngestionStream",
            json!({ "collectionId": &other, "ingestionStreamId": &stream }),
        ),
        (
            "a job of a collection nothing holds",
            "GetIngestionJob",
            json!({ "collectionId": unheld_collection, "ingestionJobId": &job }),
        ),
        (
            "a job id nothing holds",
            "GetIngestionJob",
            json!({ "collectionId": &held, "ingestionJobId": unheld_resource }),
        ),
        (
            "a job id paired with another collection",
            "GetIngestionJob",
            json!({ "collectionId": &other, "ingestionJobId": &job }),
        ),
        (
            "a delete of a stream paired with another collection",
            "DeleteIngestionStream",
            json!({ "collectionId": &other, "ingestionStreamId": &stream }),
        ),
        (
            "a cancel of a job paired with another collection",
            "CancelIngestionJob",
            json!({ "collectionId": &other, "ingestionJobId": &job }),
        ),
        (
            "a listing of a collection nothing holds",
            "ListIngestionStreams",
            json!({ "collectionId": unheld_collection }),
        ),
        (
            "a job listing of a collection nothing holds",
            "ListIngestionJobs",
            json!({ "collectionId": unheld_collection }),
        ),
    ];

    for (case, operation, request) in rows {
        let (status, code, answer) = call(&router, operation, request).await;
        assert_eq!(
            (status, code.as_str()),
            (CLIENT_ERROR, "ResourceNotFoundException"),
            "case {case}: expected the request refused as not found, got {status} {code} with \
             {answer}"
        );
    }

    // The refusals established nothing about the resources themselves: both are still read.
    let (status, code, answer) = get_stream(&router, &held, &stream).await;
    assert_eq!(
        status, 200,
        "case the held stream: expected 200, got {status} {code} with {answer}"
    );
    let (status, code, answer) = get_job(&router, &held, &job).await;
    assert_eq!(
        status, 200,
        "case the held job: expected 200, got {status} {code} with {answer}"
    );
}

// ---------------------------------------------------------------------------
// Rule 2: the name identifies the resource within its collection.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn an_ingestion_name_is_taken_in_its_own_collection_and_free_in_another() {
    let router = emulator();
    let first = active_collection(&router, "ingest-names-one").await;
    let second = active_collection(&router, "ingest-names-two").await;

    let stream_request = |collection: &str| {
        json!({
            "collectionId": collection,
            "ingestionStreamName": "shared-name",
            "indexName": "orders",
            "roleArn": role_arn(),
            "source": stream_source("shared-queue", &[json!({ "bucket": "shared-bucket" })]),
        })
    };
    let job_request = |collection: &str| {
        json!({
            "collectionId": collection,
            "ingestionJobName": "shared-name",
            "indexName": "orders",
            "source": { "s3": { "bucket": "shared-bucket" } },
        })
    };

    // (case, operation, the request, the detail member the answer carries).
    let rows = vec![
        (
            "an ingestion stream",
            "CreateIngestionStream",
            stream_request(&first),
            stream_request(&second),
            "ingestionStreamDetail",
        ),
        (
            "an ingestion job",
            "CreateIngestionJob",
            job_request(&first),
            job_request(&second),
            "ingestionJobDetail",
        ),
    ];

    for (case, operation, here, elsewhere, detail) in rows {
        let (status, code, answer) = call(&router, operation, here.clone()).await;
        assert_eq!(
            status, 200,
            "case {case}: expected the first create accepted, got {status} {code} with {answer}"
        );
        let first_id = at(&answer, detail).clone();

        // The same name in the SAME collection is the conflict.
        let (status, code, answer) = call(&router, operation, here.clone()).await;
        assert_eq!(
            (status, code.as_str()),
            (CLIENT_ERROR, "ConflictException"),
            "case {case}: a name already taken in the collection must conflict, got {status} \
             {code} with {answer}"
        );

        // ... and the same name in ANOTHER collection is a different resource.
        let (status, code, answer) = call(&router, operation, elsewhere).await;
        assert_eq!(
            status, 200,
            "case {case}: the same name in another collection must be accepted, got {status} \
             {code} with {answer}"
        );
        assert_ne!(
            at(&answer, detail),
            &first_id,
            "case {case}: the two collections must hold two different resources, got {answer}"
        );
    }
}

#[tokio::test]
async fn a_replayed_client_token_answers_the_resource_the_first_call_created() {
    let router = emulator();
    let collection = active_collection(&router, "ingest-tokens").await;

    let stream = json!({
        "collectionId": &collection,
        "ingestionStreamName": "token-stream",
        "indexName": "orders",
        "roleArn": role_arn(),
        "source": stream_source("token-queue", &[json!({ "bucket": "token-bucket" })]),
        "clientToken": "a-token-spent-twice",
    });
    let job = json!({
        "collectionId": &collection,
        "ingestionJobName": "token-job",
        "indexName": "orders",
        "source": { "s3": { "bucket": "token-bucket" } },
        "clientToken": "a-token-spent-twice",
    });

    for (case, operation, request, detail, id_member) in [
        (
            "an ingestion stream",
            "CreateIngestionStream",
            stream,
            "ingestionStreamDetail",
            "ingestionStreamId",
        ),
        (
            "an ingestion job",
            "CreateIngestionJob",
            job,
            "ingestionJobDetail",
            "ingestionJobId",
        ),
    ] {
        let (status, code, answer) = call(&router, operation, request.clone()).await;
        assert_eq!(
            status, 200,
            "case {case}: expected the first call accepted, got {status} {code} with {answer}"
        );
        let first = text(at(&answer, detail), id_member);

        let (status, code, answer) = call(&router, operation, request).await;
        assert_eq!(
            status, 200,
            "case {case}: a retry must be answered, got {status} {code} with {answer}"
        );
        assert_eq!(
            text(at(&answer, detail), id_member),
            first,
            "case {case}: the retry must answer the resource the first call created, got \
             {answer}"
        );
    }
}

// ---------------------------------------------------------------------------
// Rule 3: the create's status is transient, and a write a status does not admit is refused.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn an_ingestion_stream_settles_and_its_accepted_deletion_purges_it() {
    let router = emulator();
    let collection = active_collection(&router, "ingest-stream-delete").await;

    let (status, code, answer) = call(
        &router,
        "CreateIngestionStream",
        json!({
            "collectionId": &collection,
            "ingestionStreamName": "deleted-stream",
            "indexName": "orders",
            "roleArn": role_arn(),
            "source": stream_source("deleted-queue", &[json!({ "bucket": "deleted-bucket" })]),
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "setup: expected the stream accepted, got {status} {code} with {answer}"
    );
    let id = text(&answer, "ingestionStreamDetail.ingestionStreamId");
    assert_eq!(
        text(&answer, "ingestionStreamDetail.status"),
        CREATING,
        "case the create: a stream is created in the transient status, got {answer}"
    );

    // `CREATING -> ACTIVE` is owed by the clock, so this looks again until it has fallen
    // due.
    let mut settled = Value::Null;
    for _ in 0..SETTLE_ATTEMPTS {
        let (status, code, answer) = get_stream(&router, &collection, &id).await;
        assert_eq!(
            status, 200,
            "case the settling read: expected 200, got {status} {code} with {answer}"
        );
        let detail = at(&answer, "ingestionStreamDetail").clone();
        if text(&detail, "status") == ACTIVE {
            settled = detail;
            break;
        }
        tokio::time::sleep(SETTLE_PAUSE).await;
    }
    assert_eq!(
        text(&settled, "status"),
        ACTIVE,
        "case the settled stream: the clock must carry a created stream to ACTIVE, got \
         {settled}"
    );
    assert!(
        at(&settled, "revision").as_i64().unwrap_or_default() > 1,
        "case the settled stream: the write that settled it must bump the revision, got \
         {settled}"
    );

    let (status, code, answer) = call(
        &router,
        "DeleteIngestionStream",
        json!({ "collectionId": &collection, "ingestionStreamId": &id }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case the delete: expected 200, got {status} {code} with {answer}"
    );
    assert_eq!(
        (
            text(&answer, "ingestionStreamId"),
            text(&answer, "collectionId"),
            text(&answer, "ingestionStreamName"),
            text(&answer, "status"),
        ),
        (
            id.clone(),
            collection.clone(),
            "deleted-stream".to_string(),
            DELETING.to_string(),
        ),
        "case the delete: it must answer the stream's identity and the status it is now in, \
         got {answer}"
    );

    // The purge is owed by the clock too, so the stream stays readable in `DELETING` until
    // it falls due and is addressed by nothing afterwards.
    let mut purged = false;
    for _ in 0..SETTLE_ATTEMPTS {
        let (status, code, _) = get_stream(&router, &collection, &id).await;
        if (status, code.as_str()) == (CLIENT_ERROR, "ResourceNotFoundException") {
            purged = true;
            break;
        }
        tokio::time::sleep(SETTLE_PAUSE).await;
    }
    assert!(
        purged,
        "case the purge: a stream whose deletion was accepted must stop being readable"
    );

    // ... and a delete of what is no longer there is refused rather than accepted again.
    let (status, code, answer) = call(
        &router,
        "DeleteIngestionStream",
        json!({ "collectionId": &collection, "ingestionStreamId": &id }),
    )
    .await;
    assert_eq!(
        (status, code.as_str()),
        (CLIENT_ERROR, "ResourceNotFoundException"),
        "case the second delete: expected it refused as not found, got {status} {code} with \
         {answer}"
    );

    // The listing follows the store: the purged stream is in none of its pages.
    let (status, code, answer) = call(
        &router,
        "ListIngestionStreams",
        json!({ "collectionId": &collection }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case the listing after the purge: expected 200, got {status} {code} with {answer}"
    );
    assert_eq!(
        at(&answer, "ingestionStreamSummaries"),
        &json!([]),
        "case the listing after the purge: it must report no stream at all, got {answer}"
    );
}

#[tokio::test]
async fn a_cancelled_ingestion_job_stops_and_cannot_be_cancelled_again() {
    let router = emulator();
    let collection = active_collection(&router, "ingest-job-cancel").await;

    let (status, code, answer) = call(
        &router,
        "CreateIngestionJob",
        json!({
            "collectionId": &collection,
            "ingestionJobName": "cancelled-job",
            "indexName": "orders",
            "source": { "s3": { "bucket": "cancelled-bucket" } },
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "setup: expected the job accepted, got {status} {code} with {answer}"
    );
    let id = text(&answer, "ingestionJobDetail.ingestionJobId");

    // A cancel is accepted only once the job is provisioned and ingesting, so this looks
    // again until the clock has carried it out of `CREATING`. Nothing answers the Amazon S3
    // source in this target, so the job stays `ACTIVE` once it gets there.
    let mut ingesting = false;
    for _ in 0..SETTLE_ATTEMPTS {
        let (status, code, answer) = get_job(&router, &collection, &id).await;
        assert_eq!(
            status, 200,
            "case the provisioning read: expected 200, got {status} {code} with {answer}"
        );
        if text(&answer, "ingestionJobDetail.status") == ACTIVE {
            ingesting = true;
            break;
        }
        tokio::time::sleep(SETTLE_PAUSE).await;
    }
    assert!(
        ingesting,
        "case the provisioned job: the clock must carry a created job to ACTIVE"
    );

    let (status, code, answer) = call(
        &router,
        "CancelIngestionJob",
        json!({ "collectionId": &collection, "ingestionJobId": &id }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case the cancel: expected 200, got {status} {code} with {answer}"
    );
    assert_eq!(
        (
            text(&answer, "ingestionJobId"),
            text(&answer, "collectionId"),
            text(&answer, "ingestionJobName"),
            text(&answer, "status"),
        ),
        (
            id.clone(),
            collection.clone(),
            "cancelled-job".to_string(),
            CANCELLING.to_string(),
        ),
        "case the cancel: it must answer the job's identity and the status it is now in, got \
         {answer}"
    );

    // `CANCELLING -> CANCELLED` is owed by the clock.
    let mut cancelled = false;
    for _ in 0..SETTLE_ATTEMPTS {
        let (status, code, answer) = get_job(&router, &collection, &id).await;
        assert_eq!(
            status, 200,
            "case the settling read: expected 200, got {status} {code} with {answer}"
        );
        if text(&answer, "ingestionJobDetail.status") == CANCELLED {
            cancelled = true;
            break;
        }
        tokio::time::sleep(SETTLE_PAUSE).await;
    }
    assert!(
        cancelled,
        "case the cancelled job: the clock must carry a CANCELLING job to CANCELLED"
    );

    // `CANCELLED` is terminal: nothing the ingestion would have done moves it afterwards,
    // which is what these further looks establish.
    for look in 0..40 {
        let (status, code, answer) = get_job(&router, &collection, &id).await;
        assert_eq!(
            status, 200,
            "case look {look} after the cancellation: expected 200, got {status} {code} with \
             {answer}"
        );
        assert_eq!(
            text(&answer, "ingestionJobDetail.status"),
            CANCELLED,
            "case look {look} after the cancellation: a cancelled job stays cancelled, got \
             {answer}"
        );
        tokio::time::sleep(SETTLE_PAUSE).await;
    }

    // ... and a cancel of a job that has already stopped is refused rather than applied.
    let (status, code, answer) = call(
        &router,
        "CancelIngestionJob",
        json!({ "collectionId": &collection, "ingestionJobId": &id }),
    )
    .await;
    assert_eq!(
        (status, code.as_str()),
        (CLIENT_ERROR, "ConflictException"),
        "case the second cancel: expected it refused as a conflict, got {status} {code} with \
         {answer}"
    );
    assert_eq!(
        text(&answer, "message"),
        NOT_CANCELLABLE,
        "case the second cancel: the refusal must be worded as this service words it, got \
         {answer}"
    );

    // ... and that refusal is a NO-OP: the job stands exactly as it did.
    let (status, code, answer) = get_job(&router, &collection, &id).await;
    assert_eq!(
        status, 200,
        "case the read after the refused cancel: expected 200, got {status} {code} with \
         {answer}"
    );
    assert_eq!(
        text(&answer, "ingestionJobDetail.status"),
        CANCELLED,
        "case the read after the refused cancel: the refusal must leave the job as it was, \
         got {answer}"
    );
}

// ---------------------------------------------------------------------------
// Rule 4: a listing reports one collection's resources, in one order the page is a window
// on.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn an_ingestion_listing_pages_one_collections_resources_in_one_order() {
    let router = emulator();
    let here = active_collection(&router, "ingest-listing-here").await;
    let elsewhere = active_collection(&router, "ingest-listing-elsewhere").await;

    // More resources than the smaller page bounds below hold, in both collections, so a row
    // on a later page is covered and so is the scoping.
    let mut expected: Vec<String> = Vec::new();
    for index in 0..5 {
        for collection in [&here, &elsewhere] {
            let (status, code, answer) = call(
                &router,
                "CreateIngestionStream",
                json!({
                    "collectionId": collection,
                    "ingestionStreamName": format!("listed-stream-{index}"),
                    "indexName": format!("index-{index}"),
                    "roleArn": role_arn(),
                    "source": stream_source(
                        "listed-queue",
                        &[json!({ "bucket": format!("listed-bucket-{index}") })],
                    ),
                }),
            )
            .await;
            assert_eq!(
                status, 200,
                "setup stream {index} of {collection}: expected 200, got {status} {code} with \
                 {answer}"
            );
            if collection == &here {
                expected.push(text(&answer, "ingestionStreamDetail.ingestionStreamId"));
            }
        }
    }
    expected.sort();

    // The page bound is a window on the ONE order: from one row at a time to past the
    // stored count, and with no bound at all, the walk reports the same set once.
    for bound in [Some(1_i64), Some(2), Some(4), Some(5), Some(9), Some(100), None] {
        let mut rows: Vec<Value> = Vec::new();
        let mut token: Option<String> = None;
        loop {
            let mut request = json!({ "collectionId": &here });
            if let Some(bound) = bound {
                request["maxResults"] = json!(bound);
            }
            if let Some(token) = &token {
                request["nextToken"] = json!(token);
            }
            let (status, code, answer) = call(&router, "ListIngestionStreams", request).await;
            assert_eq!(
                status, 200,
                "case maxResults={bound:?}: expected 200, got {status} {code} with {answer}"
            );
            let page = at(&answer, "ingestionStreamSummaries")
                .as_array()
                .cloned()
                .unwrap_or_default();
            if let Some(bound) = bound {
                assert!(
                    i64::try_from(page.len()).unwrap_or(i64::MAX) <= bound,
                    "case maxResults={bound:?}: a page holds at most that many rows, got \
                     {} rows",
                    page.len()
                );
            }
            rows.extend(page);
            match at(&answer, "nextToken").as_str() {
                Some(next) => token = Some(next.to_string()),
                None => break,
            }
        }
        let listed: Vec<String> = rows
            .iter()
            .map(|row| text(row, "ingestionStreamId"))
            .collect();
        assert_eq!(
            listed, expected,
            "case maxResults={bound:?}: the walk must report this collection's streams once, \
             in id order, got {listed:?}"
        );

        // Every row is the stored record's own summary, and carries no member
        // `IngestionStreamSummary` does not model (`smithy_query(query="shape",
        // shape="IngestionStreamSummary")`).
        for row in &rows {
            let id = text(row, "ingestionStreamId");
            let (status, code, answer) = get_stream(&router, &here, &id).await;
            assert_eq!(
                status, 200,
                "case the row of {id}: expected 200, got {status} {code} with {answer}"
            );
            let detail = at(&answer, "ingestionStreamDetail").clone();
            for member in ["ingestionStreamId", "arn", "ingestionStreamName", "indexName"] {
                assert_eq!(
                    at(row, member),
                    at(&detail, member),
                    "case the row of {id}: {member} must be what a read of the stream \
                     reports, got {row} beside {detail}"
                );
            }
            let members: Vec<String> = row
                .as_object()
                .map(|row| row.keys().cloned().collect())
                .unwrap_or_default();
            for member in ["source", "roleArn", "statistics", "revision", "collectionId"] {
                assert!(
                    !members.contains(&member.to_string()),
                    "case the row of {id}: a summary carries no {member}, got {row}"
                );
            }
        }
    }

    // A job listing is scoped the same way: the jobs of one collection and no stream of it.
    let (status, code, answer) = call(
        &router,
        "ListIngestionJobs",
        json!({ "collectionId": &here }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case the job listing: expected 200, got {status} {code} with {answer}"
    );
    assert_eq!(
        at(&answer, "ingestionJobSummaries"),
        &json!([]),
        "case the job listing: a collection holding only streams lists no job, got {answer}"
    );
}
