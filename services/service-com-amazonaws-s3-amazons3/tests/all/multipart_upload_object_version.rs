// SPDX-License-Identifier: CC0-1.0

//! The VERSION of the object a multipart upload creates, as every reader of that upload
//! reports it.
//!
//! RULE under test: a multipart upload initiated in a versioning-enabled bucket has the
//! version id of the object it will create settled at INITIATION — "Returns the Version ID
//! of the object for the initiated multipart upload, if bucket versioning is enabled"
//! (`CreateMultipartUploadOutput$VersionId`) — and every operation that reports that upload
//! reports that one id: the part writes (`UploadPartOutput$VersionId`,
//! `UploadPartCopyOutput$VersionId`), the parts listing (`ListPartsOutput$VersionId`), the
//! upload listing (`MultipartUpload$VersionId`) and the abort
//! (`AbortMultipartUploadOutput$VersionId`), each bound to `x-amz-version-id` but for the
//! listing's own body element. The completion then stores the object under that same id, so
//! a read addressing it serves the bytes the parts assembled into. A bucket that is not
//! versioning-enabled settles no such id and every one of those answers carries none.
//!
//! The rows span what the rule generalises over:
//!
//! * the bucket's versioning state — no configuration at all, `Enabled` and `Suspended`
//!   (`smithy_query(query="shape",shape="BucketVersioningStatus")` publishes the latter
//!   two), which is what decides whether an id is settled;
//! * WHICH reader reports it — the initiation, a part write, a copied part, the parts
//!   listing, the upload listing, the abort, the completion and the read back;
//! * how MANY uploads one key has in progress, since each is a separate object version.
//!
//! Every assertion drives a real HTTP request through the router (the harness the
//! bucket-lifecycle, object and multipart suites in this crate already own), so what is
//! pinned is the wire behaviour rather than any handler's internals. The id itself is a
//! value the SERVICE mints, so nothing here asserts a literal: what is asserted is that one
//! id is reported everywhere, is written in the published form of such a token, and
//! addresses the object the completion stored.

use std::collections::BTreeSet;

use smithy_server_runtime::MultiServiceRouter;

use super::bucket_lifecycle::{router, send, send_bytes, Answer};
use super::object_and_tagging_roundtrip::{bucket, get_object, put_object, text};
use super::object_versioning::set_versioning;

/// The header every one of these answers binds the id to
/// (`smithy_query(query="operation",operation="CreateMultipartUpload")` reports
/// `VersionId { httpHeader: x-amz-version-id }`, and so do `UploadPart`, `UploadPartCopy`,
/// `ListParts`, `AbortMultipartUpload` and `CompleteMultipartUpload`).
const VERSION_ID_HEADER: &str = "x-amz-version-id";

/// `UploadPartCopyOutput$CopySourceVersionId`'s own header — the SOURCE version a copy read,
/// which is a different object's version from the one the destination upload will create.
const COPY_SOURCE_VERSION_ID_HEADER: &str = "x-amz-copy-source-version-id";

/// How many characters a version id this service mints carries, and the alphabet it is
/// written in: the opaque token form Amazon S3's own published ids are written at
/// (`3HL4kqtJlcpXroDTDmJ_RGrmHJ1PyFCY`, Amazon S3 User Guide, *Working with object
/// versioning*). Spelled out here rather than read from the crate, so a changed constant
/// cannot make this suite pass — the same reading
/// [`super::minted_version_id_form`] holds every minted id against.
const VERSION_ID_CHARS: usize = 32;

/// Whether `id` is written in that published form.
fn is_published_form(id: &str) -> bool {
    id.chars().count() == VERSION_ID_CHARS
        && id.chars().all(|character| character.is_ascii_alphanumeric())
}

/// `POST /<bucket>/<key>?uploads` — `CreateMultipartUpload`.
async fn initiate(router: &MultiServiceRouter, name: &str, key: &str) -> Answer {
    let initiated = send(router, "POST", &format!("/{name}/{key}?uploads"), &[], "").await;
    assert_eq!(
        initiated.status,
        200,
        "the upload of {key:?} in {name:?} must be initiated, got {} with body {:?}",
        initiated.status,
        text(&initiated)
    );
    initiated
}

/// The `UploadId` an initiation reported.
fn upload_id_of(answer: &Answer) -> String {
    answer
        .element("UploadId")
        .unwrap_or_else(|| panic!("an initiation must report an UploadId, got {:?}", text(answer)))
}

/// `PUT /<bucket>/<key>?partNumber=<n>&uploadId=<id>&x-id=UploadPart` — `UploadPart`.
async fn upload_part(
    router: &MultiServiceRouter,
    name: &str,
    key: &str,
    upload_id: &str,
    part_number: i32,
    body: &[u8],
) -> Answer {
    let stored = send_bytes(
        router,
        "PUT",
        &format!("/{name}/{key}?partNumber={part_number}&uploadId={upload_id}&x-id=UploadPart"),
        &[],
        body,
    )
    .await;
    assert_eq!(
        stored.status,
        200,
        "part {part_number} of {key:?} must be recorded, got {} with body {:?}",
        stored.status,
        text(&stored)
    );
    stored
}

/// `PUT /<bucket>/<key>?partNumber=<n>&uploadId=<id>&x-id=UploadPartCopy` carrying
/// `x-amz-copy-source` — `UploadPartCopy`.
async fn copy_part(
    router: &MultiServiceRouter,
    name: &str,
    key: &str,
    upload_id: &str,
    part_number: i32,
    copy_source: &str,
) -> Answer {
    let copied = send_bytes(
        router,
        "PUT",
        &format!("/{name}/{key}?partNumber={part_number}&uploadId={upload_id}&x-id=UploadPartCopy"),
        &[("x-amz-copy-source", copy_source)],
        b"",
    )
    .await;
    assert_eq!(
        copied.status,
        200,
        "the copy of {copy_source:?} into part {part_number} must be recorded, got {} with \
         body {:?}",
        copied.status,
        text(&copied)
    );
    copied
}

/// `GET /<bucket>/<key>?uploadId=<id>&x-id=ListParts` — `ListParts`.
async fn list_parts(router: &MultiServiceRouter, name: &str, key: &str, upload_id: &str) -> Answer {
    send(
        router,
        "GET",
        &format!("/{name}/{key}?uploadId={upload_id}&x-id=ListParts"),
        &[],
        "",
    )
    .await
}

/// `GET /<bucket>?uploads` — `ListMultipartUploads`.
async fn list_uploads(router: &MultiServiceRouter, name: &str) -> Answer {
    let listed = send(router, "GET", &format!("/{name}?uploads"), &[], "").await;
    assert_eq!(
        listed.status,
        200,
        "the upload listing of {name:?} must succeed, got {} with body {:?}",
        listed.status,
        text(&listed)
    );
    listed
}

/// `DELETE /<bucket>/<key>?uploadId=<id>&x-id=AbortMultipartUpload` —
/// `AbortMultipartUpload`.
async fn abort(router: &MultiServiceRouter, name: &str, key: &str, upload_id: &str) -> Answer {
    send(
        router,
        "DELETE",
        &format!("/{name}/{key}?uploadId={upload_id}&x-id=AbortMultipartUpload"),
        &[],
        "",
    )
    .await
}

/// `POST /<bucket>/<key>?uploadId=<id>` — `CompleteMultipartUpload`, naming the parts.
async fn complete(
    router: &MultiServiceRouter,
    name: &str,
    key: &str,
    upload_id: &str,
    parts: &[(i32, String)],
) -> Answer {
    let elements: String = parts
        .iter()
        .map(|(number, etag)| {
            format!("<Part><PartNumber>{number}</PartNumber><ETag>{etag}</ETag></Part>")
        })
        .collect();
    send(
        router,
        "POST",
        &format!("/{name}/{key}?uploadId={upload_id}"),
        &[],
        &format!("<CompleteMultipartUpload>{elements}</CompleteMultipartUpload>"),
    )
    .await
}

/// The `(Key, UploadId, VersionId)` of every `<Upload>` an upload listing reports, in the
/// order the document carries them. A row whose `<VersionId>` is absent carries `None`.
fn listed_uploads(answer: &Answer) -> Vec<(String, String, Option<String>)> {
    let body = text(answer);
    body.split("<Upload>")
        .skip(1)
        .filter_map(|chunk| chunk.split("</Upload>").next().map(str::to_string))
        .map(|chunk| {
            let element = |name: &str| {
                chunk
                    .split_once(&format!("<{name}>"))
                    .and_then(|(_, rest)| rest.split_once(&format!("</{name}>")))
                    .map(|(value, _)| value.to_string())
            };
            (
                element("Key").unwrap_or_default(),
                element("UploadId").unwrap_or_default(),
                element("VersionId"),
            )
        })
        .collect()
}

/// `(case, the `Status` the bucket's versioning configuration carries, whether an id is
/// settled)`. The three states a general purpose bucket can be in: none configured, and the
/// two values `BucketVersioningStatus` publishes.
fn versioning_rows() -> Vec<(&'static str, Option<&'static str>, bool)> {
    vec![
        ("a bucket with no versioning configuration", None, false),
        ("a versioning-enabled bucket", Some("Enabled"), true),
        ("a bucket whose versioning is suspended", Some("Suspended"), false),
    ]
}

#[tokio::test]
async fn every_reader_of_an_upload_reports_the_version_id_its_initiation_settled() {
    let router = router();

    for (index, (case, status, settled)) in versioning_rows().into_iter().enumerate() {
        let name = format!("mpu-object-version-{index}");
        bucket(&router, &name).await;
        if let Some(status) = status {
            set_versioning(&router, &name, status).await;
        }
        let key = "reports/one.txt";

        let initiated = initiate(&router, &name, key).await;
        let reserved = initiated.header(VERSION_ID_HEADER);
        assert_eq!(
            reserved.is_some(),
            settled,
            "case {case:?}: an initiation must report a version id exactly when the bucket \
             is versioning-enabled, got {reserved:?}"
        );
        if let Some(reserved) = reserved.as_deref() {
            assert!(
                is_published_form(reserved),
                "case {case:?}: the settled version id must be {VERSION_ID_CHARS} ASCII \
                 alphanumerics, got {reserved:?}"
            );
        }
        let upload_id = upload_id_of(&initiated);

        let stored = upload_part(&router, &name, key, &upload_id, 1, b"the first part").await;
        assert_eq!(
            stored.header(VERSION_ID_HEADER),
            reserved,
            "case {case:?}: a part write must report the id the initiation settled, got {:?}",
            stored.header(VERSION_ID_HEADER)
        );

        let parts = list_parts(&router, &name, key, &upload_id).await;
        assert_eq!(
            parts.status,
            200,
            "case {case:?}: the parts listing must succeed, got {} with body {:?}",
            parts.status,
            text(&parts)
        );
        assert_eq!(
            parts.header(VERSION_ID_HEADER),
            reserved,
            "case {case:?}: a parts listing must report the id the initiation settled, got {:?}",
            parts.header(VERSION_ID_HEADER)
        );

        let listed = listed_uploads(&list_uploads(&router, &name).await);
        assert_eq!(
            listed,
            vec![(key.to_string(), upload_id.clone(), reserved.clone())],
            "case {case:?}: the upload listing must report the one upload with the id its \
             initiation settled, got {listed:?}"
        );

        let aborted = abort(&router, &name, key, &upload_id).await;
        assert_eq!(
            aborted.status,
            204,
            "case {case:?}: the abort must answer the modelled 204, got {} with body {:?}",
            aborted.status,
            text(&aborted)
        );
        assert_eq!(
            aborted.header(VERSION_ID_HEADER),
            reserved,
            "case {case:?}: an abort must report the id the initiation settled for the \
             object it discarded, got {:?}",
            aborted.header(VERSION_ID_HEADER)
        );
    }
}

#[tokio::test]
async fn a_completion_stores_the_object_under_the_version_id_the_initiation_settled() {
    let router = router();

    for (index, (case, status, settled)) in versioning_rows().into_iter().enumerate() {
        let name = format!("mpu-object-version-stored-{index}");
        bucket(&router, &name).await;
        if let Some(status) = status {
            set_versioning(&router, &name, status).await;
        }
        let key = "assembled/one.txt";
        let payload = b"the only part of this upload";

        let initiated = initiate(&router, &name, key).await;
        let reserved = initiated.header(VERSION_ID_HEADER);
        let upload_id = upload_id_of(&initiated);
        let stored = upload_part(&router, &name, key, &upload_id, 1, payload).await;
        let etag = stored
            .header("etag")
            .unwrap_or_else(|| panic!("case {case:?}: a part write must report its ETag"));

        let completed = complete(&router, &name, key, &upload_id, &[(1, etag)]).await;
        assert_eq!(
            completed.status,
            200,
            "case {case:?}: the completion must succeed, got {} with body {:?}",
            completed.status,
            text(&completed)
        );
        assert_eq!(
            completed.header(VERSION_ID_HEADER),
            reserved,
            "case {case:?}: the completion must store the object under the id the \
             initiation settled, got {:?}",
            completed.header(VERSION_ID_HEADER)
        );

        let read = get_object(&router, &name, key, "", &[]).await;
        assert_eq!(
            read.status,
            200,
            "case {case:?}: the completed object must read back, got {} with body {:?}",
            read.status,
            text(&read)
        );
        // What a READ of the stored version names it by: the settled id where there is one,
        // else the `null` version a bucket that carries a versioning status stores ("All
        // objects added to the bucket receive the version ID null", `PutBucketVersioning`),
        // and no id at all for a bucket whose versioning state was never set ("if the
        // versioning state has never been set on a bucket, it has no versioning state").
        let read_names = reserved
            .clone()
            .or_else(|| status.map(|_| String::from("null")));
        assert_eq!(
            read.header(VERSION_ID_HEADER),
            read_names,
            "case {case:?}: a read of the completed object must name the version it stored, \
             got {:?}",
            read.header(VERSION_ID_HEADER)
        );

        // And the id ADDRESSES that version: a read naming it serves the bytes the parts
        // assembled into. Only a bucket that settled one has such an address.
        if settled {
            let reserved = reserved.as_deref().unwrap_or_default();
            let addressed =
                get_object(&router, &name, key, &format!("?versionId={reserved}"), &[]).await;
            assert_eq!(
                addressed.status,
                200,
                "case {case:?}: the settled version must be addressable by its id, got {} \
                 with body {:?}",
                addressed.status,
                text(&addressed)
            );
            assert_eq!(
                addressed.body.as_ref(),
                payload,
                "case {case:?}: the addressed version must serve the assembled bytes, got {:?}",
                text(&addressed)
            );
        }
    }
}

#[tokio::test]
async fn each_upload_of_one_key_settles_a_version_of_its_own() {
    let router = router();
    let name = "mpu-object-version-distinct";
    bucket(&router, name).await;
    set_versioning(&router, name, "Enabled").await;
    let key = "concurrent/one.txt";

    // Three uploads of the SAME key in progress at once: each becomes an object version of
    // its own, so each settles an id of its own.
    let mut settled: Vec<(String, String)> = Vec::new();
    for index in 0..3 {
        let initiated = initiate(&router, name, key).await;
        let version = initiated.header(VERSION_ID_HEADER).unwrap_or_else(|| {
            panic!("upload {index} must report a version id in a versioning-enabled bucket")
        });
        assert!(
            is_published_form(&version),
            "upload {index}: the settled version id must be {VERSION_ID_CHARS} ASCII \
             alphanumerics, got {version:?}"
        );
        settled.push((upload_id_of(&initiated), version));
    }

    let distinct: BTreeSet<&String> = settled.iter().map(|(_, version)| version).collect();
    assert_eq!(
        distinct.len(),
        settled.len(),
        "every upload of one key must settle a version id of its own, got {settled:?}"
    );

    let listed = listed_uploads(&list_uploads(&router, name).await);
    for (upload_id, version) in &settled {
        let reported = listed
            .iter()
            .find(|(_, listed_id, _)| listed_id == upload_id)
            .map(|(_, _, version)| version.clone())
            .unwrap_or_else(|| panic!("the listing must report the upload {upload_id:?}"));
        assert_eq!(
            reported.as_deref(),
            Some(version.as_str()),
            "the listing must report the upload {upload_id:?} with its own settled version, \
             got {reported:?}"
        );
    }
}

#[tokio::test]
async fn a_copied_part_reports_the_version_its_own_upload_settled() {
    let router = router();
    let origin = "mpu-object-version-origin";
    let destination = "mpu-object-version-destination";
    bucket(&router, origin).await;
    bucket(&router, destination).await;
    set_versioning(&router, origin, "Enabled").await;
    set_versioning(&router, destination, "Enabled").await;

    let source_key = "origin/held.txt";
    let written = put_object(&router, origin, source_key, b"the source bytes", &[]).await;
    assert_eq!(
        written.status,
        200,
        "the source object must be written, got {} with body {:?}",
        written.status,
        text(&written)
    );
    let source_version = written
        .header(VERSION_ID_HEADER)
        .expect("a write into a versioning-enabled bucket must report the id it minted");

    let key = "copies/one.txt";
    let initiated = initiate(&router, destination, key).await;
    let reserved = initiated
        .header(VERSION_ID_HEADER)
        .expect("an initiation in a versioning-enabled bucket must settle a version id");
    let upload_id = upload_id_of(&initiated);

    let copied = copy_part(
        &router,
        destination,
        key,
        &upload_id,
        1,
        &format!("/{origin}/{source_key}"),
    )
    .await;
    assert_eq!(
        copied.header(VERSION_ID_HEADER).as_deref(),
        Some(reserved.as_str()),
        "a copied part must report the version its OWN upload settled, got {:?}",
        copied.header(VERSION_ID_HEADER)
    );
    assert_eq!(
        copied.header(COPY_SOURCE_VERSION_ID_HEADER).as_deref(),
        Some(source_version.as_str()),
        "a copied part must report the SOURCE version it read beside it, got {:?}",
        copied.header(COPY_SOURCE_VERSION_ID_HEADER)
    );
    assert_ne!(
        reserved, source_version,
        "the destination upload's version and the source version name different objects, \
         got {reserved:?} for both"
    );
}
