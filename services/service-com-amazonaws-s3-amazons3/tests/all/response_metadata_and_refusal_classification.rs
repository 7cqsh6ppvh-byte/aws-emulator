// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for three rules about the METADATA an answer of this service puts on the
//! wire — the header a response carries, the address it publishes, and the class a refusal is
//! filed under — each driven over a TABLE of inputs rather than one request.
//!
//! 1. A `HEAD` is the one request that answers no body and still DESCRIBES one: "the HEAD
//!    method is identical to GET except that the server MUST NOT send content in the
//!    response … the server SHOULD send the same header fields in response to a HEAD request
//!    as it would have sent if the request method had been GET" (RFC 9110 §9.3.2). So a
//!    metadata read answers the `content-type` the corresponding read of the SAME target
//!    answers — this service's document media type for a bucket, the stored object's own for an
//!    object — and no body. Asserted as that invariant: the two methods are driven against each
//!    target and their media types compared.
//! 2. `CompleteMultipartUploadOutput$Location`, "the URI that identifies the newly created
//!    object", is an address a client FETCHES the object at, so its host has to be one a client
//!    can resolve. A label can be prefixed to a NAME — the virtual-hosted form S3 publishes —
//!    but not to an IP address, so on an endpoint reached at one the same object is published
//!    path-style beneath that authority. Asserted by fetching the published value back and by
//!    the shape of its host, over a table of endpoints this emulator is served at.
//! 3. The tag set a write delivers in a header is "encoded as URL Query parameters"
//!    (`PutObjectRequest$Tagging`), so each pair's VALUE half is the URL-ENCODED form of that
//!    tag's value: a value half that leaves a character literal which that encoding never
//!    leaves literal — anything but the `%` of an escape, the `+` for a space and the
//!    characters a tag may itself carry — delivers no tag value, so the header is refused for
//!    the HEADER (400 `InvalidArgument`, the sentence stating that grammar, `<ArgumentName>`
//!    naming the header and `<ArgumentValue>` echoing it as sent). What a value half DOES
//!    decode to is that tag's value, judged by the published tag restrictions (`InvalidTag`
//!    about that tag), and a header whose pairs break neither is stored.

use std::net::IpAddr;

use smithy_server_runtime::MultiServiceRouter;

use super::announced_response_urls::{
    complete_upload, create_bucket, router_served_at, ASSEMBLED_BYTES,
};
use super::bucket_lifecycle::{router, send_bytes, send_bytes_to_host, Answer};
use super::bucket_tagging::tag_set_of;
use super::object_and_tagging_roundtrip::{bucket, put_object, text};
use super::object_tagging::get_object_tagging;

/// The media type an XML document of this service is described by — what a read of a BUCKET
/// (its listing) answers, and so what a metadata read of one reports.
const XML_MEDIA_TYPE: &str = "application/xml";

/// The bytes every object written in this suite holds.
const BODY: &[u8] = b"metadata,contract\n1,2\n";

// ---------------------------------------------------------------------------
// 1. A metadata read describes the representation a read would have sent
// ---------------------------------------------------------------------------

/// RULE: the `content-type` a `HEAD` answers is the one the corresponding `GET` of the same
/// target answers, and the `HEAD` answers no body.
///
/// The rows differ along what the rule generalises over: the KIND of target (a bucket, whose
/// read is a listing, and an object, whose read is its bytes) and, for an object, the media
/// type it was stored with (one of its own, none at all, and one the write named for a key
/// under a prefix).
#[tokio::test]
async fn a_metadata_read_describes_the_representation_a_read_would_have_sent() {
    let router = router();
    let name = "head-metadata-contract";
    bucket(&router, name).await;
    for (key, headers) in [
        ("typed.csv", &[("content-type", "text/csv")][..]),
        ("untyped.bin", &[][..]),
        ("reports/2026/q1.json", &[("content-type", "application/json")][..]),
    ] {
        let written = put_object(&router, name, key, BODY, headers).await;
        assert_eq!(
            written.status, 200,
            "the fixture object {key:?} must be written first, got {} with body {:?}",
            written.status,
            text(&written)
        );
    }

    let targets: [(&str, String); 4] = [
        ("the bucket itself", format!("/{name}")),
        (
            "an object stored with a media type of its own",
            format!("/{name}/typed.csv"),
        ),
        (
            "an object stored with no media type named",
            format!("/{name}/untyped.bin"),
        ),
        (
            "an object under a key prefix",
            format!("/{name}/reports/2026/q1.json"),
        ),
    ];

    for (case, path) in targets {
        let read = send_bytes(&router, "GET", &path, &[], b"").await;
        let metadata = send_bytes(&router, "HEAD", &path, &[], b"").await;
        assert_eq!(
            (read.status, metadata.status),
            (200, 200),
            "case {case:?}: both reads of {path:?} must answer HTTP 200, got {} and {}",
            read.status,
            metadata.status
        );
        assert!(
            !read.body.is_empty(),
            "case {case:?}: the read of {path:?} must answer a representation, got an empty body"
        );
        assert!(
            metadata.body.is_empty(),
            "case {case:?}: a metadata read must send no content, got {:?}",
            text(&metadata)
        );
        assert_eq!(
            metadata.header("content-type"),
            read.header("content-type"),
            "case {case:?}: expected the media type the read answered ({:?}), got {:?}",
            read.header("content-type"),
            metadata.header("content-type")
        );
        assert!(
            metadata.header("content-type").is_some(),
            "case {case:?}: a metadata read describes the representation it did not send, got \
             no media type at all"
        );
    }

    // And the one value that is a fact of this service rather than of the stored object: a
    // metadata read of a bucket reports the media type its listing is written in.
    let headed = send_bytes(&router, "HEAD", &format!("/{name}"), &[], b"").await;
    assert_eq!(
        headed.header("content-type").as_deref(),
        Some(XML_MEDIA_TYPE),
        "case \"the bucket itself\": expected {XML_MEDIA_TYPE:?}, got {:?}",
        headed.header("content-type")
    );
}

// ---------------------------------------------------------------------------
// 2. A completed upload publishes an address a client can fetch
// ---------------------------------------------------------------------------

/// Whether `host` is a host a client can RESOLVE: an IP literal as it stands, or a name whose
/// highest-level label is not all digits — "the highest-level component label will be
/// alphabetic" (RFC 1123 §2.1), which is what makes `<label>.127.0.0.1` neither an address nor
/// a name, and a bracket inside a name likewise.
fn host_is_resolvable(host: &str) -> bool {
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    if bare.parse::<IpAddr>().is_ok() {
        return true;
    }
    !host.contains('[')
        && !host.contains(']')
        && host
            .rsplit('.')
            .next()
            .is_some_and(|top| !top.is_empty() && !top.chars().all(|digit| digit.is_ascii_digit()))
}

/// The authority and the path of an absolute URL, as a client splits one before dialling it.
fn authority_and_path(url: &str) -> (String, String) {
    let after_scheme = url
        .split_once("//")
        .unwrap_or_else(|| panic!("{url:?} must be an absolute URL"))
        .1;
    match after_scheme.split_once('/') {
        Some((authority, path)) => (authority.to_string(), format!("/{path}")),
        None => (after_scheme.to_string(), "/".to_string()),
    }
}

/// One row of the endpoint table: the case, the base this emulator is served at (`None` for one
/// served on no port at all) and the host every leg of the upload is addressed to, which is the
/// endpoint the client reached.
type EndpointRow<'a> = (&'a str, Option<&'a str>, &'a str);

/// RULE: the `Location` a completion publishes is an address of the assembled object that a
/// client can resolve and fetch on the endpoint that served the request.
///
/// The rows differ along what the rule generalises over: the shape of the endpoint's authority
/// (a name with no port, an IPv4 address with a port, a bracketed IPv6 address with a port, a
/// name with a port), and the keys span a plain key, a key under a prefix and a key carrying
/// characters a URI path cannot hold verbatim.
#[tokio::test]
async fn a_completed_upload_publishes_a_location_a_client_can_fetch() {
    let rows: [EndpointRow<'_>; 4] = [
        ("served on no port at all", None, "emulator.invalid"),
        (
            "an IPv4 address with a port",
            Some("https://127.0.0.1:39357"),
            "127.0.0.1:39357",
        ),
        (
            "a bracketed IPv6 address with a port",
            Some("https://[::1]:39358"),
            "[::1]:39358",
        ),
        (
            "a name with a port",
            Some("https://emulator.example:8443"),
            "emulator.example:8443",
        ),
    ];
    // (the key the object is assembled at, the path a request addresses it by)
    let keys: [(&str, &str); 3] = [
        ("assembled.bin", "assembled.bin"),
        ("reports/2026/q1.bin", "reports/2026/q1.bin"),
        (
            "quarterly report (final).bin",
            "quarterly%20report%20(final).bin",
        ),
    ];

    for (case, base, host) in rows {
        let router = router_served_at(base);
        let name = "fetchable-location";
        create_bucket(&router, host, name).await;

        for (key, request_path) in keys {
            let case = format!("{case}, key {key:?}");
            let completed =
                complete_upload(&router, host, &format!("/{name}/{request_path}"), key).await;
            let location = completed
                .element("Location")
                .unwrap_or_else(|| panic!("case {case:?}: the completion published no Location"));
            let (authority, path) = authority_and_path(&location);
            let published_host = authority_host(&authority);
            assert!(
                host_is_resolvable(&published_host),
                "case {case:?}: expected a host a client can resolve, got {published_host:?} in \
                 {location:?}"
            );
            // And it is this emulator's endpoint that is named, never one of AWS's own, which
            // resolves away from this process.
            assert!(
                !location.contains("amazonaws.com"),
                "case {case:?}: an announced URL must not name a public AWS host, got \
                 {location:?}"
            );

            // The whole of what the member is for: the value, dialled as a client dials it,
            // answers the object that was assembled.
            let fetched = send_bytes_to_host(&router, "GET", &authority, &path, &[], b"").await;
            assert_eq!(
                fetched.status, 200,
                "case {case:?}: fetching the published {location:?} must answer HTTP 200, got {} \
                 with body {:?}",
                fetched.status,
                text(&fetched)
            );
            assert_eq!(
                fetched.body.as_ref(),
                ASSEMBLED_BYTES,
                "case {case:?}: fetching {location:?} must answer the assembled object, got {:?}",
                text(&fetched)
            );
        }
    }
}

/// The HOST of an authority: its `host` without the `:port`, with an IPv6 literal's brackets
/// kept, since that is where its own colons live.
fn authority_host(authority: &str) -> String {
    if let Some(end) = authority.find(']') {
        return authority[..=end].to_string();
    }
    authority
        .split(':')
        .next()
        .unwrap_or(authority)
        .to_string()
}

// ---------------------------------------------------------------------------
// 3. The class a mis-encoded tag-set header is refused under
// ---------------------------------------------------------------------------

/// The sentence S3 states the header's grammar in — fixed text naming the header and the whole
/// requirement.
const ENCODING_MESSAGE: &str = "The header 'x-amz-tagging' shall be encoded as UTF-8 then \
                                URLEncoded URL query parameters without tag name duplicates.";

/// The `<Message>` S3 states for a tag whose VALUE breaks a published restriction.
const INVALID_TAG_VALUE_MESSAGE: &str = "The TagValue you have provided is invalid";

/// What one header earns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    /// The header reads as query parameters whose tags are storable: the tag set it encodes,
    /// as `(key, value)` pairs.
    Stored(&'static [(&'static str, &'static str)]),
    /// The header does not read as query parameters at all, so it encodes no tag set.
    HeaderOutsideTheGrammar,
    /// The header reads as query parameters and a tag it encodes is not storable.
    TagNotStorable {
        /// The `<TagKey>` the refusal names.
        key: &'static str,
        /// The `<TagValue>` beside it.
        value: &'static str,
    },
}

/// One row of the header table: the case, the header as sent, and what it earns.
type HeaderRow = (&'static str, &'static str, Outcome);

/// The rows differ along WHERE the fault is: a character the encoding never leaves literal, in
/// each position it can arrive in (the `;` another syntax divides pairs with, inside one value,
/// inside a later pair's value, and the `,` that divides a header field value's members), the
/// same character delivered the way an encoder delivers it (escaped, and then refused as that
/// TAG because no tag may carry it), the `=` beyond the first — which a query string reads as
/// value text and a tag may carry — and the documented example, which is neither.
const HEADER_ROWS: [HeaderRow; 9] = [
    (
        "the example the member's documentation gives",
        "Key1=Value1",
        Outcome::Stored(&[("Key1", "Value1")]),
    ),
    (
        "pairs divided by a semicolon",
        "summary=q3;owner=amy",
        Outcome::HeaderOutsideTheGrammar,
    ),
    (
        "a semicolon left literal in a value",
        "summary=q3;q4",
        Outcome::HeaderOutsideTheGrammar,
    ),
    (
        "a semicolon left literal in a later pair's value",
        "stage=raw&summary=q3;q4",
        Outcome::HeaderOutsideTheGrammar,
    ),
    (
        "pairs divided by a comma",
        "summary=q3,owner=amy",
        Outcome::HeaderOutsideTheGrammar,
    ),
    (
        "a semicolon escaped the way an encoder escapes it, which no tag value may carry",
        "summary=q3%3Bq4",
        Outcome::TagNotStorable {
            key: "summary",
            value: "q3;q4",
        },
    ),
    (
        "a second = , which a query string reads as value text",
        "expression=a=b",
        Outcome::Stored(&[("expression", "a=b")]),
    ),
    (
        "an = escaped the way an encoder escapes it",
        "expression=a%3Db",
        Outcome::Stored(&[("expression", "a=b")]),
    ),
    (
        "several pairs an encoder produced",
        "zeta=3&alpha=1&middle=2",
        Outcome::Stored(&[("zeta", "3"), ("alpha", "1"), ("middle", "2")]),
    ),
];

/// `PUT /<bucket>/<key>` carrying `tagging` in `x-amz-tagging` — `PutObject`.
async fn put_object_tagged(
    router: &MultiServiceRouter,
    name: &str,
    key: &str,
    tagging: &str,
) -> Answer {
    put_object(router, name, key, BODY, &[("x-amz-tagging", tagging)]).await
}

/// `POST /<bucket>/<key>?uploads` carrying `tagging` in `x-amz-tagging` —
/// `CreateMultipartUpload`, the other write that takes a tag set in that header.
async fn initiate_tagged(
    router: &MultiServiceRouter,
    name: &str,
    key: &str,
    tagging: &str,
) -> Answer {
    send_bytes(
        router,
        "POST",
        &format!("/{name}/{key}?uploads"),
        &[("x-amz-tagging", tagging)],
        b"",
    )
    .await
}

/// Assert `answer` is what `outcome` says the header `tagging` earns.
fn assert_header_outcome(case: &str, tagging: &str, outcome: Outcome, answer: &Answer) {
    match outcome {
        Outcome::Stored(_) => assert_eq!(
            answer.status, 200,
            "case {case:?}: a header that reads as query parameters whose tags are storable is \
             served, got {} with body {:?}",
            answer.status,
            text(answer)
        ),
        Outcome::HeaderOutsideTheGrammar => {
            assert_eq!(
                answer.status, 400,
                "case {case:?}: expected HTTP 400, got {} with body {:?}",
                answer.status,
                text(answer)
            );
            assert_eq!(
                answer.error_code(),
                "InvalidArgument",
                "case {case:?}: a header that encodes no tag set is a refused ARGUMENT, got {:?}",
                answer.error_code()
            );
            assert_eq!(
                answer.error_message(),
                ENCODING_MESSAGE,
                "case {case:?}: expected the sentence S3 states the grammar in, got {:?}",
                answer.error_message()
            );
            assert_eq!(
                answer.element("ArgumentName").as_deref(),
                Some("x-amz-tagging"),
                "case {case:?}: the document names the header it rejected, got {:?}",
                answer.element("ArgumentName")
            );
            assert_eq!(
                answer.element("ArgumentValue").as_deref(),
                Some(tagging),
                "case {case:?}: the document echoes the header as sent, got {:?}",
                answer.element("ArgumentValue")
            );
        }
        Outcome::TagNotStorable { key, value } => {
            assert_eq!(
                answer.status, 400,
                "case {case:?}: expected HTTP 400, got {} with body {:?}",
                answer.status,
                text(answer)
            );
            assert_eq!(
                answer.error_code(),
                "InvalidTag",
                "case {case:?}: a tag the header DID encode is refused about the TAG, got {:?}",
                answer.error_code()
            );
            assert_eq!(
                answer.error_message(),
                INVALID_TAG_VALUE_MESSAGE,
                "case {case:?}: expected the sentence of the half at fault, got {:?}",
                answer.error_message()
            );
            assert_eq!(
                answer.element("TagKey").as_deref(),
                Some(key),
                "case {case:?}: the document names the tag it refused, got {:?}",
                answer.element("TagKey")
            );
            assert_eq!(
                answer.element("TagValue").as_deref(),
                Some(value),
                "case {case:?}: expected the value half {value:?}, got {:?}",
                answer.element("TagValue")
            );
        }
    }
}

#[tokio::test]
async fn a_tagging_header_that_reads_as_no_query_parameter_is_refused_as_that_argument() {
    let router = router();
    let name = "tagging-header-encoding";
    bucket(&router, name).await;

    for (index, (case, tagging, outcome)) in HEADER_ROWS.iter().enumerate() {
        // One key per row, so a row that stores a tag set cannot decide another's read-back.
        let key = format!("written-{index}.bin");
        let written = put_object_tagged(&router, name, &key, tagging).await;
        assert_header_outcome(&format!("PutObject: {case}"), tagging, *outcome, &written);

        // The same header decides the other write that carries one, so one grammar judges both.
        let initiated =
            initiate_tagged(&router, name, &format!("upload-{index}.bin"), tagging).await;
        assert_header_outcome(
            &format!("CreateMultipartUpload: {case}"),
            tagging,
            *outcome,
            &initiated,
        );

        match outcome {
            // A header that is stored is stored as the tag set it encodes, which the read
            // reports.
            Outcome::Stored(tags) => {
                let read = get_object_tagging(&router, name, &key, "").await;
                let expected: Vec<(String, String)> = tags
                    .iter()
                    .map(|(key, value)| (key.to_string(), value.to_string()))
                    .collect();
                assert_eq!(
                    tag_set_of(&read),
                    expected,
                    "case {case:?}: expected the tag set {expected:?} the header encoded, got {:?}",
                    tag_set_of(&read)
                );
            }
            // And a refused write stores nothing at all.
            _ => {
                let read = send_bytes(&router, "GET", &format!("/{name}/{key}"), &[], b"").await;
                assert_eq!(
                    read.status, 404,
                    "case {case:?}: a refused write must store nothing at {key:?}, got {} with \
                     body {:?}",
                    read.status,
                    text(&read)
                );
            }
        }
    }
}
