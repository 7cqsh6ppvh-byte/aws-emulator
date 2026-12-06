// SPDX-License-Identifier: CC0-1.0

//! An ABORTED multipart upload, as a consumer of a bucket's Amazon SQS notification
//! destination sees it: the upload's id stops addressing anything, and nothing is ever
//! published for it.
//!
//! The rule under test, in two halves that one flow exercises together:
//!
//! 1. **An upload id that reaches no multipart upload in progress is refused HTTP 404 with the
//!    wire code `NoSuchUpload` and the sentence the ENDPOINT serving the addressed bucket
//!    publishes for that class** — on a GENERAL PURPOSE bucket
//!    [`GENERAL_PURPOSE_SENTENCE`], fixed text with no value from the request spliced into it
//!    (the id the request named travels in the document's own `<UploadId>` member). Amazon S3
//!    is served by two endpoints that word this one condition differently, and the zonal
//!    (directory-bucket) wording is the one the service's model documents, so a general
//!    purpose bucket answered with it is answering for the wrong endpoint.
//! 2. **An aborted multipart upload creates no object — "After a multipart upload is aborted,
//!    no additional parts can be uploaded using that upload ID. The storage consumed by any
//!    previously uploaded parts will be freed" (`AbortMultipartUpload`'s own documentation) —
//!    so the bucket's `s3:ObjectCreated:*` destinations are published nothing at all for it**,
//!    while an object write on the same bucket is published its one record.
//!
//! Two crates have to agree for that to hold — Amazon S3 refuses the multipart calls and makes
//! the publications, Amazon SQS holds the queue they would land on — so the suite lives here,
//! on the assembled router the sibling S3-notification suites drive.
//!
//! The rows differ along what the rule generalises over: the OPERATION addressed to the
//! settled id (`ListParts`, `UploadPart`, `UploadPartCopy`, `CompleteMultipartUpload`,
//! `AbortMultipartUpload`), WHY the id reaches no upload (an abort took its upload away,
//! nothing ever minted it) and the FORM of the key it is addressed by (a nested path, a single
//! character).
//!
//! The upload id is minted by the service per initiation, so nothing here asserts a literal
//! id: what is asserted is what the id the initiation answered stops addressing.

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::element;
// The harness this suite shares with the other S3-notification suites of this target, so none
// of them can drift onto a different emulator or a different wiring: the sized thread the
// deliveries are made on and the assembled router they are dispatched back into, and the
// request helpers, the container entry and the object write themselves.
use crate::s3_notification_invokes_its_lambda_target::{build_router, driven};
use crate::s3_notification_routes_each_event_type_to_its_own_queue::{
    given_queue, put_notification, s3_ok, sqs, Entry, Mutation, TEST_EVENT,
};

/// The bucket this suite wires, and the stem of the one queue its container fans out to.
const BUCKET: &str = "aborted-upload-notifies-no-queue";

/// The container this suite installs: one entry, notified of every way an object is created
/// ("the `s3:<Type>:*` form stands for every event of that type", `Event`), which is the
/// subscription an aborted upload must leave untouched.
const ENTRIES: &[Entry] = &[Entry {
    id: "created",
    events: &["s3:ObjectCreated:*"],
}];

/// The wire error code every multipart call addressed to an id that reaches no upload in
/// progress is refused with, and the status it is rendered at
/// (`smithy_query(query="shape",shape="NoSuchUpload")` reports `errorKind client`,
/// `httpError 404` and no members at all).
const NO_SUCH_UPLOAD: &str = "NoSuchUpload";
const NOT_FOUND: u16 = 404;

/// The sentence Amazon S3's GENERAL PURPOSE endpoint answers that code with, in full.
///
/// Recorded behaviour: the model states only the code and the status for this shape, and the
/// prose it documents for it is the ZONAL endpoint's wording. The whole sentence is fixed text
/// — no bucket, key or upload id is interpolated into it — so a row that drives a different
/// key or a different id asserts this same text.
const GENERAL_PURPOSE_SENTENCE: &str = "The specified upload does not exist. The upload ID may \
                                        be invalid, or the upload may have been aborted or \
                                        completed.";

/// How long this suite waits for the asynchronous delivery of an object event, and how often it
/// looks while waiting. Deliberately generous: nothing here tests how fast the host runs.
const DELIVERY_BUDGET: Duration = Duration::from_secs(120);
const LOOK_INTERVAL: Duration = Duration::from_millis(50);

/// How long the hold at the end keeps looking before concluding that nothing more came. It is
/// read against a pipeline the legs before it proved live, so it bounds a publication that was
/// made from this same process before the abort was answered.
const QUIET_WINDOW: Duration = Duration::from_secs(3);

/// The object the part copies read from, and the write whose record proves the pipeline is live
/// before anything is asserted ABSENT on it.
const SOURCE_KEY: &str = "copy-source.bin";

/// Every multipart operation that resolves an upload by the `uploadId` the request named, and
/// so answers `NoSuchUpload` when it reaches none.
///
/// From the model's own multipart surface (`smithy_query(query="digest")` binds `ListParts`,
/// `UploadPart`, `UploadPartCopy`, `CompleteMultipartUpload` and `AbortMultipartUpload` under a
/// `uploadId` query parameter).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Operation {
    ListParts,
    UploadPart,
    UploadPartCopy,
    CompleteMultipartUpload,
    AbortMultipartUpload,
}

impl Operation {
    /// The operations every row drives against its settled address.
    const ALL: [Operation; 5] = [
        Operation::ListParts,
        Operation::UploadPart,
        Operation::UploadPartCopy,
        Operation::CompleteMultipartUpload,
        Operation::AbortMultipartUpload,
    ];

    /// Drive this operation against `(key, upload_id)` of [`BUCKET`], answered `expected`, and
    /// hand back the body.
    async fn call(
        self,
        router: &MultiServiceRouter,
        case: &str,
        key: &str,
        upload_id: &str,
        expected: u16,
    ) -> String {
        let source = format!("/{BUCKET}/{SOURCE_KEY}");
        match self {
            Self::ListParts => {
                s3_ok(
                    router,
                    case,
                    "GET",
                    &format!("/{BUCKET}/{key}?uploadId={upload_id}&x-id=ListParts"),
                    &[],
                    "",
                    expected,
                )
                .await
            }
            Self::UploadPart => {
                s3_ok(
                    router,
                    case,
                    "PUT",
                    &format!("/{BUCKET}/{key}?partNumber=1&uploadId={upload_id}&x-id=UploadPart"),
                    &[],
                    "a part of nothing",
                    expected,
                )
                .await
            }
            Self::UploadPartCopy => {
                s3_ok(
                    router,
                    case,
                    "PUT",
                    &format!(
                        "/{BUCKET}/{key}?partNumber=1&uploadId={upload_id}&x-id=UploadPartCopy"
                    ),
                    &[("x-amz-copy-source", source.as_str())],
                    "",
                    expected,
                )
                .await
            }
            Self::CompleteMultipartUpload => {
                s3_ok(
                    router,
                    case,
                    "POST",
                    &format!("/{BUCKET}/{key}?uploadId={upload_id}"),
                    &[],
                    "<CompleteMultipartUpload><Part><PartNumber>1</PartNumber>\
                     <ETag>\"d41d8cd98f00b204e9800998ecf8427e\"</ETag></Part>\
                     </CompleteMultipartUpload>",
                    expected,
                )
                .await
            }
            Self::AbortMultipartUpload => {
                s3_ok(
                    router,
                    case,
                    "DELETE",
                    &format!("/{BUCKET}/{key}?uploadId={upload_id}&x-id=AbortMultipartUpload"),
                    &[],
                    "",
                    expected,
                )
                .await
            }
        }
    }
}

/// How the address a row drives came to reach no upload in progress.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Settled {
    /// An abort took the upload away, which is the flow this suite is about.
    Aborted,
    /// Nothing ever minted the id, so the bucket never held an upload under it.
    NeverMinted,
}

/// One row: the case name, the key and how the id came to be settled.
struct Row {
    case: &'static str,
    key: &'static str,
    settled: Settled,
}

/// The table: both ways an id reaches no upload, over two forms of key.
const ROWS: &[Row] = &[
    Row {
        case: "an id whose upload an abort took away",
        key: "aborted/part-one.bin",
        settled: Settled::Aborted,
    },
    Row {
        case: "an id nothing ever minted",
        key: "k",
        settled: Settled::NeverMinted,
    },
];

/// `POST /<bucket>/<key>?uploads` — `CreateMultipartUpload`, answering the id the service
/// minted, then `PUT …?partNumber=1` for the one part the upload holds.
async fn initiate_with_one_part(router: &MultiServiceRouter, case: &str, key: &str) -> String {
    let initiated = s3_ok(
        router,
        case,
        "POST",
        &format!("/{BUCKET}/{key}?uploads"),
        &[],
        "",
        200,
    )
    .await;
    let upload_id = element(&initiated, "UploadId");
    s3_ok(
        router,
        case,
        "PUT",
        &format!("/{BUCKET}/{key}?partNumber=1&uploadId={upload_id}&x-id=UploadPart"),
        &[],
        "the only part this upload ever held",
        200,
    )
    .await;
    upload_id
}

/// Whether one message body is the validation handshake a newly attached destination receives
/// rather than an object event: it names `s3:TestEvent` as its `Event` and carries no `Records`.
fn is_handshake(body: &Value) -> bool {
    body["Event"].as_str() == Some(TEST_EVENT) && body.get("Records").is_none()
}

/// The `(eventName, key)` of every record the bodies carry.
fn records_of(bodies: &[Value]) -> Vec<(String, String)> {
    bodies
        .iter()
        .flat_map(|body| body["Records"].as_array().cloned().unwrap_or_default())
        .map(|record| {
            (
                record["eventName"].as_str().unwrap_or_default().to_string(),
                record["s3"]["object"]["key"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
            )
        })
        .collect()
}

/// What the queue has been handed so far: the records, and how many validation handshakes
/// arrived.
#[derive(Default)]
struct Held {
    records: Vec<(String, String)>,
    handshakes: usize,
}

impl Held {
    /// Take everything waiting on the queue off it, deleting each message as it is handed over
    /// so one delivery is read once, and classify it.
    async fn collect(&mut self, router: &MultiServiceRouter, case: &str, url: &str) {
        loop {
            let answered = sqs(
                router,
                case,
                "ReceiveMessage",
                &json!({ "QueueUrl": url, "MaxNumberOfMessages": 10 }),
            )
            .await;
            let messages = answered["Messages"].as_array().cloned().unwrap_or_default();
            if messages.is_empty() {
                return;
            }
            let mut bodies = Vec::new();
            for message in messages {
                let body = message["Body"].as_str().unwrap_or_default();
                bodies.push(serde_json::from_str::<Value>(body).unwrap_or_else(|error| {
                    panic!("case {case:?}: a delivered body is not JSON ({error}): {body}")
                }));
                if let Some(receipt) = message["ReceiptHandle"].as_str() {
                    sqs(
                        router,
                        case,
                        "DeleteMessage",
                        &json!({ "QueueUrl": url, "ReceiptHandle": receipt }),
                    )
                    .await;
                }
            }
            self.handshakes += bodies.iter().filter(|body| is_handshake(body)).count();
            self.records.extend(records_of(&bodies));
        }
    }
}

/// RULE: a multipart call addressed to an upload id that reaches no upload in progress on a
/// general purpose bucket is refused 404 `NoSuchUpload` with that endpoint's own sentence, and
/// an aborted upload publishes nothing to the bucket's `s3:ObjectCreated:*` destination.
#[test]
fn an_aborted_upload_is_refused_the_general_purpose_sentence_and_notifies_no_queue() {
    driven("s3-aborted-multipart-upload-notifies-no-queue", || {
        Box::pin(async {
            let router = build_router();
            let case = "the wiring";
            s3_ok(&router, case, "PUT", &format!("/{BUCKET}"), &[], "", 200).await;
            let (url, arn) = given_queue(&router, case, &format!("{BUCKET}-created"), BUCKET).await;
            put_notification(&router, case, BUCKET, ENTRIES, &[arn]).await;

            // The handshake the newly attached destination receives, waited for so everything
            // asserted ABSENT below is read against a pipeline known to be live.
            let mut held = Held::default();
            let deadline = Instant::now() + DELIVERY_BUDGET;
            loop {
                held.collect(&router, case, &url).await;
                // Read AFTER the look, so a look that finally finds the handshake is not
                // reported as a missing one because the clock passed the deadline during it.
                if held.handshakes > 0 {
                    break;
                }
                assert!(
                    Instant::now() < deadline,
                    "case {case:?}: attaching the queue must publish one {TEST_EVENT} to it, \
                     got nothing inside {DELIVERY_BUDGET:?}"
                );
                tokio::time::sleep(LOOK_INTERVAL).await;
            }

            // An object write on the same bucket, which the one entry IS notified of: the
            // record it owes is the live-pipeline barrier the absence below is read against,
            // and the object the part copies read from.
            Mutation::Put(SOURCE_KEY).perform(&router, case, BUCKET).await;
            let owed = (
                "ObjectCreated:Put".to_string(),
                Mutation::Put(SOURCE_KEY).key().to_string(),
            );
            let deadline = Instant::now() + DELIVERY_BUDGET;
            loop {
                held.collect(&router, case, &url).await;
                if held.records.contains(&owed) {
                    break;
                }
                assert!(
                    Instant::now() < deadline,
                    "case {case:?}: the write of {SOURCE_KEY:?} owes the queue {owed:?}, got \
                     {:?} inside {DELIVERY_BUDGET:?}",
                    held.records
                );
                tokio::time::sleep(LOOK_INTERVAL).await;
            }
            held.records.clear();

            // Each row's settled address, then every multipart operation against it.
            for row in ROWS {
                let case = row.case;
                let key = row.key;
                let upload_id = match row.settled {
                    Settled::Aborted => {
                        let minted = initiate_with_one_part(&router, case, key).await;
                        Operation::AbortMultipartUpload
                            .call(&router, case, key, &minted, 204)
                            .await;
                        minted
                    }
                    Settled::NeverMinted => "this-id-was-never-minted".to_string(),
                };
                for operation in Operation::ALL {
                    // An abort is idempotent at an address the bucket HELD an upload under
                    // ("the storage consumed by any previously uploaded parts will be freed" is
                    // already true there), so only the never-minted row's abort is refused.
                    if operation == Operation::AbortMultipartUpload
                        && row.settled == Settled::Aborted
                    {
                        let answered = operation.call(&router, case, key, &upload_id, 204).await;
                        assert!(
                            answered.is_empty(),
                            "case {case:?}/{operation:?}: a 204 carries no body, got \
                             {answered:?}"
                        );
                        continue;
                    }
                    let refused = operation
                        .call(&router, case, key, &upload_id, NOT_FOUND)
                        .await;
                    assert_eq!(
                        element(&refused, "Code"),
                        NO_SUCH_UPLOAD,
                        "case {case:?}/{operation:?}: expected the wire code \
                         {NO_SUCH_UPLOAD:?}, got {refused}"
                    );
                    assert_eq!(
                        element(&refused, "Message"),
                        GENERAL_PURPOSE_SENTENCE,
                        "case {case:?}/{operation:?}: expected the general purpose sentence, \
                         got {:?}",
                        element(&refused, "Message")
                    );
                    // The id the request named is the document's own member, which is why the
                    // sentence above carries nothing of the request.
                    assert_eq!(
                        element(&refused, "UploadId"),
                        upload_id,
                        "case {case:?}/{operation:?}: expected the addressed upload id, got \
                         {refused}"
                    );
                }
            }

            // And the queue is published NOTHING for any of it: an upload that was aborted
            // created no object, and a refused call is no object event either.
            let deadline = Instant::now() + QUIET_WINDOW;
            while Instant::now() < deadline {
                held.collect(&router, "the absence", &url).await;
                tokio::time::sleep(LOOK_INTERVAL).await;
            }
            assert!(
                held.records.is_empty(),
                "an aborted multipart upload must publish nothing to the bucket's \
                 ObjectCreated destination, got {:?}",
                held.records
            );
            assert_eq!(
                held.handshakes, 1,
                "the queue must receive exactly one {TEST_EVENT} for the one time it was \
                 attached, got {}",
                held.handshakes
            );
        })
    });
}
