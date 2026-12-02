// SPDX-License-Identifier: CC0-1.0

//! How this service WORDS a request that addresses an ingestion job by id and finds none,
//! end to end over the wire.
//!
//! Every case drives the real request path through [`crate::collection_lifecycle::call`] —
//! `MultiServiceRouter::dispatch` with `POST /`, `X-Amz-Target:
//! OpenSearchServerless.<Operation>` and an `awsJson1_0` body — so the boundary validator,
//! the protocol codec and the handler all take part exactly as they do for an SDK client.
//!
//! The rule under test: whichever operation addresses an ingestion job by the pair
//! (`collectionId`, `ingestionJobId`), a pair that addresses no job is refused as a client
//! error with `ResourceNotFoundException` and the one sentence this service words that
//! condition with — `Ingestion Job ID <ingestionJobId> is not found` — whose only variable
//! part is the job id the REQUEST carried, so the sentence a client keys on is the same from
//! the read and from the cancel and never names anything the request did not.
//!
//! The rows span what the rule generalises over: the operation addressing the job (the read
//! and the cancel, the cancel also carrying a `clientToken`), the form of the id (both
//! published bounds of `IngestionJobId`'s own length, digits alone, letters and digits
//! mixed), and why the pair addresses nothing (an id nothing ever held, an id held by
//! another collection, and a `collectionId` nothing holds either).

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::collection_lifecycle::{at, call, emulator, text, CLIENT_ERROR};
use crate::tag_key_uniqueness::create_collection;

/// The error class every operation of the ingestion-job plane models for a job that is not
/// there ("Thrown when accessing or deleting a resource that does not exist").
const NOT_FOUND: &str = "ResourceNotFoundException";

/// How this service words an ingestion job a request addressed by id and nothing holds.
fn job_absent(id: &str) -> String {
    format!("Ingestion Job ID {id} is not found")
}

/// Create a collection encrypted with the AWS-owned key and answer its id.
///
/// These cases are not about encryption, and an ingestion job is accepted into a collection
/// the account holds whatever status that collection reports, so nothing here waits.
async fn collection_id(router: &MultiServiceRouter, name: &str) -> String {
    let detail = create_collection(
        router,
        json!({ "name": name, "encryptionConfig": { "aWSOwnedKey": true } }),
    )
    .await;
    text(&detail, "id")
}

/// Every request that addresses one ingestion job by its pair: the read, the cancel, and the
/// cancel under a `clientToken` (whose replay index must not turn a refusal into anything
/// else).
fn addressing(collection: &str, job: &str) -> Vec<(&'static str, Value)> {
    vec![
        (
            "GetIngestionJob",
            json!({ "collectionId": collection, "ingestionJobId": job }),
        ),
        (
            "CancelIngestionJob",
            json!({ "collectionId": collection, "ingestionJobId": job }),
        ),
        (
            "CancelIngestionJob",
            json!({
                "collectionId": collection,
                "ingestionJobId": job,
                "clientToken": format!("{job}-token"),
            }),
        ),
    ]
}

/// Assert every operation that addresses `(collection, job)` refuses it as a client error
/// carrying [`NOT_FOUND`] and exactly the sentence [`job_absent`] words for `job`.
async fn refused_as_absent(router: &MultiServiceRouter, case: &str, collection: &str, job: &str) {
    for (operation, request) in addressing(collection, job) {
        let (status, code, answer) = call(router, operation, request).await;
        assert_eq!(
            (status, code.as_str()),
            (CLIENT_ERROR, NOT_FOUND),
            "case {case} ({operation}): expected {CLIENT_ERROR} {NOT_FOUND}, got {status} \
             {code} with {answer}"
        );
        assert_eq!(
            text(&answer, "message"),
            job_absent(job),
            "case {case} ({operation}): expected the message {:?}, got {answer}",
            job_absent(job)
        );
    }
}

/// Every id below satisfies `IngestionJobId`'s own `@length(min: 20, max: 64)` with
/// `^[a-z0-9]+$`, so each reaches the handler rather than the boundary validator: both
/// published bounds, digits alone, and letters and digits mixed in between.
fn absent_ids() -> Vec<(&'static str, String)> {
    vec![
        ("an id at the minimum length of 20", "a".repeat(20)),
        ("an id at the maximum length of 64", "z9".repeat(32)),
        ("an id of digits alone", "0".repeat(24)),
        (
            "an id of letters and digits",
            "job7xk29qp4m1v6zt3nd".to_string(),
        ),
    ]
}

#[tokio::test]
async fn an_ingestion_job_id_that_names_none_is_refused_naming_that_id() {
    let router = emulator();
    let held = collection_id(&router, "job-wording-held").await;

    // One job is stored throughout, so each refusal below is about the id the request named
    // and not about a collection with no ingestion jobs at all.
    let (status, code, answer) = call(
        &router,
        "CreateIngestionJob",
        json!({
            "collectionId": &held,
            "ingestionJobName": "wording-job",
            "indexName": "orders",
            "source": { "s3": { "bucket": "wording-bucket" } },
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "setup CreateIngestionJob: expected 200, got {status} {code} with {answer}"
    );
    let kept = text(&answer, "ingestionJobDetail.ingestionJobId");

    for (case, id) in absent_ids() {
        refused_as_absent(&router, case, &held, &id).await;
    }

    // The refusals established nothing about the job that IS there: it still reads back.
    let (status, code, answer) = call(
        &router,
        "GetIngestionJob",
        json!({ "collectionId": &held, "ingestionJobId": &kept }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case the held job: expected 200, got {status} {code} with {answer}"
    );
    assert_eq!(
        text(&answer, "ingestionJobDetail.ingestionJobId"),
        kept,
        "case the held job: expected the stored job reported, got {answer}"
    );
}

#[tokio::test]
async fn the_refusal_names_the_requested_job_id_whatever_the_collection_half_addresses() {
    let router = emulator();
    let held = collection_id(&router, "job-wording-owner").await;
    let other = collection_id(&router, "job-wording-other").await;

    let (status, code, answer) = call(
        &router,
        "CreateIngestionJob",
        json!({
            "collectionId": &held,
            "ingestionJobName": "owned-job",
            "indexName": "orders",
            "source": { "s3": { "bucket": "owned-bucket" } },
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "setup CreateIngestionJob: expected 200, got {status} {code} with {answer}"
    );
    let owned = text(&answer, "ingestionJobDetail.ingestionJobId");

    // A `collectionId` of `CollectionId`'s own form that this account holds no collection
    // under, so the pair's collection half addresses nothing either.
    let unheld_collection = "a".repeat(20);

    // The job half is what the refusal is about: a live job paired with the wrong
    // collection, and an absent job under a collection that is itself not there.
    refused_as_absent(
        &router,
        "a live job paired with another collection",
        &other,
        &owned,
    )
    .await;
    refused_as_absent(
        &router,
        "a live job paired with a collection nothing holds",
        &unheld_collection,
        &owned,
    )
    .await;
    refused_as_absent(
        &router,
        "an absent job under a collection nothing holds",
        &unheld_collection,
        &"b".repeat(20),
    )
    .await;

    // Nothing above moved the job: its own collection still reads it, and the cancel it
    // never received leaves the listing of the other collection empty.
    let (status, code, answer) = call(
        &router,
        "GetIngestionJob",
        json!({ "collectionId": &held, "ingestionJobId": &owned }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case the owned job: expected 200, got {status} {code} with {answer}"
    );
    let (status, code, answer) = call(
        &router,
        "ListIngestionJobs",
        json!({ "collectionId": &other }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case the other collection's listing: expected 200, got {status} {code} with {answer}"
    );
    assert_eq!(
        at(&answer, "ingestionJobSummaries"),
        &json!([]),
        "case the other collection's listing: expected an empty list served, got {answer}"
    );
}
