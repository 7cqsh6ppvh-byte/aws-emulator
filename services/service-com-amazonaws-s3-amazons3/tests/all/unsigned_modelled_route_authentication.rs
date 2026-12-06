// SPDX-License-Identifier: CC0-1.0

//! A request presenting NO credential never reaches a modelled operation's result.
//!
//! The property under test is the one this service's routing seam has to keep while it
//! resolves routes the model's own routing key cannot name (a virtual-hosted address, the
//! front door, the attributes read with no header): resolving an operation is not admitting a
//! caller. With request authentication on — the posture the emulator runs in unless started
//! otherwise — an unsigned request to a modelled route is answered 403 `AccessDenied` and
//! changes nothing, whether it is refused for the SIGNATURE (the operation states the model's
//! SigV4, which an unsigned request cannot satisfy) or served unsigned and then refused for
//! what the bucket grants to everyone — "if you grant READ access to the anonymous user, the
//! `GetObject` operation returns the object without using an authorization header"
//! (`GetObject`'s own documentation), and this bucket grants nothing.
//!
//! The rows differ along what the property generalises over: the KIND of modelled route (an
//! object write, an object delete, an object listing, a bucket subresource read, a multipart
//! initiation, the account-wide listing), the method, and the address form (path-style and
//! virtual-hosted-style, which is the form the seam re-resolves out of its own rewrite). Each
//! refused row is followed by a check, made with a credential the account accepts, that the
//! state it addressed is exactly as it was — so a row that was served rather than refused
//! fails here even if its status happened to be a refusal's.
//!
//! [`super::anonymous_object_reads`] holds the same property for the READ of a public
//! bucket's object, which is the one case where an unsigned caller IS served, and the table
//! of bucket configurations that decides it.

use std::sync::Arc;

use service_com_amazonaws_s3_amazons3::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

use super::anonymous_object_reads::send_anonymous;
use super::bucket_lifecycle::create_bucket;
use super::object_and_tagging_roundtrip::{get_object, put_object, text};

/// The code and sentence S3 answers a caller that may not do what it asked.
const ACCESS_DENIED: &str = "AccessDenied";

/// The bucket every row addresses, and the key it holds.
const BUCKET: &str = "unsigned-modelled-routes";
/// See [`BUCKET`].
const KEY: &str = "reports/held.csv";
/// The bytes that key holds.
const BODY: &[u8] = b"the bytes an unsigned caller may not reach";

/// RULE: with request authentication enforced, an unsigned request to a modelled route is
/// refused 403 `AccessDenied` and leaves the state it addressed untouched.
#[tokio::test]
async fn an_unsigned_request_reaches_no_modelled_operations_result() {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // The fixture is written with enforcement off — standing up a bucket is not what this
    // test is about — and every row below is dispatched with it on.
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(engine));
    let created = create_bucket(&router, BUCKET, None, None).await;
    assert_eq!(
        created.status, 200,
        "the bucket must be created first, got {} with body {:?}",
        created.status,
        text(&created)
    );
    let stored = put_object(&router, BUCKET, KEY, BODY, &[]).await;
    assert_eq!(
        stored.status, 200,
        "the object must be stored first, got {} with body {:?}",
        stored.status,
        text(&stored)
    );
    router.set_request_authentication(true);

    // (case, method, the host it is addressed to, the address)
    let rows: [(&str, &str, &str, String); 7] = [
        (
            "an object write, path-style",
            "PUT",
            "s3.us-east-1.amazonaws.com",
            format!("/{BUCKET}/written-unsigned.csv"),
        ),
        (
            "an object write, virtual-hosted-style",
            "PUT",
            "unsigned-modelled-routes.s3.us-east-1.amazonaws.com",
            "/written-unsigned-host-style.csv".to_string(),
        ),
        (
            "a delete of the stored key",
            "DELETE",
            "s3.us-east-1.amazonaws.com",
            format!("/{BUCKET}/{KEY}"),
        ),
        (
            "a listing of the bucket's objects",
            "GET",
            "s3.us-east-1.amazonaws.com",
            format!("/{BUCKET}?list-type=2"),
        ),
        (
            "a read of the bucket's versioning subresource",
            "GET",
            "s3.us-east-1.amazonaws.com",
            format!("/{BUCKET}?versioning"),
        ),
        (
            "an initiation of a multipart upload",
            "POST",
            "s3.us-east-1.amazonaws.com",
            format!("/{BUCKET}/assembled.bin?uploads"),
        ),
        (
            "the account-wide listing of buckets",
            "GET",
            "s3.us-east-1.amazonaws.com",
            "/".to_string(),
        ),
    ];

    for (case, method, host, uri) in rows {
        let refused = send_anonymous(&router, method, host, &uri).await;
        assert_eq!(
            refused.status, 403,
            "case {case:?}: expected HTTP 403, got {} with body {:?}",
            refused.status,
            text(&refused)
        );
        assert_eq!(
            refused.error_code(),
            ACCESS_DENIED,
            "case {case:?}: expected the {ACCESS_DENIED:?} code, got {:?} with body {:?}",
            refused.error_code(),
            text(&refused)
        );
        // And the answer carries nothing the operation would have produced: no listing, no
        // upload id, no object.
        let document = text(&refused);
        for produced in ["<ListBucketResult", "<UploadId>", "<ListAllMyBucketsResult"] {
            assert!(
                !document.contains(produced),
                "case {case:?}: the refusal must carry no part of the operation's result, got \
                 {produced:?} in {document:?}"
            );
        }
    }

    // Nothing the refused rows addressed changed: the stored key is still there with its
    // bytes, and neither unsigned write left an object behind. Read back with a credential
    // the account accepts, which is how a row that was SERVED would show up here.
    router.set_request_authentication(false);
    let survived = get_object(&router, BUCKET, KEY, "", &[]).await;
    assert_eq!(
        (survived.status, survived.body.as_ref()),
        (200, BODY),
        "the stored object must survive every refused row, got {} with body {:?}",
        survived.status,
        text(&survived)
    );
    for key in ["written-unsigned.csv", "written-unsigned-host-style.csv"] {
        let read = get_object(&router, BUCKET, key, "", &[]).await;
        assert_eq!(
            read.status, 404,
            "case {key:?}: a refused write must store nothing, got HTTP {} with body {:?}",
            read.status,
            text(&read)
        );
    }
}
