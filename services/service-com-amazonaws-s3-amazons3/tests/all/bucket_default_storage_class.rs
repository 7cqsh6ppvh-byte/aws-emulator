// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for S3's bucket DEFAULT STORAGE CLASS subresource: set the class a
//! general purpose bucket stores new objects in, read it back, and see it govern the writes
//! that name no class of their own.
//!
//! Every assertion drives a real HTTP request through the router, so what is pinned is the
//! wire behaviour (status, bound headers, payload elements) rather than any handler's
//! internals.
//!
//! The rules under test, each asserted over a SET of inputs rather than one request:
//!
//! 1. `PutBucketDefaultStorageClass` records the submitted `DefaultStorageClassConfiguration`
//!    on the named bucket and answers 200 with an empty body;
//!    `GetBucketDefaultStorageClass` reports exactly the class last recorded and nothing of
//!    the one before it. A bucket no put has set one on reports `STANDARD` — "if you haven't
//!    set a default storage class for the bucket, Amazon S3 returns STANDARD"
//!    (`GetBucketDefaultStorageClass`'s own documentation).
//! 2. "Amazon S3 uses the default storage class for new objects that you write to the bucket
//!    without the `x-amz-storage-class` request header. A storage class that you specify on
//!    the write request takes precedence over the bucket default"
//!    (`PutBucketDefaultStorageClass`'s own documentation): asserted over every write of an
//!    object this service serves — `PutObject`, `CopyObject` and the multipart upload — in
//!    both directions, with the header and without it.
//! 3. "Changing the default storage class applies only to objects that you write after you
//!    change it. Amazon S3 doesn't change the storage class of objects that are already in
//!    the bucket" (the same documentation).
//! 4. A `DefaultStorageClassConfiguration` whose class is outside the published values is
//!    refused with HTTP 400 and records nothing.
//! 5. A read or a write of the subresource against a bucket this emulator does not hold is
//!    `NoSuchBucket` (404); one whose `x-amz-expected-bucket-owner` is not this emulator's
//!    account is `AccessDenied` (403).
//! 6. Each bucket carries its own default: setting one bucket's leaves every other bucket's
//!    alone, including a bucket still on `STANDARD`.

use std::sync::Arc;

use service_com_amazonaws_s3_amazons3::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The router picks a service by the SigV4 credential scope's service field, so every
/// request carries one naming `s3`. Neither the key id nor the signature is a credential:
/// this harness turns request authentication off, exactly as the emulator runs it unless
/// started with authentication on, so nothing here is verified.
const AUTHORIZATION: &str = "AWS4-HMAC-SHA256 \
     Credential=emulator-test-key/20260101/us-east-1/s3/aws4_request, \
     SignedHeaders=host, Signature=not-verified";

/// The values a bucket's default storage class may take, from the model
/// (`smithy_query(query="shape",shape="BucketDefaultStorageClass")` reports
/// `values: ["INTELLIGENT_TIERING", "STANDARD"]`, and
/// `DefaultStorageClassConfiguration$DefaultStorageClass` states the same pair: "valid values
/// are STANDARD and INTELLIGENT_TIERING").
const BUCKET_DEFAULT_STORAGE_CLASS_VALUES: &[&str] = &["STANDARD", "INTELLIGENT_TIERING"];

/// The class a bucket no put has set one on writes new objects into: "if you haven't set a
/// default storage class for the bucket, Amazon S3 returns STANDARD"
/// (`GetBucketDefaultStorageClass`'s own documentation).
const DEFAULT_STORAGE_CLASS: &str = "STANDARD";

/// One service mounted on its own engine, reached exactly the way the production router
/// reaches it.
fn router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(engine));
    router
}

/// What a dispatched request answered.
struct Answer {
    status: u16,
    headers: http::HeaderMap,
    body: String,
}

impl Answer {
    /// The text of the first `<name>` element in the body, or `None` when the body carries
    /// none — which is how an absent output member reaches the wire.
    fn element(&self, name: &str) -> Option<String> {
        self.body
            .split_once(&format!("<{name}>"))
            .and_then(|(_, rest)| rest.split_once(&format!("</{name}>")))
            .map(|(value, _)| value.to_string())
    }

    /// The wire error code: the `<Code>` element of S3's restXml error document (the model
    /// sets `noErrorWrapping`, so it is the document's own child).
    fn error_code(&self) -> String {
        self.element("Code").unwrap_or_else(|| self.body.clone())
    }

    /// A bound response header's value.
    fn header(&self, name: &str) -> Option<String> {
        self.headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .map(str::to_string)
    }

    /// The storage class a read of a stored object REPORTS: the `x-amz-storage-class` header,
    /// and `STANDARD` where the header is absent — "Amazon S3 returns this header for all
    /// objects except for S3 Standard storage class objects"
    /// (`HeadObjectOutput$StorageClass`).
    fn reported_storage_class(&self) -> String {
        self.header("x-amz-storage-class")
            .unwrap_or_else(|| DEFAULT_STORAGE_CLASS.to_string())
    }
}

/// Dispatch one request, carrying `headers` and `body` beside what every request needs.
async fn send(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    headers: &[(&str, &str)],
    body: &str,
) -> Answer {
    let mut request = http::Request::builder()
        .method(method)
        .uri(format!("https://s3.us-east-1.amazonaws.com{uri}"))
        .header("host", "s3.us-east-1.amazonaws.com")
        .header("authorization", AUTHORIZATION);
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let request = request
        .body(bytes::Bytes::from(body.to_string()))
        .expect("the test request must build");
    let response = router.dispatch(request).await;
    let (parts, body) = response.into_parts();
    Answer {
        status: parts.status.as_u16(),
        headers: parts.headers,
        body: String::from_utf8_lossy(&body).to_string(),
    }
}

/// A `DefaultStorageClassConfiguration` payload naming `class`.
fn configuration(class: &str) -> String {
    format!(
        "<DefaultStorageClassConfiguration xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\">\
         <DefaultStorageClass>{class}</DefaultStorageClass>\
         </DefaultStorageClassConfiguration>"
    )
}

/// `PUT /<bucket>` — `CreateBucket` in the default Region.
async fn create_bucket(router: &MultiServiceRouter, bucket: &str) {
    let created = send(router, "PUT", &format!("/{bucket}"), &[], "").await;
    assert_eq!(
        created.status, 200,
        "the bucket {bucket:?} must be created, got {} with body {}",
        created.status, created.body
    );
}

/// `PUT /<bucket>?default-storage-class` — `PutBucketDefaultStorageClass`.
async fn put_default(router: &MultiServiceRouter, bucket: &str, class: &str) -> Answer {
    send(
        router,
        "PUT",
        &format!("/{bucket}?default-storage-class"),
        &[("content-type", "application/xml")],
        &configuration(class),
    )
    .await
}

/// `GET /<bucket>?default-storage-class` — `GetBucketDefaultStorageClass`.
async fn get_default(router: &MultiServiceRouter, bucket: &str) -> Answer {
    send(
        router,
        "GET",
        &format!("/{bucket}?default-storage-class"),
        &[],
        "",
    )
    .await
}

/// Record `class` as the bucket's default, failing the test if the put did not succeed.
async fn given_default(router: &MultiServiceRouter, bucket: &str, class: &str) {
    let put = put_default(router, bucket, class).await;
    assert_eq!(
        put.status, 200,
        "the default {class:?} must be recordable on {bucket:?}, got {} with body {}",
        put.status, put.body
    );
}

/// The storage class the object at `key` is stored in, as a read of it reports it.
async fn stored_class(router: &MultiServiceRouter, bucket: &str, key: &str) -> String {
    let head = send(router, "HEAD", &format!("/{bucket}/{key}"), &[], "").await;
    assert_eq!(
        head.status, 200,
        "the object {key:?} must be readable, got {} with body {}",
        head.status, head.body
    );
    head.reported_storage_class()
}

#[tokio::test]
async fn a_bucket_default_storage_class_round_trips_and_a_put_replaces_it() {
    let router = router();
    // Bucket names differing in length and form, so the round trip is not pinned to one
    // name's shape.
    for bucket in ["ab7", "harvest-archive", "logs.2026.quarterly-exports-bucket"] {
        create_bucket(&router, bucket).await;

        // Before any put the bucket exists and writes `STANDARD`: the default is REPORTED
        // rather than recorded, so a read of a never-configured bucket answers it.
        let unset = get_default(&router, bucket).await;
        assert_eq!(
            unset.status, 200,
            "case {bucket:?} \"never configured\": expected HTTP 200, got {} with body {}",
            unset.status, unset.body
        );
        assert_eq!(
            unset.element("DefaultStorageClass").as_deref(),
            Some(DEFAULT_STORAGE_CLASS),
            "case {bucket:?} \"never configured\": expected {DEFAULT_STORAGE_CLASS:?}, got \
             body {}",
            unset.body
        );
        assert!(
            unset.body.contains("<DefaultStorageClassConfiguration"),
            "case {bucket:?} \"never configured\": expected the \
             DefaultStorageClassConfiguration container, got body {}",
            unset.body
        );

        // Every published value, then every one of them again from the other state, so each
        // row is read back against what IT recorded and not against the row before it. A put
        // REPLACES the subresource, including a put of the default value — "there is no
        // operation to delete the default storage class. To revert the bucket to its original
        // default, set the storage class to STANDARD".
        let mut rows: Vec<&str> = BUCKET_DEFAULT_STORAGE_CLASS_VALUES.to_vec();
        rows.extend(BUCKET_DEFAULT_STORAGE_CLASS_VALUES.iter().rev());
        rows.push(DEFAULT_STORAGE_CLASS);

        for class in rows {
            let answer = put_default(&router, bucket, class).await;
            assert_eq!(
                answer.status, 200,
                "case {bucket:?}/{class:?}: the put must be accepted, got {} with body {}",
                answer.status, answer.body
            );
            assert_eq!(
                answer.body, "",
                "case {bucket:?}/{class:?}: the put answers an empty body, got {}",
                answer.body
            );

            let read = get_default(&router, bucket).await;
            assert_eq!(
                read.status, 200,
                "case {bucket:?}/{class:?}: the read must report it, got {} with body {}",
                read.status, read.body
            );
            assert_eq!(
                read.element("DefaultStorageClass").as_deref(),
                Some(class),
                "case {bucket:?}/{class:?}: expected DefaultStorageClass {class:?}, got body {}",
                read.body
            );

            // A read changes nothing: the second one answers exactly what the first did.
            let again = get_default(&router, bucket).await;
            assert_eq!(
                again.body, read.body,
                "case {bucket:?}/{class:?}: a read must not change what the bucket carries, \
                 got {} then {}",
                read.body, again.body
            );
        }
    }
}

#[tokio::test]
async fn the_bucket_default_governs_every_write_that_names_no_storage_class() {
    let router = router();
    let bucket = "default-storage-class-writes";
    create_bucket(&router, bucket).await;
    // The source a copy reads from, written while the bucket is still on the default, so the
    // copy's own class can never be inherited from a source stored in the class under test.
    let source = "sources/ledger.csv";
    let written = send(
        &router,
        "PUT",
        &format!("/{bucket}/{source}"),
        &[],
        "amount,currency\n12,GBP\n",
    )
    .await;
    assert_eq!(
        written.status, 200,
        "the copy source must be written first, got {} with body {}",
        written.status, written.body
    );

    // Every published default, with EVERY write of an object this service serves, in both
    // directions: a write naming no class takes the bucket's default, and a write naming one
    // takes precedence over it. The named class is a value the published defaults do not
    // hold, so a write that honoured the bucket default instead could not pass.
    const NAMED_CLASS: &str = "ONEZONE_IA";
    for class in BUCKET_DEFAULT_STORAGE_CLASS_VALUES {
        given_default(&router, bucket, class).await;

        // (the write, the class the request names, the class the object must end up in)
        let rows: Vec<(&str, Option<&str>, &str)> = vec![
            ("PutObject", None, class),
            ("PutObject", Some(NAMED_CLASS), NAMED_CLASS),
            ("CopyObject", None, class),
            ("CopyObject", Some(NAMED_CLASS), NAMED_CLASS),
            ("CreateMultipartUpload", None, class),
            ("CreateMultipartUpload", Some(NAMED_CLASS), NAMED_CLASS),
        ];
        for (write, named, expected) in rows {
            let case = format!("{write} under a {class} default naming {named:?}");
            let key = format!("writes/{class}/{write}-{}.bin", named.unwrap_or("nothing"));
            let headers: Vec<(&str, &str)> = named
                .map(|class| vec![("x-amz-storage-class", class)])
                .unwrap_or_default();
            match write {
                "PutObject" => {
                    let answer = send(
                        &router,
                        "PUT",
                        &format!("/{bucket}/{key}"),
                        &headers,
                        "the body of one write",
                    )
                    .await;
                    assert_eq!(
                        answer.status, 200,
                        "case {case:?}: the write must be accepted, got {} with body {}",
                        answer.status, answer.body
                    );
                }
                "CopyObject" => {
                    let mut copy = headers.clone();
                    let copy_source = format!("/{bucket}/{source}");
                    copy.push(("x-amz-copy-source", copy_source.as_str()));
                    let answer =
                        send(&router, "PUT", &format!("/{bucket}/{key}"), &copy, "").await;
                    assert_eq!(
                        answer.status, 200,
                        "case {case:?}: the copy must be accepted, got {} with body {}",
                        answer.status, answer.body
                    );
                }
                _ => {
                    // The multipart upload settles the finished object's class at its
                    // INITIATION ("when you initiate a multipart upload, you specify the
                    // options you want on the finished object"), which is where the default
                    // is read, so the upload itself reports it and so does the object the
                    // completion writes.
                    let initiated = send(
                        &router,
                        "POST",
                        &format!("/{bucket}/{key}?uploads"),
                        &headers,
                        "",
                    )
                    .await;
                    assert_eq!(
                        initiated.status, 200,
                        "case {case:?}: the initiation must be accepted, got {} with body {}",
                        initiated.status, initiated.body
                    );
                    let upload_id = initiated
                        .element("UploadId")
                        .expect("an initiation must report an UploadId");
                    let listed = send(
                        &router,
                        "GET",
                        &format!("/{bucket}/{key}?uploadId={upload_id}&x-id=ListParts"),
                        &[],
                        "",
                    )
                    .await;
                    assert_eq!(
                        listed.element("StorageClass").as_deref(),
                        Some(expected),
                        "case {case:?}: the upload must report the class {expected:?} it was \
                         initiated under, got body {}",
                        listed.body
                    );
                    let uploaded = send(
                        &router,
                        "PUT",
                        &format!(
                            "/{bucket}/{key}?partNumber=1&uploadId={upload_id}&x-id=UploadPart"
                        ),
                        &[],
                        "the only part of this upload",
                    )
                    .await;
                    assert_eq!(
                        uploaded.status, 200,
                        "case {case:?}: the part must be accepted, got {} with body {}",
                        uploaded.status, uploaded.body
                    );
                    let etag = uploaded
                        .header("etag")
                        .expect("a part upload must report an ETag header");
                    let completed = send(
                        &router,
                        "POST",
                        &format!("/{bucket}/{key}?uploadId={upload_id}"),
                        &[("content-type", "application/xml")],
                        &format!(
                            "<CompleteMultipartUpload><Part><PartNumber>1</PartNumber>\
                             <ETag>{etag}</ETag></Part></CompleteMultipartUpload>"
                        ),
                    )
                    .await;
                    assert_eq!(
                        completed.status, 200,
                        "case {case:?}: the completion must be accepted, got {} with body {}",
                        completed.status, completed.body
                    );
                }
            }

            let stored = stored_class(&router, bucket, &key).await;
            assert_eq!(
                stored, expected,
                "case {case:?}: expected the object to be stored in {expected:?}, got \
                 {stored:?}"
            );
        }
    }

    // "Changing the default storage class applies only to objects that you write after you
    // change it. Amazon S3 doesn't change the storage class of objects that are already in
    // the bucket": the source written before any default was set is still where it was, and
    // so is every row above.
    let unchanged = stored_class(&router, bucket, source).await;
    assert_eq!(
        unchanged, DEFAULT_STORAGE_CLASS,
        "case \"an object written before the default changed\": expected it to stay in \
         {DEFAULT_STORAGE_CLASS:?}, got {unchanged:?}"
    );
    for class in BUCKET_DEFAULT_STORAGE_CLASS_VALUES {
        let key = format!("writes/{class}/PutObject-nothing.bin");
        let stored = stored_class(&router, bucket, &key).await;
        assert_eq!(
            &stored, class,
            "case \"an object written under the {class} default\": a later change of the \
             default must leave it where it was, got {stored:?}"
        );
    }
}

#[tokio::test]
async fn a_class_outside_the_published_values_is_refused_and_records_nothing() {
    let router = router();
    let bucket = "harvest-archive";
    create_bucket(&router, bucket).await;
    // A configuration the service CAN apply, so the refusals below have something to leave
    // alone.
    given_default(&router, bucket, "INTELLIGENT_TIERING").await;

    // One row per way the class can fall outside the published pair: a storage class that is
    // not one of them (though it IS a `StorageClass` value elsewhere in this API), a value
    // differing only in case, the empty value, and a container carrying no
    // `DefaultStorageClass` at all for the REQUIRED member.
    let refused: &[(&str, String)] = &[
        (
            "a storage class outside the published pair",
            configuration("ONEZONE_IA"),
        ),
        (
            "a storage class this API does not name at all",
            configuration("CRYOGENIC"),
        ),
        (
            "a class differing only in case",
            configuration("Intelligent_Tiering"),
        ),
        ("an empty class", configuration("")),
        (
            "no DefaultStorageClass element at all",
            "<DefaultStorageClassConfiguration \
             xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\">\
             </DefaultStorageClassConfiguration>"
                .to_string(),
        ),
    ];
    for (case, payload) in refused {
        let answer = send(
            &router,
            "PUT",
            &format!("/{bucket}?default-storage-class"),
            &[("content-type", "application/xml")],
            payload,
        )
        .await;
        // Two channels refuse a payload outside the published schema — the boundary
        // validator, when the value breaks a MODELLED constraint, and the handler's own
        // `MalformedXML` — and both answer HTTP 400, which is what a client branches on.
        assert_eq!(
            answer.status, 400,
            "case {case:?}: expected HTTP 400, got {} with body {}",
            answer.status, answer.body
        );

        // And nothing was recorded: the configuration the bucket carried is still what a
        // read reports.
        let read = get_default(&router, bucket).await;
        assert_eq!(
            read.element("DefaultStorageClass").as_deref(),
            Some("INTELLIGENT_TIERING"),
            "case {case:?}: a refused put must leave the recorded class alone, got body {}",
            read.body
        );
    }

    // And a write still takes the class the bucket really carries, so no refused put reached
    // the writes either.
    let key = "after-refusals.bin";
    let written = send(&router, "PUT", &format!("/{bucket}/{key}"), &[], "bytes").await;
    assert_eq!(
        written.status, 200,
        "the write after the refusals must be accepted, got {} with body {}",
        written.status, written.body
    );
    let stored = stored_class(&router, bucket, key).await;
    assert_eq!(
        stored, "INTELLIGENT_TIERING",
        "case \"a write after the refusals\": expected the recorded default, got {stored:?}"
    );
}

#[tokio::test]
async fn the_default_storage_class_subresource_refuses_an_absent_bucket_and_a_foreign_owner() {
    let router = router();
    let bucket = "harvest-archive";
    create_bucket(&router, bucket).await;
    let valid = configuration("INTELLIGENT_TIERING");

    // A bucket this emulator does not hold, for BOTH the write and the read.
    for (operation, method, body) in [
        ("PutBucketDefaultStorageClass", "PUT", valid.as_str()),
        ("GetBucketDefaultStorageClass", "GET", ""),
    ] {
        let answer = send(
            &router,
            method,
            "/no-such-bucket-at-all?default-storage-class",
            &[("content-type", "application/xml")],
            body,
        )
        .await;
        assert_eq!(
            answer.status, 404,
            "case {operation:?} on an absent bucket: expected HTTP 404, got {} with body {}",
            answer.status, answer.body
        );
        assert_eq!(
            answer.error_code(),
            "NoSuchBucket",
            "case {operation:?} on an absent bucket: expected NoSuchBucket, got {:?}",
            answer.error_code()
        );
    }

    // An expected bucket owner that is not this emulator's account: "the request fails with
    // the HTTP status code 403 Forbidden (access denied)" (`$ExpectedBucketOwner`).
    for (operation, method, body) in [
        ("PutBucketDefaultStorageClass", "PUT", valid.as_str()),
        ("GetBucketDefaultStorageClass", "GET", ""),
    ] {
        let answer = send(
            &router,
            method,
            &format!("/{bucket}?default-storage-class"),
            &[
                ("content-type", "application/xml"),
                ("x-amz-expected-bucket-owner", "999988887777"),
            ],
            body,
        )
        .await;
        assert_eq!(
            answer.status, 403,
            "case {operation:?} with a foreign expected owner: expected HTTP 403, got {} with \
             body {}",
            answer.status, answer.body
        );
        assert_eq!(
            answer.error_code(),
            "AccessDenied",
            "case {operation:?} with a foreign expected owner: expected AccessDenied, got {:?}",
            answer.error_code()
        );
    }

    // The emulator's own account id is accepted, so the 403 above is about the MISMATCH and
    // not about the header being present.
    for (operation, method, body) in [
        ("PutBucketDefaultStorageClass", "PUT", valid.as_str()),
        ("GetBucketDefaultStorageClass", "GET", ""),
    ] {
        let owned = send(
            &router,
            method,
            &format!("/{bucket}?default-storage-class"),
            &[
                ("content-type", "application/xml"),
                ("x-amz-expected-bucket-owner", engine::emulator_account_id()),
            ],
            body,
        )
        .await;
        assert_eq!(
            owned.status, 200,
            "case {operation:?} with the emulator's own account as expected owner: expected \
             HTTP 200, got {} with body {}",
            owned.status, owned.body
        );
    }
}

#[tokio::test]
async fn each_bucket_keeps_its_own_default_storage_class() {
    let router = router();
    // One bucket per published value, plus one left on the default: a put against any of them
    // must leave the others exactly as they were, and each bucket's own writes take its own
    // class.
    let buckets: &[(&str, Option<&str>)] = &[
        ("default-class-standard", Some("STANDARD")),
        ("default-class-tiering", Some("INTELLIGENT_TIERING")),
        ("default-class-untouched", None),
    ];
    for (bucket, _) in buckets {
        create_bucket(&router, bucket).await;
    }
    for (bucket, class) in buckets {
        if let Some(class) = class {
            given_default(&router, bucket, class).await;
        }
    }
    for (bucket, class) in buckets {
        let expected = class.unwrap_or(DEFAULT_STORAGE_CLASS);
        let read = get_default(&router, bucket).await;
        assert_eq!(
            read.status, 200,
            "case {bucket:?}: expected HTTP 200, got {} with body {}",
            read.status, read.body
        );
        assert_eq!(
            read.element("DefaultStorageClass").as_deref(),
            Some(expected),
            "case {bucket:?}: expected DefaultStorageClass {expected:?}, got body {}",
            read.body
        );

        let key = "per-bucket.bin";
        let written = send(&router, "PUT", &format!("/{bucket}/{key}"), &[], "bytes").await;
        assert_eq!(
            written.status, 200,
            "case {bucket:?}: the write must be accepted, got {} with body {}",
            written.status, written.body
        );
        let stored = stored_class(&router, bucket, key).await;
        assert_eq!(
            stored, expected,
            "case {bucket:?}: expected a write naming no class to be stored in {expected:?}, \
             got {stored:?}"
        );
    }
}

#[tokio::test]
async fn a_bucket_recreated_after_a_delete_is_back_on_the_standard_default() {
    let router = router();
    // The configuration is a subresource OF the bucket, so it lives exactly as long as the
    // bucket record does: a name re-created after its bucket was deleted carries no
    // configuration at all and so reports `STANDARD` again. One row per published value, so
    // the rule is not pinned to the non-default value alone.
    for class in BUCKET_DEFAULT_STORAGE_CLASS_VALUES {
        let bucket = "archive-recreated";
        create_bucket(&router, bucket).await;
        given_default(&router, bucket, class).await;
        let recorded = get_default(&router, bucket).await;
        assert_eq!(
            recorded.element("DefaultStorageClass").as_deref(),
            Some(*class),
            "case {class:?}: expected the put to be readable first, got body {}",
            recorded.body
        );

        let deleted = send(&router, "DELETE", &format!("/{bucket}"), &[], "").await;
        assert_eq!(
            deleted.status, 204,
            "case {class:?}: the empty bucket must be deletable, got {} with body {}",
            deleted.status, deleted.body
        );

        // While the name holds no bucket, the subresource is `NoSuchBucket` rather than a
        // configuration left behind.
        let gone = get_default(&router, bucket).await;
        assert_eq!(
            gone.error_code(),
            "NoSuchBucket",
            "case {class:?}: expected NoSuchBucket after the delete, got {} with body {}",
            gone.status, gone.body
        );

        create_bucket(&router, bucket).await;
        let fresh = get_default(&router, bucket).await;
        assert_eq!(
            fresh.element("DefaultStorageClass").as_deref(),
            Some(DEFAULT_STORAGE_CLASS),
            "case {class:?}: expected the re-created bucket to report \
             {DEFAULT_STORAGE_CLASS:?}, got body {}",
            fresh.body
        );

        let cleanup = send(&router, "DELETE", &format!("/{bucket}"), &[], "").await;
        assert_eq!(
            cleanup.status, 204,
            "case {class:?}: the bucket must be deletable again, got {} with body {}",
            cleanup.status, cleanup.body
        );
    }
}
