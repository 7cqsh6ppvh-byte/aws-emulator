// SPDX-License-Identifier: CC0-1.0

//! The refusal a write earns when the XML DOCUMENT it carried is not well-formed, and what
//! such a refused write leaves behind.
//!
//! The rule under test, asserted over a SET of inputs rather than one request: where this
//! service binds a request's whole body as a structured document (every `@httpPayload` member
//! whose target is a structure, union, list or map —
//! `service::XML_DOCUMENT_PAYLOAD_MEMBERS` is the catalog of them), a body that does not
//! match XML 1.0's `document` production is refused `MalformedXML` with HTTP 400 and the fixed
//! sentence that code publishes, and nothing the request addressed changes.
//!
//! Why it matters. A document read only as far as the members a codec looks for lets the two
//! worst answers through: a tag set is stored, or an upload is completed, from a document the
//! service never read whole — so a caller believes a write it never made — and the failures a
//! codec does report carry its own parser diagnostic under a code that is no S3 error code at
//! all, which an XML-aware client cannot classify.
//!
//! The rows differ along what the rule generalises over:
//!
//! * the FORM of the ill-formedness — a closing tag naming another element, a root element
//!   nothing closes, a start tag that is never finished, an entity reference that never ends,
//!   content after the root, a second root, an end tag that closes nothing, and a body that is
//!   no markup at all;
//! * the DOCUMENT and its operation — a bucket's tag set, one object's tag set, a CORS
//!   configuration, a batch delete and a multipart completion, over `PUT` and `POST` and over
//!   a bucket-scoped and an object-scoped address;
//! * and, for the contrast half, the LEGAL forms a well-formed document may take — a
//!   declaration, a namespace, indentation, a comment, a CDATA section, a self-closing
//!   element, a byte-order mark and trailing layout — each of which must still be served.
//!
//! The state halves close the loop a client drives: a refused tag-set write leaves the bucket
//! with no tag set (so the read of it is refused `NoSuchTagSet`) or with the tag set it already
//! had, a refused batch delete leaves the object it named, and a refused completion leaves the
//! upload in progress, so the valid retry — the recovery path a client takes after this
//! refusal — completes.

use smithy_server_runtime::MultiServiceRouter;

use super::bucket_lifecycle::{router, send, Answer};
use super::multipart_part_checksums::{digest, initiate, ALGORITHMS};
use super::multipart_upload_completion::{
    checksummed_completion_payload, complete, upload_part, NamedPart,
};
use super::object_and_tagging_roundtrip::{bucket, get_object, put_object, text};

/// The code Amazon S3 answers a request whose XML payload is not well-formed or does not
/// validate against the schema the API publishes for it (Amazon S3 API Reference, *Error
/// responses*), under HTTP 400.
const MALFORMED_XML_CODE: &str = "MalformedXML";

/// The `<Message>` that refusal carries — the FIXED text of that error class, with no
/// variable part.
const MALFORMED_XML_MESSAGE: &str =
    "The XML you provided was not well-formed or did not validate against our published schema";

/// The code a read of a bucket that has no tag set is refused with, and its fixed sentence
/// (`GetBucketTagging`'s own list of special errors), under HTTP 404.
const NO_SUCH_TAG_SET_CODE: &str = "NoSuchTagSet";
/// See [`NO_SUCH_TAG_SET_CODE`].
const NO_SUCH_TAG_SET_MESSAGE: &str = "The TagSet does not exist";

/// The code a read of a key that holds no object is refused with, and its fixed sentence
/// (Amazon S3 API Reference, *Error responses*), under HTTP 404.
const NO_SUCH_KEY_CODE: &str = "NoSuchKey";
/// See [`NO_SUCH_KEY_CODE`].
const NO_SUCH_KEY_MESSAGE: &str = "The specified key does not exist.";

/// The code S3 answers a completion naming a part it cannot match (Amazon S3 API Reference,
/// *Error responses*), and the fixed sentence beside it — two spaces between its sentences,
/// as that entry publishes it.
const INVALID_PART_CODE: &str = "InvalidPart";
/// See [`INVALID_PART_CODE`].
const INVALID_PART_MESSAGE: &str =
    "One or more of the specified parts could not be found.  The part may not have been \
     uploaded, or the specified entity tag may not match the part's entity tag.";

/// The status every refusal in this suite is rendered with.
const REFUSAL_STATUS: u16 = 400;

/// The status a read of something that is not there is refused with.
const ABSENT_STATUS: u16 = 404;

/// The media type an S3 error document is served as.
const XML_MEDIA_TYPE: &str = "application/xml";

/// The namespace botocore puts on an S3 request payload.
const XMLNS: &str = "http://s3.amazonaws.com/doc/2006-03-01/";

/// The object the object-scoped rows address.
const OBJECT_KEY: &str = "reports/summary.csv";

/// The tag-set document a well-formed write carries, as one line.
fn tagging_document(key: &str, value: &str) -> String {
    format!(
        "<Tagging><TagSet><Tag><Key>{key}</Key><Value>{value}</Value></Tag></TagSet></Tagging>"
    )
}

/// One ill-formed-document row: which fault the body carries, and the request that carries it.
struct Row {
    case: &'static str,
    method: &'static str,
    /// The path and query, with the bucket already interpolated.
    target: String,
    body: String,
}

/// The rows: one per form of ill-formedness, spread over the documents and the operations
/// that carry them.
fn rows(name: &str) -> Vec<Row> {
    let tagging = tagging_document("team", "platform");
    vec![
        Row {
            case: "a closing tag naming another element",
            method: "PUT",
            target: format!("/{name}?tagging"),
            body: "<Tagging><TagSet><Tag><Key>team</Value><Value>platform</Value></Tag>\
                   </TagSet></Tagging>"
                .to_string(),
        },
        Row {
            case: "a root element nothing closes",
            method: "PUT",
            target: format!("/{name}?tagging"),
            body: "<Tagging><TagSet><Tag><Key>team</Key><Value>platform</Value></Tag></TagSet>"
                .to_string(),
        },
        Row {
            case: "content after the root element",
            method: "PUT",
            target: format!("/{name}?tagging"),
            body: format!("{tagging}trailing"),
        },
        Row {
            case: "a second root element",
            method: "PUT",
            target: format!("/{name}?tagging"),
            body: format!("{tagging}{tagging}"),
        },
        Row {
            case: "an entity reference that never ends",
            method: "PUT",
            target: format!("/{name}/{OBJECT_KEY}?tagging"),
            body: "<Tagging><TagSet><Tag><Key>team</Key><Value>a&amp</Value></Tag></TagSet>\
                   </Tagging>"
                .to_string(),
        },
        Row {
            case: "a start tag that is never finished",
            method: "PUT",
            target: format!("/{name}/{OBJECT_KEY}?tagging"),
            body: "<Tagging><TagSet><Tag><Key>team</Key><Value>platform</Value></Tag></TagSet\
                   ></Tagging"
                .to_string(),
        },
        Row {
            case: "an end tag that closes nothing",
            method: "POST",
            target: format!("/{name}?delete"),
            body: format!(
                "<Delete><Object><Key>{OBJECT_KEY}</Key></Object></Delete></Delete>"
            ),
        },
        Row {
            case: "a rule container nothing closes",
            method: "PUT",
            target: format!("/{name}?cors"),
            body: "<CORSConfiguration><CORSRule><AllowedMethod>GET</AllowedMethod>\
                   <AllowedOrigin>*</AllowedOrigin></CORSRule>"
                .to_string(),
        },
        Row {
            case: "a body that is no markup at all",
            method: "PUT",
            target: format!("/{name}?cors"),
            body: "not a document".to_string(),
        },
    ]
}

/// Assert that `answer` is the refusal S3 answers a document that is not well-formed with.
fn assert_malformed_xml(answer: &Answer, case: &str) {
    assert_eq!(
        answer.status, REFUSAL_STATUS,
        "case {case:?}: expected HTTP {REFUSAL_STATUS}, got {} with body {:?}",
        answer.status,
        text(answer)
    );
    assert_eq!(
        answer.error_code(),
        MALFORMED_XML_CODE,
        "case {case:?}: expected the code {MALFORMED_XML_CODE:?}, got {:?} in {:?}",
        answer.error_code(),
        text(answer)
    );
    assert_eq!(
        answer.error_message(),
        MALFORMED_XML_MESSAGE,
        "case {case:?}: expected the fixed sentence {MALFORMED_XML_MESSAGE:?}, got {:?}",
        answer.error_message()
    );
}

/// `GET /<bucket>?tagging` — `GetBucketTagging`.
async fn get_bucket_tagging(router: &MultiServiceRouter, name: &str) -> Answer {
    send(router, "GET", &format!("/{name}?tagging"), &[], "").await
}

/// `PUT /<bucket>?tagging` — `PutBucketTagging`, with `body` as the document.
async fn put_bucket_tagging(router: &MultiServiceRouter, name: &str, body: &str) -> Answer {
    send(router, "PUT", &format!("/{name}?tagging"), &[], body).await
}

#[tokio::test]
async fn an_ill_formed_document_is_refused_as_malformed_xml() {
    let router = router();
    let name = "xml-well-formedness-refusals";
    bucket(&router, name).await;
    let written = put_object(&router, name, OBJECT_KEY, b"one,two\n", &[]).await;
    assert_eq!(
        written.status, 200,
        "the object the object-scoped rows address must be written first, got {} with body {:?}",
        written.status,
        text(&written)
    );

    for row in rows(name) {
        let answer = send(&router, row.method, &row.target, &[], &row.body).await;
        assert_malformed_xml(&answer, row.case);
    }

    // Nothing any of those requests addressed changed. The bucket was never tagged, so the
    // read of its tag set is refused rather than reporting one the refused write would have
    // stored.
    let tags = get_bucket_tagging(&router, name).await;
    assert_eq!(
        tags.status, ABSENT_STATUS,
        "case \"the refused bucket tag-set writes\": expected HTTP {ABSENT_STATUS} from the \
         read of a bucket that was never tagged, got {} with body {:?}",
        tags.status,
        text(&tags)
    );
    assert_eq!(
        tags.error_code(),
        NO_SUCH_TAG_SET_CODE,
        "case \"the refused bucket tag-set writes\": expected the code \
         {NO_SUCH_TAG_SET_CODE:?}, got {:?} in {:?}",
        tags.error_code(),
        text(&tags)
    );
    assert_eq!(
        tags.error_message(),
        NO_SUCH_TAG_SET_MESSAGE,
        "case \"the refused bucket tag-set writes\": expected the fixed sentence \
         {NO_SUCH_TAG_SET_MESSAGE:?}, got {:?}",
        tags.error_message()
    );

    // The object's own tag set is empty too, and the object the refused batch delete named is
    // still there.
    let object_tags = send(
        &router,
        "GET",
        &format!("/{name}/{OBJECT_KEY}?tagging"),
        &[],
        "",
    )
    .await;
    assert!(
        object_tags.elements("Key").is_empty(),
        "case \"the refused object tag-set writes\": the object must carry no tag, got {:?}",
        text(&object_tags)
    );
    let head = send(&router, "HEAD", &format!("/{name}/{OBJECT_KEY}"), &[], "").await;
    assert_eq!(
        head.status, 200,
        "case \"the refused batch delete\": the object it named must still be there, got {}",
        head.status
    );

    // And the CORS configuration the refused rule container would have stored is not there.
    let cors = send(&router, "GET", &format!("/{name}?cors"), &[], "").await;
    assert_eq!(
        cors.status, ABSENT_STATUS,
        "case \"the refused CORS write\": expected HTTP {ABSENT_STATUS} from the read of a \
         bucket carrying no CORS configuration, got {} with body {:?}",
        cors.status,
        text(&cors)
    );
}

#[tokio::test]
async fn an_ill_formed_document_leaves_the_state_a_served_one_wrote() {
    let router = router();
    let name = "xml-well-formedness-unchanged";
    bucket(&router, name).await;

    // A well-formed write first, read back through the operation that reports it.
    let stored = put_bucket_tagging(&router, name, &tagging_document("team", "platform")).await;
    assert_eq!(
        stored.status, 204,
        "case \"the served write\": expected HTTP 204, got {} with body {:?}",
        stored.status,
        text(&stored)
    );
    let read = get_bucket_tagging(&router, name).await;
    assert_eq!(
        read.elements("Key"),
        vec!["team".to_string()],
        "case \"the served write\": the bucket must report the tag that was stored, got {:?}",
        text(&read)
    );

    // Then an ill-formed one, naming another value for the same key: the refusal leaves the
    // tag set exactly as the served write left it.
    let refused = put_bucket_tagging(
        &router,
        name,
        "<Tagging><TagSet><Tag><Key>team</Key><Value>replaced</Value></Tag></TagSet>",
    )
    .await;
    assert_malformed_xml(&refused, "an ill-formed replacement of a stored tag set");
    let after = get_bucket_tagging(&router, name).await;
    assert_eq!(
        after.elements("Value"),
        vec!["platform".to_string()],
        "case \"an ill-formed replacement of a stored tag set\": the stored value must be \
         unchanged, got {:?}",
        text(&after)
    );
}

/// One well-formed-document row: a legal form the same tag-set document may take, and the
/// tag set it states.
struct WellFormed {
    case: &'static str,
    body: String,
    /// The `(key, value)` pairs the document states, empty for a document that states a tag
    /// set with no tag in it.
    tags: Vec<(&'static str, &'static str)>,
}

/// The rows: the forms XML 1.0 admits around and inside the same document.
fn well_formed_rows() -> Vec<WellFormed> {
    vec![
        WellFormed {
            case: "the document alone",
            body: tagging_document("team", "platform"),
            tags: vec![("team", "platform")],
        },
        WellFormed {
            case: "an XML declaration ahead of it",
            body: format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>{}",
                tagging_document("team", "platform")
            ),
            tags: vec![("team", "platform")],
        },
        WellFormed {
            case: "the namespace an SDK puts on it",
            body: format!(
                "<Tagging xmlns=\"{XMLNS}\"><TagSet><Tag><Key>team</Key>\
                 <Value>platform</Value></Tag></TagSet></Tagging>"
            ),
            tags: vec![("team", "platform")],
        },
        WellFormed {
            case: "indentation and line breaks",
            body: "<Tagging>\n  <TagSet>\n    <Tag>\n      <Key>team</Key>\n      \
                   <Value>platform</Value>\n    </Tag>\n  </TagSet>\n</Tagging>\n"
                .to_string(),
        tags: vec![("team", "platform")],
        },
        WellFormed {
            case: "a comment inside it",
            body: "<Tagging><!-- the owning team --><TagSet><Tag><Key>team</Key>\
                   <Value>platform</Value></Tag></TagSet></Tagging>"
                .to_string(),
            tags: vec![("team", "platform")],
        },
        WellFormed {
            case: "a value in a CDATA section",
            body: "<Tagging><TagSet><Tag><Key>team</Key><Value><![CDATA[platform]]></Value>\
                   </Tag></TagSet></Tagging>"
                .to_string(),
            tags: vec![("team", "platform")],
        },
        WellFormed {
            case: "a byte-order mark ahead of it",
            body: format!(
                "\u{feff}{}",
                tagging_document("team", "platform")
            ),
            tags: vec![("team", "platform")],
        },
        WellFormed {
            case: "layout after the root element",
            body: format!("{}\n\n", tagging_document("team", "platform")),
            tags: vec![("team", "platform")],
        },
        WellFormed {
            case: "a self-closing container",
            body: "<Tagging><TagSet/></Tagging>".to_string(),
            tags: Vec::new(),
        },
    ]
}

#[tokio::test]
async fn every_well_formed_shape_of_the_same_document_is_served() {
    for row in well_formed_rows() {
        let WellFormed { case, body, tags } = row;
        let router = router();
        let name = "xml-well-formedness-served";
        bucket(&router, name).await;

        let answer = put_bucket_tagging(&router, name, &body).await;
        assert_eq!(
            answer.status, 204,
            "case {case:?}: expected the write to be served with HTTP 204, got {} with body \
             {:?}",
            answer.status,
            text(&answer)
        );

        let read = get_bucket_tagging(&router, name).await;
        match tags.is_empty() {
            // A tag set with no tag in it is no tag set at all, so the read is refused.
            true => assert_eq!(
                read.error_code(),
                NO_SUCH_TAG_SET_CODE,
                "case {case:?}: a tag set with no tag must leave the bucket untagged, got \
                 {:?}",
                text(&read)
            ),
            false => {
                let expected_keys: Vec<String> =
                    tags.iter().map(|(key, _)| (*key).to_string()).collect();
                let expected_values: Vec<String> =
                    tags.iter().map(|(_, value)| (*value).to_string()).collect();
                assert_eq!(
                    read.elements("Key"),
                    expected_keys,
                    "case {case:?}: expected the keys {expected_keys:?}, got {:?}",
                    text(&read)
                );
                assert_eq!(
                    read.elements("Value"),
                    expected_values,
                    "case {case:?}: expected the values {expected_values:?}, got {:?}",
                    text(&read)
                );
            }
        }
    }
}

#[tokio::test]
async fn an_ill_formed_completion_leaves_the_upload_open_for_the_valid_retry() {
    let router = router();
    let name = "xml-well-formedness-completion";
    bucket(&router, name).await;
    let key = "parts/joined.txt";
    let part = b"the whole of this object arrived in one part\n";

    let upload_id = initiate(&router, name, key, &[]).await;
    let etag = upload_part(&router, name, key, &upload_id, 1, part).await;
    let valid = checksummed_completion_payload(&[(1, etag, None)]);

    // The same list, truncated: the root element nothing closes.
    let truncated = valid
        .strip_suffix("</CompleteMultipartUpload>")
        .expect("the completion payload must close its root element")
        .to_string();
    let refused = complete(&router, name, key, &upload_id, &truncated, &[]).await;
    assert_malformed_xml(&refused, "a completion document nothing closes");

    // No object was assembled from a list the service never read: both reads of the key are
    // refused, and the read with a body names the key it is about in S3's own error document.
    let read = get_object(&router, name, key, "", &[]).await;
    assert_eq!(
        read.status, ABSENT_STATUS,
        "case \"a completion document nothing closes\": expected HTTP {ABSENT_STATUS} from \
         the read of the key, got {} with body {:?}",
        read.status,
        text(&read)
    );
    assert_eq!(
        read.error_code(),
        NO_SUCH_KEY_CODE,
        "case \"a completion document nothing closes\": expected the code \
         {NO_SUCH_KEY_CODE:?}, got {:?} in {:?}",
        read.error_code(),
        text(&read)
    );
    assert_eq!(
        read.error_message(),
        NO_SUCH_KEY_MESSAGE,
        "case \"a completion document nothing closes\": expected the fixed sentence \
         {NO_SUCH_KEY_MESSAGE:?}, got {:?}",
        read.error_message()
    );
    assert_eq!(
        read.element("Key").as_deref(),
        Some(key),
        "case \"a completion document nothing closes\": the refusal must name the key it is \
         about, got {:?}",
        text(&read)
    );
    assert_eq!(
        read.header("content-type").as_deref(),
        Some(XML_MEDIA_TYPE),
        "case \"a completion document nothing closes\": the refusal must be served as \
         {XML_MEDIA_TYPE:?}, got {:?}",
        read.header("content-type")
    );
    let head = send(&router, "HEAD", &format!("/{name}/{key}"), &[], "").await;
    assert_eq!(
        head.status, ABSENT_STATUS,
        "case \"a completion document nothing closes\": expected HTTP {ABSENT_STATUS} from \
         the HEAD of the key, got {}",
        head.status
    );
    assert_eq!(
        head.header("content-type").as_deref(),
        Some(XML_MEDIA_TYPE),
        "case \"a completion document nothing closes\": the HEAD refusal must be served as \
         {XML_MEDIA_TYPE:?}, got {:?}",
        head.header("content-type")
    );

    // The upload is still in progress, so the valid retry — the recovery path a client takes
    // after this refusal — completes, and the object it assembles reads back.
    let listed = send(
        &router,
        "GET",
        &format!("/{name}/{key}?uploadId={upload_id}&x-id=ListParts"),
        &[],
        "",
    )
    .await;
    assert_eq!(
        listed.elements("PartNumber"),
        vec!["1".to_string()],
        "case \"a completion document nothing closes\": the upload must still hold its part, \
         got {:?}",
        text(&listed)
    );

    let completed = complete(&router, name, key, &upload_id, &valid, &[]).await;
    assert_eq!(
        completed.status, 200,
        "case \"the valid retry\": expected HTTP 200, got {} with body {:?}",
        completed.status,
        text(&completed)
    );
    assert_eq!(
        completed.element("Key").as_deref(),
        Some(key),
        "case \"the valid retry\": the result must name the key, got {:?}",
        text(&completed)
    );
    assert_eq!(
        completed.element("Bucket").as_deref(),
        Some(name),
        "case \"the valid retry\": the result must name the bucket, got {:?}",
        text(&completed)
    );
    let location = completed
        .element("Location")
        .unwrap_or_else(|| text(&completed));
    assert!(
        location.contains(&format!("//{name}."))
            && location.ends_with(&key.replace('/', "%2F")),
        "case \"the valid retry\": the result's Location must address the assembled object \
         virtual-hosted, got {location:?}"
    );
    assert!(
        completed.element("ETag").is_some(),
        "case \"the valid retry\": the result must carry the object's entity tag, got {:?}",
        text(&completed)
    );
    let served = get_object(&router, name, key, "", &[]).await;
    assert_eq!(
        served.status, 200,
        "case \"the valid retry\": the assembled object must be served, got {} with body {:?}",
        served.status,
        text(&served)
    );
    assert_eq!(
        served.body.as_ref(),
        part,
        "case \"the valid retry\": the object must carry the part's bytes, got {:?}",
        text(&served)
    );
}

#[tokio::test]
async fn a_completion_naming_a_part_by_a_digest_that_is_not_the_parts_is_refused() {
    // Every algorithm a part's digest can be computed under, from the catalog this test crate
    // derives from `ChecksumAlgorithm` ([`super::multipart_part_checksums::ALGORITHMS`]), so
    // the rule is asserted over the whole space rather than over the one value a recording
    // happened to name.
    for algorithm in ALGORITHMS {
        let router = router();
        let name = "xml-well-formedness-part-digest";
        bucket(&router, name).await;
        let key = format!("parts/{}.bin", algorithm.to_ascii_lowercase());
        let part = format!("the bytes of the part named under {algorithm}\n").into_bytes();

        let upload_id = initiate(
            &router,
            name,
            &key,
            &[("x-amz-checksum-algorithm", algorithm)],
        )
        .await;
        let etag = upload_part(&router, name, &key, &upload_id, 1, &part).await;
        let element = format!("Checksum{algorithm}");

        // A digest of OTHER bytes: well-formed for the algorithm, and not the digest of the
        // part the upload holds under this number.
        let elsewhere: NamedPart = (
            1,
            etag.clone(),
            Some((element.clone(), digest(algorithm, b"not the part's bytes"))),
        );
        let refused = complete(
            &router,
            name,
            &key,
            &upload_id,
            &checksummed_completion_payload(&[elsewhere]),
            &[],
        )
        .await;
        assert_eq!(
            refused.status, REFUSAL_STATUS,
            "case {algorithm:?}: expected HTTP {REFUSAL_STATUS} from a completion naming the \
             part by another digest, got {} with body {:?}",
            refused.status,
            text(&refused)
        );
        assert_eq!(
            refused.error_code(),
            INVALID_PART_CODE,
            "case {algorithm:?}: expected the code {INVALID_PART_CODE:?}, got {:?} in {:?}",
            refused.error_code(),
            text(&refused)
        );
        assert_eq!(
            refused.error_message(),
            INVALID_PART_MESSAGE,
            "case {algorithm:?}: expected the fixed sentence {INVALID_PART_MESSAGE:?}, got {:?}",
            refused.error_message()
        );
        assert_eq!(
            refused.element("PartNumber").as_deref(),
            Some("1"),
            "case {algorithm:?}: the refusal must name the part it is about, got {:?}",
            text(&refused)
        );

        // Nothing was assembled, and the upload is still there for the completion that names
        // the part by the digest its own bytes have.
        let head = send(&router, "HEAD", &format!("/{name}/{key}"), &[], "").await;
        assert_eq!(
            head.status, ABSENT_STATUS,
            "case {algorithm:?}: expected HTTP {ABSENT_STATUS} from the HEAD of the key the \
             refused completion addressed, got {}",
            head.status
        );
        let named: NamedPart = (1, etag, Some((element, digest(algorithm, &part))));
        let completed = complete(
            &router,
            name,
            &key,
            &upload_id,
            &checksummed_completion_payload(&[named]),
            &[],
        )
        .await;
        assert_eq!(
            completed.status, 200,
            "case {algorithm:?}: expected the completion naming the part's own digest to be \
             served, got {} with body {:?}",
            completed.status,
            text(&completed)
        );
        let served = get_object(&router, name, &key, "", &[]).await;
        assert_eq!(
            served.status, 200,
            "case {algorithm:?}: the assembled object must be served, got {} with body {:?}",
            served.status,
            text(&served)
        );
    }
}
