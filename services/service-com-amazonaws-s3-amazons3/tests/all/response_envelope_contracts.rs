// SPDX-License-Identifier: CC0-1.0

//! The ENVELOPE this service answers in, on the success and the refusal paths where the
//! status and the substantive result are already right.
//!
//! Four rules, each driven over a table of inputs rather than one recorded request. Every
//! assertion drives a real HTTP request through the router, so what is pinned is the wire
//! response a client parses.
//!
//! 1. A success that sends NO document describes none: a media type is a statement about a
//!    body ("any HTTP/1.1 message containing an entity-body SHOULD include a `Content-Type`
//!    header field defining the media type of that body", RFC 2616 §7.2.1), so an operation
//!    whose every output member is bound to a response header answers no body AND no
//!    `content-type` — `PutObject` answers `Content-Length: 0` with its result in headers
//!    (Amazon S3 API Reference, *PutObject* sample response, and the recorded behaviour this
//!    rule was read from). The header stays wherever the output's OWN members bind it, which
//!    is the media type a `HEAD` reports for the stored object
//!    (`HeadObjectOutput$ContentType`), and wherever a member IS written into the body, which
//!    is the document that response carries. A `HEAD` is the one request that answers no body
//!    and still DESCRIBES one: "the server SHOULD send the same header fields in response to a
//!    HEAD request as it would have sent if the request method had been GET" (RFC 9110
//!    §9.3.2), so a metadata read of a BUCKET reports the media type a read of that bucket
//!    answers — this service's documents are XML — and a metadata read of an OBJECT reports the
//!    stored object's own.
//! 2. `CompleteMultipartUploadOutput$Location`, "the URI that identifies the newly created
//!    object", is that URI in VIRTUAL-HOSTED form: the bucket as a label of the host, and
//!    the WHOLE object key as one percent-encoded path segment, so a `/` inside a key prefix
//!    appears as `%2F`. A client that hands the value straight to an HTTP fetch addresses
//!    the object it was told about rather than a different one — which this suite pins by
//!    FETCHING it. Which endpoint the host names is the serving endpoint's and is pinned by
//!    [`super::announced_response_urls`]; the shape and the encoding are pinned here.
//! 3. The tag-set READ names the resource it was addressed as in the `<Key>` of its 404 —
//!    the bucket-qualified `<bucket>/<key>` — where every other object-scoped refusal of
//!    this service names the bare key ([`super::object_scoped_refusal_envelope`] spans
//!    those). A caller fanning one read out over several buckets cannot otherwise attribute
//!    the refusal, because the key alone is the same text in each of them.
//! 4. A request is claimed by the ADDRESS it names and never by whether the resource at that
//!    address is there: an UNSIGNED request whose address is one only this API could have
//!    named — a bucket name in the path and one of this model's sub-resources selected by a
//!    SAFE method — is this service's whatever bucket it names, so "the specified bucket does
//!    not exist" is answered as S3 answers it (`NoSuchBucket`, 404, an XML `<Error>` naming
//!    the addressed bucket, served as `application/xml`) and never as a routing failure in
//!    another protocol's envelope. The claim is kept to the anonymous READ its reason covers:
//!    an address this API cannot be told to have named (no bucket name, or no sub-resource
//!    selected, which is the address another REST service's own route has), a method that is
//!    no read, and a selector reaching the bucket's own administration are all left to
//!    whatever else serves that path.

use smithy_server_runtime::MultiServiceRouter;

use super::anonymous_object_reads::send_anonymous;
use super::bucket_lifecycle::{router, send, send_bytes, Answer};
use super::multipart_upload_completion::{complete, initiate, upload_part};
use super::object_and_tagging_roundtrip::{bucket, get_object, put_object, text};

/// The media type an XML document of this service is described by.
const XML_MEDIA_TYPE: &str = "application/xml";

/// The media type a write that names none stores, and so the one a later read reports: "the
/// default `Content-Type` the Amazon S3 User Guide documents" — the value
/// `crate::state::DEFAULT_CONTENT_TYPE` carries.
const DEFAULT_MEDIA_TYPE: &str = "binary/octet-stream";

/// The bytes every object in this suite holds. What is under test is the envelope, not the
/// payload, so one body serves every row.
const BODY: &[u8] = b"response-envelope-subject";

/// The `Tagging` document a tagging write carries — the smallest well-formed one.
const TAGGING_BODY: &str = "<Tagging xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\">\
     <TagSet><Tag><Key>stage</Key><Value>probe</Value></Tag></TagSet></Tagging>";

/// What the ENVELOPE of one answer must be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Envelope {
    /// No body at all, and so no media type describing one.
    Nothing,
    /// One of this service's XML documents, described as such.
    Document,
    /// No body, and the media type describing the representation a `GET` of the same target
    /// would have sent — the stored object's for a metadata read of an object, this service's
    /// document media type for one of a bucket.
    MediaTypeOf(&'static str),
}

/// One row of the envelope table: the case, the request, and the envelope its success must
/// answer in.
struct EnvelopeRow<'a> {
    case: &'a str,
    method: &'a str,
    uri: &'a str,
    headers: &'a [(&'a str, &'a str)],
    body: &'a [u8],
    envelope: Envelope,
}

/// The bucket and the keys the envelope table is driven against.
const ENVELOPE_BUCKET: &str = "envelope-contract-bucket";

/// Stand the envelope table's fixture up: the bucket, an object written with a media type of
/// its own, and one written with none.
async fn envelope_fixture(router: &MultiServiceRouter) {
    bucket(router, ENVELOPE_BUCKET).await;
    for (key, headers) in [
        ("typed.csv", &[("content-type", "text/csv")][..]),
        ("untyped.bin", &[][..]),
        ("deleted.bin", &[][..]),
        ("tagged.bin", &[][..]),
    ] {
        let written = put_object(router, ENVELOPE_BUCKET, key, BODY, headers).await;
        assert_eq!(
            written.status, 200,
            "the fixture object {key:?} must be written first, got {} with body {:?}",
            written.status,
            text(&written)
        );
    }
}

#[tokio::test]
async fn a_success_that_sends_no_document_describes_no_media_type() {
    let router = router();
    envelope_fixture(&router).await;

    // The rows differ along what the rule generalises over: whether the operation's output
    // binds anything to the BODY (a write, a create, a delete and a sub-resource write bind
    // nothing; a copy, a listing and a tag-set read bind a document), whether the request was
    // a HEAD — which answers no body and still describes the representation a GET would have
    // sent — and, for the one output that binds the header itself, what media type the stored
    // object carries.
    let rows: &[EnvelopeRow<'_>] = &[
        EnvelopeRow {
            case: "PutObject — ETag and VersionId are headers",
            method: "PUT",
            uri: "/envelope-contract-bucket/written.bin",
            headers: &[("content-type", "text/plain")],
            body: b"written",
            envelope: Envelope::Nothing,
        },
        EnvelopeRow {
            case: "CreateBucket — Location is a header",
            method: "PUT",
            uri: "/envelope-contract-other-bucket",
            headers: &[],
            body: b"",
            envelope: Envelope::Nothing,
        },
        EnvelopeRow {
            case: "DeleteObject — DeleteMarker and VersionId are headers",
            method: "DELETE",
            uri: "/envelope-contract-bucket/deleted.bin",
            headers: &[],
            body: b"",
            envelope: Envelope::Nothing,
        },
        EnvelopeRow {
            case: "PutObjectTagging — only VersionId comes back, as a header",
            method: "PUT",
            uri: "/envelope-contract-bucket/tagged.bin?tagging",
            headers: &[("content-type", XML_MEDIA_TYPE)],
            body: TAGGING_BODY.as_bytes(),
            envelope: Envelope::Nothing,
        },
        EnvelopeRow {
            case: "DeleteObjectTagging — every member is a header",
            method: "DELETE",
            uri: "/envelope-contract-bucket/tagged.bin?tagging",
            headers: &[],
            body: b"",
            envelope: Envelope::Nothing,
        },
        EnvelopeRow {
            case: "HeadBucket — no body, and the media type a read of the bucket answers",
            method: "HEAD",
            uri: "/envelope-contract-bucket",
            headers: &[],
            body: b"",
            envelope: Envelope::MediaTypeOf(XML_MEDIA_TYPE),
        },
        EnvelopeRow {
            case: "HeadObject of an object stored with a media type of its own",
            method: "HEAD",
            uri: "/envelope-contract-bucket/typed.csv",
            headers: &[],
            body: b"",
            envelope: Envelope::MediaTypeOf("text/csv"),
        },
        EnvelopeRow {
            case: "HeadObject of an object stored with no media type named",
            method: "HEAD",
            uri: "/envelope-contract-bucket/untyped.bin",
            headers: &[],
            body: b"",
            envelope: Envelope::MediaTypeOf(DEFAULT_MEDIA_TYPE),
        },
        EnvelopeRow {
            case: "CopyObject — the CopyObjectResult container IS the body",
            method: "PUT",
            uri: "/envelope-contract-bucket/copied.bin",
            headers: &[("x-amz-copy-source", "/envelope-contract-bucket/typed.csv")],
            body: b"",
            envelope: Envelope::Document,
        },
        EnvelopeRow {
            case: "ListObjectsV2 — the listing IS the body",
            method: "GET",
            uri: "/envelope-contract-bucket?list-type=2",
            headers: &[],
            body: b"",
            envelope: Envelope::Document,
        },
        EnvelopeRow {
            case: "GetObjectTagging — the tag set IS the body",
            method: "GET",
            uri: "/envelope-contract-bucket/typed.csv?tagging",
            headers: &[],
            body: b"",
            envelope: Envelope::Document,
        },
    ];

    for row in rows {
        let case = row.case;
        let answer = send_bytes(&router, row.method, row.uri, row.headers, row.body).await;
        assert!(
            (200..300).contains(&answer.status),
            "case {case:?}: the request must succeed, got {} with body {:?}",
            answer.status,
            text(&answer)
        );
        match row.envelope {
            Envelope::Nothing => {
                assert!(
                    answer.body.is_empty(),
                    "case {case:?}: expected no body at all, got {:?}",
                    text(&answer)
                );
                assert_eq!(
                    answer.header("content-type"),
                    None,
                    "case {case:?}: a response that sends no document describes none, got \
                     {:?}",
                    answer.header("content-type")
                );
            }
            Envelope::MediaTypeOf(media_type) => {
                assert!(
                    answer.body.is_empty(),
                    "case {case:?}: expected no body at all, got {:?}",
                    text(&answer)
                );
                assert_eq!(
                    answer.header("content-type").as_deref(),
                    Some(media_type),
                    "case {case:?}: expected the media type {media_type:?} of the \
                     representation a GET would have sent, got {:?}",
                    answer.header("content-type")
                );
            }
            Envelope::Document => {
                assert!(
                    !answer.body.is_empty(),
                    "case {case:?}: an output that binds a member to the body must answer \
                     that document, got an empty body"
                );
                assert_eq!(
                    answer.header("content-type").as_deref(),
                    Some(XML_MEDIA_TYPE),
                    "case {case:?}: expected the document to be described {XML_MEDIA_TYPE:?}, \
                     got {:?}",
                    answer.header("content-type")
                );
            }
        }
    }
}

/// The bucket the completion table assembles its objects in.
const LOCATION_BUCKET: &str = "location-contract-bucket";

/// The root every `Location` of [`LOCATION_BUCKET`] carries: the bucket as a label of the
/// host of the endpoint serving the request, which for this harness is the base an emulator
/// served on no port reports (`smithy_server_runtime::UNSERVED_URL_BASE`, a NAME, so the bucket
/// is a label of it). Built through the crate's one reading of that root
/// ([`super::announced_response_urls::virtual_hosted_root`]).
fn virtual_hosted_root(bucket: &str) -> String {
    super::announced_response_urls::virtual_hosted_root(
        smithy_server_runtime::UNSERVED_URL_BASE,
        bucket,
    )
}

/// Assemble a one-part upload of `key` and answer what the completion reported. `path` is the
/// request path the key is addressed by, which is the key percent-encoded for a URI.
async fn completed_upload(router: &MultiServiceRouter, path: &str, key: &str) -> Answer {
    let upload_id = initiate(router, LOCATION_BUCKET, path).await;
    let etag = upload_part(router, LOCATION_BUCKET, path, &upload_id, 1, BODY).await;
    let payload = format!(
        "<CompleteMultipartUpload><Part><PartNumber>1</PartNumber><ETag>{etag}</ETag></Part>\
         </CompleteMultipartUpload>"
    );
    let completed = complete(router, LOCATION_BUCKET, path, &upload_id, &payload, &[]).await;
    assert_eq!(
        completed.status, 200,
        "completing the upload of {key:?} must answer HTTP 200, got {} with body {:?}",
        completed.status,
        text(&completed)
    );
    completed
}

#[tokio::test]
async fn a_completed_upload_locates_its_object_in_virtual_hosted_form() {
    let router = router();
    bucket(&router, LOCATION_BUCKET).await;

    // The rows differ along the SHAPE of the key, which is what the encoding rule
    // generalises over: a plain name, one under a prefix, one under several, one ending in a
    // separator, one carrying characters a URI path cannot hold verbatim, and one that is not
    // ASCII at all. Each is (case, the path the request addresses the key by, the key, the
    // path the `Location` must carry it as).
    let rows: [(&str, &str, &str, &str); 6] = [
        ("a plain key", "assembled.txt", "assembled.txt", "assembled.txt"),
        (
            "a key under a prefix",
            "vault/assembled.txt",
            "vault/assembled.txt",
            "vault%2Fassembled.txt",
        ),
        (
            "a key under several prefixes",
            "reports/2026/q1.csv",
            "reports/2026/q1.csv",
            "reports%2F2026%2Fq1.csv",
        ),
        (
            "a key ending in a separator",
            "vault/folder/",
            "vault/folder/",
            "vault%2Ffolder%2F",
        ),
        (
            "a key carrying characters a path cannot hold verbatim",
            "quarterly%20report%20(final).csv",
            "quarterly report (final).csv",
            "quarterly%20report%20%28final%29.csv",
        ),
        (
            "a key that is not ASCII",
            "caf%C3%A9/na%C3%AFve.txt",
            "café/naïve.txt",
            "caf%C3%A9%2Fna%C3%AFve.txt",
        ),
    ];

    for (case, path, key, located) in rows {
        let completed = completed_upload(&router, path, key).await;
        let expected = format!("{}/{located}", virtual_hosted_root(LOCATION_BUCKET));
        assert_eq!(
            completed.element("Location").as_deref(),
            Some(expected.as_str()),
            "case {case:?}: expected the completed object's Location {expected:?}, got {:?}",
            completed.element("Location")
        );
        // The result's own members say which object was assembled, so the URI and they must
        // agree about it.
        assert_eq!(
            completed.element("Key").as_deref(),
            Some(key),
            "case {case:?}: expected the completion to report the key it assembled, got {:?}",
            completed.element("Key")
        );
    }
}

#[tokio::test]
async fn the_located_uri_fetches_the_object_it_identifies() {
    let router = router();
    bucket(&router, LOCATION_BUCKET).await;

    // The boundary the form exists for: a key carrying a separator. Handed straight to a
    // fetch, the announced URI has to address the assembled object — the bucket read out of
    // the host and the whole path read as the key — and not the object a path-style reading
    // of the same text would name.
    let key = "vault/assembled.txt";
    let completed = completed_upload(&router, key, key).await;
    let location = completed
        .element("Location")
        .expect("a completion must locate the object it assembled");
    let (_, authority_and_path) = location
        .split_once("//")
        .unwrap_or_else(|| panic!("the Location {location:?} must be an absolute URI"));
    let (authority, path) = authority_and_path
        .split_once('/')
        .unwrap_or_else(|| panic!("the Location {location:?} must carry a path"));

    // Dialled at a host of the same shape that resolves to this emulator: the bucket label in
    // front of an endpoint it is reached at.
    let host = format!(
        "{}.localhost",
        authority
            .split_once('.')
            .map(|(label, _)| label)
            .unwrap_or(authority)
    );
    let fetched = super::bucket_lifecycle::send_bytes_to_host(
        &router,
        "GET",
        &host,
        &format!("/{path}"),
        &[],
        b"",
    )
    .await;
    assert_eq!(
        fetched.status, 200,
        "the announced URI {location:?} must fetch the object, got {} with body {:?}",
        fetched.status,
        text(&fetched)
    );
    assert_eq!(
        fetched.body.as_ref(),
        BODY,
        "the announced URI {location:?} must fetch the assembled bytes, got {:?}",
        text(&fetched)
    );
}

/// The key every bucket of the tagging table holds, so a read of another key is a read of one
/// it really does not hold.
const TAGGING_HELD_KEY: &str = "reports/held.json";

#[tokio::test]
async fn the_tag_set_read_names_the_resource_it_was_addressed_as() {
    let router = router();
    // TWO buckets holding the same key names, which is what makes the qualifier the only part
    // of the refusal that says which bucket it came from.
    let buckets = ["tagging-resource-one", "tagging-resource-two"];
    for name in buckets {
        bucket(&router, name).await;
        let written = put_object(&router, name, TAGGING_HELD_KEY, BODY, &[]).await;
        assert_eq!(
            written.status, 200,
            "the fixture object of {name:?} must be written first, got {} with body {:?}",
            written.status,
            text(&written)
        );
    }

    // The rows differ along the shape of the key the read addresses, which is what the rule
    // generalises over: a plain name, one under a prefix, one under several, and one carrying
    // a character the path has to encode. Each is (case, the path the read addresses, the key
    // it names).
    let keys: [(&str, &str, &str); 4] = [
        ("a plain key", "absent.json", "absent.json"),
        (
            "a key under a prefix",
            "reports/absent.json",
            "reports/absent.json",
        ),
        (
            "a key under several prefixes",
            "reports/2026/absent.json",
            "reports/2026/absent.json",
        ),
        (
            "a key carrying an encoded space",
            "reports/a%20b.json",
            "reports/a b.json",
        ),
    ];

    for name in buckets {
        for (case, path, key) in keys {
            let case = format!("{case} of {name:?}");
            let refused = send(
                &router,
                "GET",
                &format!("/{name}/{path}?tagging"),
                &[],
                "",
            )
            .await;
            assert_eq!(
                refused.status, 404,
                "case {case:?}: expected HTTP 404, got {} with body {:?}",
                refused.status,
                text(&refused)
            );
            let expected = format!("{name}/{key}");
            assert_eq!(
                refused.element("Key").as_deref(),
                Some(expected.as_str()),
                "case {case:?}: the tag-set read must name the resource it was addressed as, \
                 expected {expected:?}, got {:?}",
                refused.element("Key")
            );

            // The other half of the rule: the same key read through the object itself is the
            // service's general object-scoped refusal, which names the BARE key.
            let read = get_object(&router, name, path, "", &[]).await;
            assert_eq!(
                read.element("Key").as_deref(),
                Some(key),
                "case {case:?}: an object read's refusal names the bare key, got {:?}",
                read.element("Key")
            );
        }
    }
}

/// The fixed sentence S3's error list publishes for the code a bucket that is not there
/// earns.
const NO_SUCH_BUCKET_MESSAGE: &str = "The specified bucket does not exist";

/// The code the router answers when NO service claimed a request — an answer in a protocol no
/// S3 client parses, and the one no request addressing a bucket may earn.
const UNCLAIMED_CODE: &str = "UnknownService";

#[tokio::test]
async fn an_unsigned_read_of_a_bucket_is_answered_by_this_service_whether_it_exists_or_not() {
    let router = router();
    let held = "unsigned-claim-held";
    bucket(&router, held).await;

    // The hosts an unsigned client reaches this emulator at: a local endpoint URL's name and
    // its address, neither of which names a service for the router to resolve, so the request
    // routes on its ADDRESS alone.
    let hosts = ["localhost", "127.0.0.1"];
    // The rows differ along the SUB-RESOURCE the address selects — which is what makes the
    // address this API's, and what the claim rule generalises over: the second object listing,
    // the version listing, the upload listing, a bucket sub-resource read and an object
    // sub-resource read. Each is (the operation, what follows the bucket in the URI).
    let reads: [(&str, &str); 5] = [
        ("ListObjectsV2", "?list-type=2"),
        ("ListObjectVersions", "?versions"),
        ("ListMultipartUploads", "?uploads"),
        ("GetBucketTagging", "?tagging"),
        ("GetObjectTagging", "/reports/absent.json?tagging"),
    ];
    // A bucket this emulator does not hold, named so nothing can be read into its absence.
    let absent = "unsigned-claim-absent";

    for host in hosts {
        for (operation, suffix) in reads {
            let case = format!("{operation} of a bucket nothing holds, at {host:?}");
            let refused =
                send_anonymous(&router, "GET", host, &format!("/{absent}{suffix}")).await;
            assert_eq!(
                refused.status, 404,
                "case {case:?}: expected HTTP 404, got {} with body {:?}",
                refused.status,
                text(&refused)
            );
            assert_eq!(
                refused.error_code(),
                "NoSuchBucket",
                "case {case:?}: expected S3's own code, got {:?} with body {:?}",
                refused.error_code(),
                text(&refused)
            );
            assert_eq!(
                refused.error_message(),
                NO_SUCH_BUCKET_MESSAGE,
                "case {case:?}: expected the published sentence, got {:?}",
                refused.error_message()
            );
            assert_eq!(
                refused.element("BucketName").as_deref(),
                Some(absent),
                "case {case:?}: the document must name the bucket as addressed, got {:?}",
                refused.element("BucketName")
            );
            assert_eq!(
                refused.header("content-type").as_deref(),
                Some(XML_MEDIA_TYPE),
                "case {case:?}: every S3 error body is XML, got {:?}",
                refused.header("content-type")
            );

            // The same read of a bucket this emulator DOES hold reaches this service too, so
            // the claim does not turn on existence: what it earns is the operation's own
            // authorization answer and never a routing failure.
            let case = format!("{operation} of a bucket this emulator holds, at {host:?}");
            let served = send_anonymous(&router, "GET", host, &format!("/{held}{suffix}")).await;
            assert_ne!(
                served.error_code(),
                UNCLAIMED_CODE,
                "case {case:?}: the request must reach this service, got {} with body {:?}",
                served.status,
                text(&served)
            );
        }
    }
}

#[tokio::test]
async fn an_unsigned_request_that_names_no_address_of_this_api_is_not_claimed() {
    let router = router();

    // The boundary of the claim. An unsigned request carries no endpoint and no credential to
    // name a service by, and this model binds `/{Bucket}` and `/{Bucket}/{Key+}` with no
    // literal segment in front of them — so an address is this API's only where something in
    // it says so, AND only where the request is the anonymous READ that reason covers: a first
    // path segment that is a bucket NAME, a SAFE method, and a query selecting one of this
    // model's non-administrative sub-resources. The rows differ along WHICH of those is
    // missing. Each is (case, the method, the URI).
    let rows: [(&str, &str, String); 14] = [
        // No bucket name: too short, a leading character a bucket name cannot start with (the
        // namespace this emulator's own data planes are addressed under), a character no
        // bucket name may carry, and too long.
        ("a segment shorter than any bucket name", "GET", "/ab?tagging".to_string()),
        (
            "the emulator's own path namespace",
            "GET",
            "/_aws/logo-assets/123456789012/repo/asset?tagging".to_string(),
        ),
        (
            "a character no bucket name may carry",
            "GET",
            "/holds~nothing/key?tagging".to_string(),
        ),
        (
            "a segment longer than any bucket name",
            "GET",
            format!("/{}/key?tagging", "b".repeat(256)),
        ),
        // A bucket-shaped first segment and no sub-resource selected: the address another REST
        // service's route would have, which is why a bucket nothing holds is left to whoever
        // else serves that path.
        ("no query at all", "GET", "/holds-nothing/key".to_string()),
        (
            "a query naming no sub-resource of this API",
            "GET",
            "/holds-nothing/key?page=2".to_string(),
        ),
        (
            "a dated path space another service publishes",
            "GET",
            "/2013-04-01/hostedzone/Z0123456789ABCDEFGHIJ".to_string(),
        ),
        (
            "a published API stage's own invoke path",
            "GET",
            "/prod/items?page=2".to_string(),
        ),
        // A sub-resource of this API, selected by a method that is no READ: a write, a delete
        // and a POST are not what an anonymous caller of Amazon S3 is served, so the claim is
        // withheld from them whatever the query selects.
        (
            "a sub-resource write",
            "PUT",
            "/holds-nothing/key?tagging".to_string(),
        ),
        (
            "a sub-resource delete",
            "DELETE",
            "/holds-nothing/key?tagging".to_string(),
        ),
        (
            "a batch delete",
            "POST",
            "/holds-nothing?delete".to_string(),
        ),
        // A READ of a bucket's own administration, which no anonymous caller is served either.
        (
            "a read of the bucket's access control",
            "GET",
            "/holds-nothing?acl".to_string(),
        ),
        (
            "a read of the bucket's policy",
            "GET",
            "/holds-nothing?policy".to_string(),
        ),
        (
            "a session, whose read mints a credential",
            "GET",
            "/holds-nothing?session".to_string(),
        ),
    ];

    for (case, method, uri) in rows {
        let answer = send_anonymous(&router, method, "localhost", &uri).await;
        assert_eq!(
            answer.error_code(),
            UNCLAIMED_CODE,
            "case {case:?}: an address this API cannot be told to have named, or a request \
             that is no anonymous read, is not claimed, got {} with body {:?}",
            answer.status,
            text(&answer)
        );
    }
}
