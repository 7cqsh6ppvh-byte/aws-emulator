// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for `x-amz-request-payer`, the header a requester CONFIRMS a charge with.
//!
//! RULE: the header "confirms that the requester knows that they will be charged for the
//! request", and "bucket owners need not specify this parameter in their requests"
//! (`smithy_query(query="shape",shape="RequestPayer")`) — so it states no instruction at all.
//! It selects nothing about the operation that binds it, which means every operation is
//! served exactly as it would be without the header, whatever VALUE the header carries and
//! whichever payer the addressed bucket is configured for; and `x-amz-request-charged` is
//! reported only where the requester really was charged, which the owner of a bucket never is
//! — this emulator serves one account, which owns every bucket in it.
//!
//! What a refusal would cost is visible on the cleanup path: an `AbortMultipartUpload` refused
//! for its confirmation leaves the upload and every part it holds in progress for good, with
//! no way for a client to release the storage. So the sequences below assert the STATE each
//! call left behind as well as its status: the aborted upload is gone from
//! `ListMultipartUploads` and its id addresses no upload, the completed one became an object,
//! and the deleted object is gone.
//!
//! The rows differ along what the rule generalises over:
//!
//! * the VALUE of the header — the one value the model publishes, that value misspelled, the
//!   value in another case, and the header sent empty;
//! * the PAYER the bucket is configured for — `Requester` and the `BucketOwner` default;
//! * the OPERATION, over every one of this service's operations that binds the member and is
//!   driven here: the object write and both reads, the four listings, the whole multipart
//!   loop (initiate, upload a part, list the parts, complete, and abort), the part copy and
//!   the delete.
//!
//! Every assertion drives a real HTTP request through the router (the harness the
//! bucket-lifecycle suite owns), so what is pinned is the wire behaviour rather than any
//! handler's internals.

use smithy_server_runtime::MultiServiceRouter;

use super::bucket_lifecycle::{router, send, send_bytes, Answer};
use super::object_and_tagging_roundtrip::{bucket, expected_etag, put_object, text};

/// The header itself — the `@httpHeader` every operation that binds `RequestPayer` carries it
/// on.
const REQUEST_PAYER: &str = "x-amz-request-payer";

/// The response header S3 reports a charge made to the REQUESTER in
/// (`RequestCharged`'s `@httpHeader`).
const REQUEST_CHARGED: &str = "x-amz-request-charged";

/// One form the confirmation can arrive in, and the case name it is reported under.
///
/// `requester` is the one value `RequestPayer` publishes; the others are the forms a client
/// really sends that are outside it — a misspelling, another case, and the header with no
/// value at all. None of them selects anything, so all four are served alike.
const CONFIRMATIONS: [(&str, &str); 4] = [
    ("the published confirmation", "requester"),
    ("a misspelled confirmation", "requestor"),
    ("a confirmation in another case", "REQUESTER"),
    ("an empty confirmation", ""),
];

/// The two payers a bucket can be configured for: `Payer`'s own value set
/// (`smithy_query(query="shape",shape="Payer")` reports `[Requester, BucketOwner]`), which is
/// the other thing the rule holds over — the header is answered the same way on a bucket that
/// charges the requester and on one that charges its owner.
const PAYERS: [&str; 2] = ["Requester", "BucketOwner"];

/// The XML namespace botocore puts on an S3 request payload.
const XMLNS: &str = "http://s3.amazonaws.com/doc/2006-03-01/";

/// The object a sequence writes and reads back.
const BODY: &[u8] = b"request-payer-fixture";

/// `PUT /<bucket>?requestPayment` — `PutBucketRequestPayment`, so a sequence runs against a
/// bucket whose payer it chose.
async fn set_payer(router: &MultiServiceRouter, bucket: &str, payer: &str) {
    let set = send(
        router,
        "PUT",
        &format!("/{bucket}?requestPayment"),
        &[],
        &format!(
            "<RequestPaymentConfiguration xmlns=\"{XMLNS}\"><Payer>{payer}</Payer>\
             </RequestPaymentConfiguration>"
        ),
    )
    .await;
    assert_eq!(
        set.status,
        200,
        "the payer {payer:?} must be configured first, got {} with body {:?}",
        set.status,
        text(&set)
    );
}

/// Whether `answer` reports a charge — the one claim the header could have made true, and
/// which nothing here makes: the requester of every call below is the account that owns the
/// bucket, and S3 reports the header only where the REQUESTER was charged.
fn charge_reported(answer: &Answer) -> Option<String> {
    answer.header(REQUEST_CHARGED)
}

/// The sequence every (confirmation, payer) pair is driven through: one call per operation of
/// this service that binds `RequestPayer` and is reachable with a request, each carrying the
/// confirmation, each asserted on its status, on the state it left and on reporting no charge.
///
/// `case` names the pair in every assertion; `name` is the bucket the sequence runs in.
async fn served_whatever_the_confirmation_says(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    confirmation: &str,
) {
    let headers: [(&str, &str); 1] = [(REQUEST_PAYER, confirmation)];
    let key = "ledger/batch.txt";

    // The write.
    let written = put_object(router, name, key, BODY, &headers).await;
    assert_eq!(
        written.status,
        200,
        "case {case:?}: PutObject must be served, got {} with body {:?}",
        written.status,
        text(&written)
    );
    assert_eq!(
        charge_reported(&written),
        None,
        "case {case:?}: PutObject must report no charge, got {:?}",
        charge_reported(&written)
    );

    // The two reads of it, which must report the object the write stored.
    let head = send_bytes(router, "HEAD", &format!("/{name}/{key}"), &headers, b"").await;
    assert_eq!(
        head.status,
        200,
        "case {case:?}: HeadObject must be served, got {} with body {:?}",
        head.status,
        text(&head)
    );
    assert_eq!(
        head.header("etag"),
        Some(expected_etag(BODY)),
        "case {case:?}: HeadObject must report the stored object's ETag, got {:?}",
        head.header("etag")
    );
    assert_eq!(
        head.header("accept-ranges"),
        Some("bytes".to_string()),
        "case {case:?}: HeadObject must report the object as range-readable, got {:?}",
        head.header("accept-ranges")
    );
    assert_eq!(
        charge_reported(&head),
        None,
        "case {case:?}: HeadObject must report no charge, got {:?}",
        charge_reported(&head)
    );

    let read = send_bytes(router, "GET", &format!("/{name}/{key}"), &headers, b"").await;
    assert_eq!(
        read.status,
        200,
        "case {case:?}: GetObject must be served, got {} with body {:?}",
        read.status,
        text(&read)
    );
    assert_eq!(
        read.body.as_ref(),
        BODY,
        "case {case:?}: GetObject must serve the object's bytes, got {:?}",
        text(&read)
    );
    assert_eq!(
        charge_reported(&read),
        None,
        "case {case:?}: GetObject must report no charge, got {:?}",
        charge_reported(&read)
    );

    // The three key listings, each of which must report the key the write stored (the fourth
    // listing, `ListMultipartUploads`, is driven below once there are uploads to list).
    for (operation, uri) in [
        ("ListObjects", format!("/{name}")),
        ("ListObjectsV2", format!("/{name}?list-type=2")),
        ("ListObjectVersions", format!("/{name}?versions")),
    ] {
        let listed = send(router, "GET", &uri, &headers, "").await;
        assert_eq!(
            listed.status,
            200,
            "case {case:?}: {operation} must be served, got {} with body {:?}",
            listed.status,
            text(&listed)
        );
        assert!(
            listed.elements("Key").contains(&key.to_string()),
            "case {case:?}: {operation} must report {key:?}, got {:?}",
            listed.elements("Key")
        );
        assert_eq!(
            charge_reported(&listed),
            None,
            "case {case:?}: {operation} must report no charge, got {:?}",
            charge_reported(&listed)
        );
    }

    // The multipart loop. Two uploads: one is COMPLETED through the confirmation, the other
    // ABORTED through it — which is what shows the cleanup path really releases the upload
    // rather than being refused for its confirmation.
    let completed_key = "ledger/assembled.bin";
    let abandoned_key = "ledger/abandoned.bin";
    let completed = initiate(router, case, name, completed_key, &headers).await;
    let abandoned = initiate(router, case, name, abandoned_key, &headers).await;

    let part = vec![b'p'; 5 * 1024 * 1024];
    let stored = send_bytes(
        router,
        "PUT",
        &format!("/{name}/{completed_key}?partNumber=1&uploadId={completed}&x-id=UploadPart"),
        &headers,
        &part,
    )
    .await;
    assert_eq!(
        stored.status,
        200,
        "case {case:?}: UploadPart must be served, got {} with body {:?}",
        stored.status,
        text(&stored)
    );
    let part_etag = stored
        .header("etag")
        .unwrap_or_else(|| panic!("case {case:?}: UploadPart must report the part's ETag"));
    assert_eq!(
        charge_reported(&stored),
        None,
        "case {case:?}: UploadPart must report no charge, got {:?}",
        charge_reported(&stored)
    );

    // A part COPIED from the object written above, into the upload that is then abandoned.
    let part_copied = send(
        router,
        "PUT",
        &format!("/{name}/{abandoned_key}?partNumber=1&uploadId={abandoned}&x-id=UploadPartCopy"),
        &[(REQUEST_PAYER, confirmation), ("x-amz-copy-source", &format!("/{name}/{key}"))],
        "",
    )
    .await;
    assert_eq!(
        part_copied.status,
        200,
        "case {case:?}: UploadPartCopy must be served, got {} with body {:?}",
        part_copied.status,
        text(&part_copied)
    );
    assert_eq!(
        charge_reported(&part_copied),
        None,
        "case {case:?}: UploadPartCopy must report no charge, got {:?}",
        charge_reported(&part_copied)
    );

    let parts = send(
        router,
        "GET",
        &format!("/{name}/{completed_key}?uploadId={completed}&x-id=ListParts"),
        &headers,
        "",
    )
    .await;
    assert_eq!(
        parts.status,
        200,
        "case {case:?}: ListParts must be served, got {} with body {:?}",
        parts.status,
        text(&parts)
    );
    assert_eq!(
        parts.elements("PartNumber"),
        vec!["1".to_string()],
        "case {case:?}: ListParts must report the part that was uploaded, got {:?}",
        parts.elements("PartNumber")
    );
    assert_eq!(
        charge_reported(&parts),
        None,
        "case {case:?}: ListParts must report no charge, got {:?}",
        charge_reported(&parts)
    );

    let assembled = send(
        router,
        "POST",
        &format!("/{name}/{completed_key}?uploadId={completed}&x-id=CompleteMultipartUpload"),
        &headers,
        &format!(
            "<CompleteMultipartUpload xmlns=\"{XMLNS}\"><Part><ETag>{part_etag}</ETag>\
             <PartNumber>1</PartNumber></Part></CompleteMultipartUpload>"
        ),
    )
    .await;
    assert_eq!(
        assembled.status,
        200,
        "case {case:?}: CompleteMultipartUpload must be served, got {} with body {:?}",
        assembled.status,
        text(&assembled)
    );
    assert_eq!(
        charge_reported(&assembled),
        None,
        "case {case:?}: CompleteMultipartUpload must report no charge, got {:?}",
        charge_reported(&assembled)
    );
    // The completion really assembled an object: a read of it serves the part's bytes.
    let read_back = send_bytes(
        router,
        "GET",
        &format!("/{name}/{completed_key}"),
        &headers,
        b"",
    )
    .await;
    assert_eq!(
        read_back.status,
        200,
        "case {case:?}: the assembled object must read back, got {} with body {:?}",
        read_back.status,
        text(&read_back)
    );
    assert_eq!(
        read_back.body.len(),
        part.len(),
        "case {case:?}: the assembled object must hold the part's bytes, got {} of them",
        read_back.body.len()
    );

    // The ABORT, and the state it must leave: the upload is gone from the listing of uploads
    // in progress and its id addresses no upload of this bucket any more.
    let aborted = send(
        router,
        "DELETE",
        &format!("/{name}/{abandoned_key}?uploadId={abandoned}&x-id=AbortMultipartUpload"),
        &headers,
        "",
    )
    .await;
    assert_eq!(
        aborted.status,
        204,
        "case {case:?}: AbortMultipartUpload must be served its modelled 204, got {} with \
         body {:?}",
        aborted.status,
        text(&aborted)
    );
    assert!(
        aborted.body.is_empty(),
        "case {case:?}: a 204 carries no body, got {:?}",
        text(&aborted)
    );
    assert_eq!(
        charge_reported(&aborted),
        None,
        "case {case:?}: AbortMultipartUpload must report no charge, got {:?}",
        charge_reported(&aborted)
    );

    let uploads = send(router, "GET", &format!("/{name}?uploads"), &headers, "").await;
    assert_eq!(
        uploads.status,
        200,
        "case {case:?}: ListMultipartUploads must be served, got {} with body {:?}",
        uploads.status,
        text(&uploads)
    );
    assert_eq!(
        uploads.elements("UploadId"),
        Vec::<String>::new(),
        "case {case:?}: the aborted upload must be gone and the completed one retired, got \
         {:?}",
        uploads.elements("Key")
    );
    assert_eq!(
        charge_reported(&uploads),
        None,
        "case {case:?}: ListMultipartUploads must report no charge, got {:?}",
        charge_reported(&uploads)
    );
    let orphaned = send(
        router,
        "GET",
        &format!("/{name}/{abandoned_key}?uploadId={abandoned}&x-id=ListParts"),
        &headers,
        "",
    )
    .await;
    assert_eq!(
        orphaned.status,
        404,
        "case {case:?}: the aborted upload's id must address no upload, got {} with body {:?}",
        orphaned.status,
        text(&orphaned)
    );

    // And the delete, which must take the object away.
    let deleted = send(
        router,
        "DELETE",
        &format!("/{name}/{key}"),
        &headers,
        "",
    )
    .await;
    assert_eq!(
        deleted.status,
        204,
        "case {case:?}: DeleteObject must be served, got {} with body {:?}",
        deleted.status,
        text(&deleted)
    );
    assert_eq!(
        charge_reported(&deleted),
        None,
        "case {case:?}: DeleteObject must report no charge, got {:?}",
        charge_reported(&deleted)
    );
    let gone = send_bytes(router, "GET", &format!("/{name}/{key}"), &headers, b"").await;
    assert_eq!(
        gone.status,
        404,
        "case {case:?}: the deleted object must be gone, got {} with body {:?}",
        gone.status,
        text(&gone)
    );
    assert_eq!(
        gone.error_code(),
        "NoSuchKey",
        "case {case:?}: expected NoSuchKey for the deleted object, got {:?}",
        gone.error_code()
    );

    // The upload the part was COPIED into was aborted, so no object was ever assembled at
    // its key: the abort left nothing behind.
    let never_assembled =
        send_bytes(router, "GET", &format!("/{name}/{abandoned_key}"), &headers, b"").await;
    assert_eq!(
        never_assembled.status,
        404,
        "case {case:?}: an aborted upload assembles no object, got {} with body {:?}",
        never_assembled.status,
        text(&never_assembled)
    );
}

/// `POST /<bucket>/<key>?uploads` — `CreateMultipartUpload`, answering the upload id the
/// store minted.
async fn initiate(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    key: &str,
    headers: &[(&str, &str)],
) -> String {
    let initiated = send(router, "POST", &format!("/{name}/{key}?uploads"), headers, "").await;
    assert_eq!(
        initiated.status,
        200,
        "case {case:?}: CreateMultipartUpload must be served, got {} with body {:?}",
        initiated.status,
        text(&initiated)
    );
    assert_eq!(
        charge_reported(&initiated),
        None,
        "case {case:?}: CreateMultipartUpload must report no charge, got {:?}",
        charge_reported(&initiated)
    );
    initiated
        .element("UploadId")
        .unwrap_or_else(|| panic!("case {case:?}: an initiation must report an UploadId"))
}

#[tokio::test]
async fn every_operation_that_binds_the_confirmation_is_served_whatever_it_says() {
    let router = router();
    for (payer_index, payer) in PAYERS.iter().enumerate() {
        for (confirmation_index, (form, confirmation)) in CONFIRMATIONS.iter().enumerate() {
            let case = format!("{form} against a {payer}-paid bucket");
            // One bucket per pair, so what a sequence observes is the state its own calls
            // left rather than another pair's.
            let name = format!("request-payer-{payer_index}-{confirmation_index}");
            bucket(&router, &name).await;
            set_payer(&router, &name, payer).await;
            served_whatever_the_confirmation_says(&router, &case, &name, confirmation).await;
        }
    }
}

#[tokio::test]
async fn a_confirmation_the_bucket_never_sees_changes_nothing_about_the_answer() {
    // The control: the same sequence with NO confirmation at all. The header states nothing,
    // so every answer above must be the answer a request that never sent it gets — which is
    // what makes the rows above a statement about the header rather than about the fixture.
    let router = router();
    let name = "request-payer-unconfirmed";
    bucket(&router, name).await;
    set_payer(&router, name, PAYERS[0]).await;

    let key = "ledger/batch.txt";
    let written = put_object(&router, name, key, BODY, &[]).await;
    assert_eq!(
        written.status,
        200,
        "case \"no confirmation\": PutObject must be served, got {} with body {:?}",
        written.status,
        text(&written)
    );
    let read = send_bytes(&router, "GET", &format!("/{name}/{key}"), &[], b"").await;
    assert_eq!(
        read.status,
        200,
        "case \"no confirmation\": GetObject must be served, got {} with body {:?}",
        read.status,
        text(&read)
    );
    assert_eq!(
        read.body.as_ref(),
        BODY,
        "case \"no confirmation\": GetObject must serve the object's bytes, got {:?}",
        text(&read)
    );
    let confirmed = send_bytes(
        &router,
        "GET",
        &format!("/{name}/{key}"),
        &[(REQUEST_PAYER, CONFIRMATIONS[0].1)],
        b"",
    )
    .await;
    assert_eq!(
        (confirmed.status, confirmed.body.as_ref()),
        (read.status, read.body.as_ref()),
        "case \"no confirmation\": the confirmation must change nothing about the answer, got \
         {} with body {:?}",
        confirmed.status,
        text(&confirmed)
    );
    assert_eq!(
        charge_reported(&confirmed),
        charge_reported(&read),
        "case \"no confirmation\": the confirmation must change nothing about the charge \
         reported, got {:?}",
        charge_reported(&confirmed)
    );
}
