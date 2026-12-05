// SPDX-License-Identifier: CC0-1.0

//! A value refused in a HEADER or a QUERY PARAMETER is answered in S3's own envelope.
//!
//! The rule under test: when a value that arrived outside the request document is refused,
//! the answer carries the `<Code>` S3 publishes for that refusal, that error class's own
//! FIXED sentence, and the class's contextual members filled from the request — the
//! `<ArgumentName>` / `<ArgumentValue>` pair naming the field as the API publishes it and the
//! value as sent, the `<TagKey>` / `<TagValue>` pair for a refusal about one tag, the
//! `<Size>` / `<MaxSizeAllowed>` pair for one refused on its size. Never a constraint clause
//! naming the internal member path the value travelled on, never a codec's parse diagnostic,
//! and never the framework's own generic code: an XML-aware client branches on the `<Code>`
//! and reads "which argument" out of those members, and a member path or a Rust type name is
//! nothing the caller wrote.
//!
//! The tables span what the rule generalises over rather than one recorded request:
//!
//! * the copy-header table over the HEADER whose value the model confines to a published set
//!   (the three copy directives, the two Object Lock members and the encryption method) and,
//!   per header, over several values outside that set — a published value of another member,
//!   a differently-cased spelling of a published one, a word, and one carrying the XML
//!   metacharacters the envelope itself is written in — plus the published values that are
//!   SERVED, so the rows are about being outside the set;
//! * the object-write table over the WRITE that carries the same header (the one-shot write
//!   and the multipart initiation), so one header is refused the same way wherever it
//!   arrives;
//! * the page-bound table over the TEXT a caller can state an integer parameter with (words,
//!   a decimal, a hexadecimal literal, an exponent, a number past the member's own type) and
//!   over the two ends of the published range and one step past each, beside the text that
//!   states no bound at all and is served;
//! * the annotation-name table over the SIZE of the name past the published maximum and over
//!   the CALL the name arrives on (the write, the read, the delete);
//! * the part-number table over each end of the published range, one step past each, a
//!   negative number and a number far past it;
//! * the listing-attribute table over the three listings that bind the header and over where
//!   in the header the unpublished name sits (alone, after a published one);
//! * and the directory-bucket table over the ZONAL surface's own wordings: the session mode
//!   outside its set, and a continuation token inside the published length bounds that names
//!   no page beside one past those bounds.
//!
//! Every assertion drives a real HTTP request through the router (the harness the
//! bucket-lifecycle and object suites in this crate own), so what is pinned is the wire
//! document.

use smithy_server_runtime::MultiServiceRouter;

use super::bucket_lifecycle::{router, send, send_bytes, send_bytes_signed, Answer};
use super::directory_bucket_sessions_and_appends::directory_bucket;
use super::object_and_tagging_roundtrip::{bucket, put_object, text};
use super::object_annotation_removal::delete_annotation;
use super::object_annotations::{get_annotation, put_annotation};

/// The bytes every object in this suite holds.
const BODY: &[u8] = b"refusal-envelope-subject";

/// The code S3 answers a value a request FIELD cannot carry with.
const INVALID_ARGUMENT: &str = "InvalidArgument";

/// The code S3 answers a request it cannot carry out as given with.
const INVALID_REQUEST: &str = "InvalidRequest";

/// The code S3 answers a tag that does not pass input validation with.
const INVALID_TAG: &str = "InvalidTag";

/// Text no refusal of this service may carry: the framework's own constraint clause, the
/// internal member path it names, and the generic code an XML-aware client cannot classify.
const LEAKED_TEXT: [&str; 4] = [
    "failed to satisfy constraint",
    "enum value set",
    "ValidationException",
    "invalid digit found in string",
];

/// Assert `answer` is a 400 whose code, message and argument pair are the ones given, and
/// that it leaks none of [`LEAKED_TEXT`].
fn assert_refusal(
    case: &str,
    answer: &Answer,
    code: &str,
    message: &str,
    argument: Option<(&str, &str)>,
) {
    assert_eq!(
        answer.status, 400,
        "case {case:?}: expected HTTP 400, got {} with body {:?}",
        answer.status,
        text(answer)
    );
    assert_eq!(
        answer.error_code(),
        code,
        "case {case:?}: expected the {code:?} code, got {:?} with body {:?}",
        answer.error_code(),
        text(answer)
    );
    assert_eq!(
        answer.error_message(),
        message,
        "case {case:?}: expected the published sentence {message:?}, got {:?}",
        answer.error_message()
    );
    if let Some((name, value)) = argument {
        assert_eq!(
            answer.element("ArgumentName").as_deref(),
            Some(name),
            "case {case:?}: the document must name the field it rejected, got {:?} in {:?}",
            answer.element("ArgumentName"),
            text(answer)
        );
        assert_eq!(
            answer.element("ArgumentValue").as_deref(),
            Some(value),
            "case {case:?}: the document must echo the value as sent, got {:?} in {:?}",
            answer.element("ArgumentValue"),
            text(answer)
        );
    }
    let body = text(answer);
    for leaked in LEAKED_TEXT {
        assert!(
            !body.contains(leaked),
            "case {case:?}: a refusal must not carry {leaked:?}, got {body:?}"
        );
    }
    // The document a client parses: every element the envelope opens is closed, which a value
    // carrying XML metacharacters can only leave true if the serializer escaped it.
    assert_eq!(
        body.matches("<Error>").count(),
        body.matches("</Error>").count(),
        "case {case:?}: the error document must stay well formed, got {body:?}"
    );
}

/// One row of the enum-header table: the header as the API publishes it, the value sent, the
/// code and the sentence the refusal carries.
struct HeaderRow {
    /// The header the value arrived in.
    header: &'static str,
    /// The value, outside the set the header's member publishes.
    value: &'static str,
    /// The `<Code>` of the refusal.
    code: &'static str,
    /// Its fixed `<Message>`.
    message: &'static str,
}

/// The sentence S3 states for a copy whose annotation directive names none, which spells the
/// values `AnnotationDirective` publishes (`[COPY, EXCLUDE]`).
const ANNOTATION_DIRECTIVE_MESSAGE: &str =
    "The annotation directive is not valid. Valid values are COPY and EXCLUDE.";

/// The sentence for an Object Lock mode outside `ObjectLockMode` (`[GOVERNANCE, COMPLIANCE]`).
const OBJECT_LOCK_MODE_MESSAGE: &str = "Unknown wormMode directive.";

/// The sentence for a legal hold status outside `ObjectLockLegalHoldStatus` (`[ON, OFF]`).
const LEGAL_HOLD_MESSAGE: &str = "Legal Hold must be either of 'ON' or 'OFF'";

/// The sentence for an encryption method outside `ServerSideEncryption`.
const ENCRYPTION_METHOD_MESSAGE: &str = "The encryption method specified is not supported";

/// The headers a COPY carries whose value the model confines to a published set, each with a
/// value outside it — several per header, differing along HOW the value is outside the set.
const COPY_HEADER_ROWS: [HeaderRow; 15] = [
    HeaderRow {
        header: "x-amz-object-annotation-directive",
        value: "REPLACE",
        code: INVALID_ARGUMENT,
        message: ANNOTATION_DIRECTIVE_MESSAGE,
    },
    // A value carrying the XML metacharacters the envelope itself is written in: the document
    // has to ESCAPE what it echoes, so a caller-chosen value cannot break the document it is
    // reported in.
    HeaderRow {
        header: "x-amz-object-annotation-directive",
        value: "<COPY>&'quoted'",
        code: INVALID_ARGUMENT,
        message: ANNOTATION_DIRECTIVE_MESSAGE,
    },
    HeaderRow {
        header: "x-amz-object-annotation-directive",
        value: "copy",
        code: INVALID_ARGUMENT,
        message: ANNOTATION_DIRECTIVE_MESSAGE,
    },
    HeaderRow {
        header: "x-amz-object-annotation-directive",
        value: "EXCLUDE_ALL",
        code: INVALID_ARGUMENT,
        message: ANNOTATION_DIRECTIVE_MESSAGE,
    },
    HeaderRow {
        header: "x-amz-metadata-directive",
        value: "MERGE",
        code: INVALID_ARGUMENT,
        message: "Unknown metadata directive.",
    },
    HeaderRow {
        header: "x-amz-metadata-directive",
        value: "replace",
        code: INVALID_ARGUMENT,
        message: "Unknown metadata directive.",
    },
    HeaderRow {
        header: "x-amz-tagging-directive",
        value: "MERGE",
        code: INVALID_ARGUMENT,
        message: "Unknown tagging directive.",
    },
    HeaderRow {
        header: "x-amz-object-lock-mode",
        value: "LEGALHOLD",
        code: INVALID_ARGUMENT,
        message: OBJECT_LOCK_MODE_MESSAGE,
    },
    HeaderRow {
        header: "x-amz-object-lock-mode",
        value: "governance",
        code: INVALID_ARGUMENT,
        message: OBJECT_LOCK_MODE_MESSAGE,
    },
    HeaderRow {
        header: "x-amz-object-lock-mode",
        value: "RETAIN",
        code: INVALID_ARGUMENT,
        message: OBJECT_LOCK_MODE_MESSAGE,
    },
    HeaderRow {
        header: "x-amz-object-lock-legal-hold",
        value: "HOLD",
        code: INVALID_ARGUMENT,
        message: LEGAL_HOLD_MESSAGE,
    },
    HeaderRow {
        header: "x-amz-object-lock-legal-hold",
        value: "on",
        code: INVALID_ARGUMENT,
        message: LEGAL_HOLD_MESSAGE,
    },
    HeaderRow {
        header: "x-amz-object-lock-legal-hold",
        value: "TRUE",
        code: INVALID_ARGUMENT,
        message: LEGAL_HOLD_MESSAGE,
    },
    HeaderRow {
        header: "x-amz-server-side-encryption",
        value: "aws:kms:sha256",
        code: INVALID_ARGUMENT,
        message: ENCRYPTION_METHOD_MESSAGE,
    },
    HeaderRow {
        header: "x-amz-server-side-encryption",
        value: "AES128",
        code: INVALID_ARGUMENT,
        message: ENCRYPTION_METHOD_MESSAGE,
    },
];

/// `PUT /<bucket>/<destination>` copying `source` with one extra header.
async fn copy_object(
    router: &MultiServiceRouter,
    name: &str,
    source: &str,
    destination: &str,
    header: (&str, &str),
) -> Answer {
    send_bytes(
        router,
        "PUT",
        &format!("/{name}/{destination}"),
        &[
            ("x-amz-copy-source", &format!("/{name}/{source}")),
            header,
        ],
        b"",
    )
    .await
}

#[tokio::test]
async fn a_copy_header_outside_its_published_set_names_the_header_and_echoes_the_value() {
    let router = router();
    let name = "refusal-envelopes-copy";
    bucket(&router, name).await;
    let source = put_object(&router, name, "source.bin", BODY, &[]).await;
    assert_eq!(
        source.status, 200,
        "the copy source must be stored first, got {} with body {:?}",
        source.status,
        text(&source)
    );

    for (index, row) in COPY_HEADER_ROWS.iter().enumerate() {
        let case = format!("{}: {}", row.header, row.value);
        let destination = format!("copied-{index}.bin");
        let answer = copy_object(
            &router,
            name,
            "source.bin",
            &destination,
            (row.header, row.value),
        )
        .await;
        assert_refusal(
            &case,
            &answer,
            row.code,
            row.message,
            Some((row.header, row.value)),
        );
        // A refused copy writes nothing: the destination holds no object afterwards.
        let read = send_bytes(
            &router,
            "GET",
            &format!("/{name}/{destination}"),
            &[],
            b"",
        )
        .await;
        assert_eq!(
            read.status, 404,
            "case {case:?}: a refused copy must store nothing, got {} with body {:?}",
            read.status,
            text(&read)
        );
    }

    // And the values the set DOES publish are served, so every row above is about being
    // outside it rather than about the header being there at all.
    for (case, value) in [
        ("the directive that copies annotations", "COPY"),
        ("the directive that excludes them", "EXCLUDE"),
    ] {
        let served = copy_object(
            &router,
            name,
            "source.bin",
            &format!("served-{value}.bin"),
            ("x-amz-object-annotation-directive", value),
        )
        .await;
        assert_eq!(
            served.status, 200,
            "case {case:?}: a published directive must be served, got {} with body {:?}",
            served.status,
            text(&served)
        );
    }
}

/// `POST /<bucket>/<key>?uploads` — `CreateMultipartUpload`, with the case's own headers.
async fn initiate(
    router: &MultiServiceRouter,
    name: &str,
    key: &str,
    headers: &[(&str, &str)],
) -> Answer {
    send(router, "POST", &format!("/{name}/{key}?uploads"), headers, "").await
}

#[tokio::test]
async fn an_object_write_header_outside_its_published_set_is_refused_the_same_way_on_every_write() {
    let router = router();
    let name = "refusal-envelopes-writes";
    bucket(&router, name).await;

    // The ENCRYPTION METHOD is bound by every write, so the refusal is the same on each: the
    // rows differ along the write that carried it and along the value.
    for (index, value) in ["aws:kms:sha256", "AES128", "none"].iter().enumerate() {
        let header = ("x-amz-server-side-encryption", *value);
        let written = put_object(&router, name, &format!("sse-{index}.bin"), BODY, &[header]).await;
        assert_refusal(
            &format!("PutObject with x-amz-server-side-encryption: {value}"),
            &written,
            INVALID_ARGUMENT,
            ENCRYPTION_METHOD_MESSAGE,
            Some(("x-amz-server-side-encryption", value)),
        );
        let initiated = initiate(&router, name, &format!("sse-upload-{index}.bin"), &[header]).await;
        assert_refusal(
            &format!("CreateMultipartUpload with x-amz-server-side-encryption: {value}"),
            &initiated,
            INVALID_ARGUMENT,
            ENCRYPTION_METHOD_MESSAGE,
            Some(("x-amz-server-side-encryption", value)),
        );
    }

    // The CHECKSUM TYPE the initiation asks for: a value outside `ChecksumType`
    // (`[COMPOSITE, FULL_OBJECT]`) is a request S3 cannot carry out, named by the HEADER.
    let expected = "Value for x-amz-checksum-type header is invalid.";
    for (index, value) in ["PER_PART", "composite", "FULL-OBJECT", "SHA256"]
        .iter()
        .enumerate()
    {
        let initiated = initiate(
            &router,
            name,
            &format!("checksum-type-{index}.bin"),
            &[
                ("x-amz-checksum-algorithm", "CRC32"),
                ("x-amz-checksum-type", value),
            ],
        )
        .await;
        assert_refusal(
            &format!("x-amz-checksum-type: {value}"),
            &initiated,
            INVALID_REQUEST,
            expected,
            None,
        );
    }

    // And the two published types are served, so the rows above are about the value.
    for value in ["COMPOSITE", "FULL_OBJECT"] {
        let initiated = initiate(
            &router,
            name,
            &format!("checksum-type-served-{value}.bin"),
            &[
                ("x-amz-checksum-algorithm", "CRC32"),
                ("x-amz-checksum-type", value),
            ],
        )
        .await;
        assert_eq!(
            initiated.status, 200,
            "case {value:?}: a published checksum type must be served, got {} with body {:?}",
            initiated.status,
            text(&initiated)
        );
    }
}

#[tokio::test]
async fn an_inline_tag_value_outside_the_tag_charset_is_refused_as_that_tag_not_as_the_header() {
    let router = router();
    let name = "refusal-envelopes-tagging";
    bucket(&router, name).await;

    // The header DECODES — each pair is a tag — and it is the tag's VALUE that carries a
    // character the published tag restrictions do not allow, so the refusal is about the TAG:
    // `InvalidTag`, the value half's own sentence, and the `<TagKey>` / `<TagValue>` pair
    // naming the tag the caller has to change. The character arrives percent-ESCAPED in every
    // row, which is what makes the header the URL query string it is declared to be and the
    // text it decodes to the tag's; the rows differ along the character and along which pair
    // carries it. One left UNESCAPED is the other refusal, below.
    let expected = "The TagValue you have provided is invalid";
    let rows: [(&str, &str, &str, &str); 4] = [
        (
            "an escaped bracket",
            "summary=two%5Bwords%5D",
            "summary",
            "two[words]",
        ),
        (
            "an escaped parenthesis",
            "note=quarterly%28q3%29",
            "note",
            "quarterly(q3)",
        ),
        ("an escaped emoji", "mood=%F0%9F%98%80", "mood", "\u{1F600}"),
        (
            "a character in the second pair",
            "stage=raw&owner=team%23one",
            "owner",
            "team#one",
        ),
    ];
    for (index, (case, header, key, value)) in rows.iter().enumerate() {
        let written = put_object(
            &router,
            name,
            &format!("tagged-{index}.bin"),
            BODY,
            &[("x-amz-tagging", header)],
        )
        .await;
        let initiated = initiate(
            &router,
            name,
            &format!("tagged-upload-{index}.bin"),
            &[("x-amz-tagging", header)],
        )
        .await;
        for (call, answer) in [("PutObject", &written), ("CreateMultipartUpload", &initiated)] {
            let case = format!("{call}: {case}");
            assert_refusal(&case, answer, INVALID_TAG, expected, None);
            assert_eq!(
                answer.element("TagKey").as_deref(),
                Some(*key),
                "case {case:?}: the document must name the tag it refused, got {:?} in {:?}",
                answer.element("TagKey"),
                text(answer)
            );
            assert_eq!(
                answer.element("TagValue").as_deref(),
                Some(*value),
                "case {case:?}: the document must carry the value half as decoded, got {:?} in \
                 {:?}",
                answer.element("TagValue"),
                text(answer)
            );
        }
    }

    // A header that cannot be READ as the URL query string it is declared to be is the other
    // refusal: the caller has to encode the header, which is what that sentence says. A value
    // half whose escapes decode to no text, a tag named twice, and a value half that left a
    // character LITERAL which the encoding never leaves literal — the `;` and `,` another
    // syntax divides pairs with, and a bracket or a parenthesis from some other serialization.
    let encoding = "The header 'x-amz-tagging' shall be encoded as UTF-8 then URLEncoded URL \
                    query parameters without tag name duplicates.";
    for (case, header) in [
        ("an escape cut short", "project=two%2"),
        ("an escape that is not hexadecimal", "project=two%zz"),
        ("an escape naming no UTF-8 text", "project=%FF"),
        ("the same tag name twice", "project=first&project=second"),
        ("pairs divided by a semicolon", "summary=q3;owner=amy"),
        ("pairs divided by a comma", "summary=q3,owner=amy"),
        ("a bracket left literal", "summary=two[words]"),
        ("a parenthesis left literal", "note=quarterly(q3)"),
    ] {
        let written = put_object(
            &router,
            name,
            "undecodable.bin",
            BODY,
            &[("x-amz-tagging", header)],
        )
        .await;
        assert_refusal(
            case,
            &written,
            INVALID_ARGUMENT,
            encoding,
            Some(("x-amz-tagging", header)),
        );
    }
}

/// `GET /<bucket>/<key>?annotation&x-id=ListObjectAnnotations&max-annotation-results=<text>` —
/// `ListObjectAnnotations` asked for a page bound of exactly `bound`, as the caller spelled it.
async fn list_annotations(
    router: &MultiServiceRouter,
    name: &str,
    key: &str,
    bound: &str,
) -> Answer {
    let uri = format!(
        "/{name}/{key}?annotation&x-id=ListObjectAnnotations&max-annotation-results={bound}"
    );
    send_bytes(router, "GET", &uri, &[], b"").await
}

#[tokio::test]
async fn an_integer_page_bound_that_is_no_integer_names_the_parameter_and_echoes_the_text() {
    let router = router();
    let name = "refusal-envelopes-page-bound";
    bucket(&router, name).await;
    let key = "annotated.bin";
    let stored = put_object(&router, name, key, BODY, &[]).await;
    assert_eq!(
        stored.status, 200,
        "the annotated object must be stored first, got {} with body {:?}",
        stored.status,
        text(&stored)
    );

    // Text that is no integer of the member's own type: a word, a decimal, a hexadecimal
    // literal, an exponent form, and a number past the width that type holds. None of them
    // bounds a page, and the refusal names the QUERY PARAMETER and echoes the text as sent.
    let not_an_integer = "Provided max-annotation-results not an integer or within integer range";
    for value in ["ten", "1.5", "0x10", "1e3", "2147483648", "-"] {
        let answer = list_annotations(&router, name, key, value).await;
        assert_refusal(
            &format!("max-annotation-results={value}"),
            &answer,
            INVALID_ARGUMENT,
            not_an_integer,
            Some(("max-annotation-results", value)),
        );
    }

    // An integer OUTSIDE the range the member publishes (`range {min 1, max 1000}`) is the
    // other refusal of the same parameter: the published BOUNDS, named the same way.
    let outside_bounds = "Argument max-annotation-results must be an integer between 1 and 1000";
    for value in ["0", "-1", "1001", "100000"] {
        let answer = list_annotations(&router, name, key, value).await;
        assert_refusal(
            &format!("max-annotation-results={value}"),
            &answer,
            INVALID_ARGUMENT,
            outside_bounds,
            Some(("max-annotation-results", value)),
        );
    }

    // Both published bounds, and the parameter stated with NO text at all — which bounds no
    // page and is served the page an absent parameter asks for — are served.
    for value in ["1", "1000", ""] {
        let answer = list_annotations(&router, name, key, value).await;
        assert_eq!(
            answer.status, 200,
            "case max-annotation-results={value:?}: expected the listing to be served, got {} \
             with body {:?}",
            answer.status,
            text(&answer)
        );
    }
}

/// The published maximum an annotation name may be, in bytes
/// (`crate::state::MAX_ANNOTATION_NAME_BYTES`, which the delete suite names as 512).
const MAX_ANNOTATION_NAME_BYTES: usize = 512;

#[tokio::test]
async fn an_annotation_name_past_the_published_maximum_names_its_size_and_the_ceiling() {
    let router = router();
    let name = "refusal-envelopes-annotation-name";
    bucket(&router, name).await;
    let key = "annotated.bin";
    let stored = put_object(&router, name, key, BODY, &[]).await;
    assert_eq!(
        stored.status, 200,
        "the annotated object must be stored first, got {} with body {:?}",
        stored.status,
        text(&stored)
    );

    // The rows differ along HOW FAR past the ceiling the name is — one byte, a few, double it
    // — and each is driven through every call that takes an annotation name, so one name is
    // judged and reported the same way wherever it arrives.
    let expected = "Your annotation name is too long.";
    for over in [1_usize, 8, MAX_ANNOTATION_NAME_BYTES] {
        let too_long = "n".repeat(MAX_ANNOTATION_NAME_BYTES + over);
        for (call, answer) in [
            (
                "PutObjectAnnotation",
                put_annotation(&router, name, key, &too_long, b"{}", &[]).await,
            ),
            (
                "GetObjectAnnotation",
                get_annotation(&router, name, key, &too_long).await,
            ),
            (
                "DeleteObjectAnnotation",
                delete_annotation(&router, name, key, &too_long, "", &[]).await,
            ),
        ] {
            let case = format!("{call}: a name {over} bytes past the maximum");
            assert_refusal(&case, &answer, "AnnotationNameTooLong", expected, None);
            assert_eq!(
                answer.element("Size").as_deref(),
                Some(too_long.len().to_string().as_str()),
                "case {case:?}: the document must carry the name's own byte count, got {:?} in \
                 {:?}",
                answer.element("Size"),
                text(&answer)
            );
            assert_eq!(
                answer.element("MaxSizeAllowed").as_deref(),
                Some(MAX_ANNOTATION_NAME_BYTES.to_string().as_str()),
                "case {case:?}: the document must carry the ceiling it was judged against, got \
                 {:?} in {:?}",
                answer.element("MaxSizeAllowed"),
                text(&answer)
            );
        }
    }

    // A name AT the published maximum is not refused for its length: it is a name this API
    // takes, so the delete of one nothing wrote is refused for the annotation instead.
    let at_the_maximum = "n".repeat(MAX_ANNOTATION_NAME_BYTES);
    let answer = delete_annotation(&router, name, key, &at_the_maximum, "", &[]).await;
    assert_ne!(
        answer.error_code(),
        "AnnotationNameTooLong",
        "a name at the published maximum must not be refused for its length, got {:?} with \
         body {:?}",
        answer.error_code(),
        text(&answer)
    );
}

/// The published range a part of a multipart upload is addressed by
/// (`UploadPartRequest$PartNumber`: "a positive integer between 1 and 10,000").
const PART_NUMBER_RANGE: (i64, i64) = (1, 10_000);

#[tokio::test]
async fn a_part_number_outside_the_published_range_names_the_parameter_and_echoes_the_number() {
    let router = router();
    let name = "refusal-envelopes-parts";
    bucket(&router, name).await;
    let key = "assembled.bin";
    let initiated = initiate(&router, name, key, &[]).await;
    assert_eq!(
        initiated.status, 200,
        "the upload must be initiated first, got {} with body {:?}",
        initiated.status,
        text(&initiated)
    );
    let upload_id = initiated
        .element("UploadId")
        .expect("an initiation must report an UploadId");

    let (min, max) = PART_NUMBER_RANGE;
    let expected = format!("Part number must be an integer between {min} and {max}, inclusive");
    // One step past each end of the published range, a negative number and one far past it.
    for number in [min - 1, max + 1, -1, 99_999] {
        let sent = number.to_string();
        let uploaded = send_bytes(
            &router,
            "PUT",
            &format!("/{name}/{key}?partNumber={sent}&uploadId={upload_id}&x-id=UploadPart"),
            &[],
            b"part-bytes",
        )
        .await;
        assert_refusal(
            &format!("partNumber={sent}"),
            &uploaded,
            INVALID_ARGUMENT,
            &expected,
            Some(("partNumber", &sent)),
        );
    }

    // Both ends of the published range address a part, so the rows above are about being
    // outside it.
    for number in [min, max] {
        let uploaded = send_bytes(
            &router,
            "PUT",
            &format!("/{name}/{key}?partNumber={number}&uploadId={upload_id}&x-id=UploadPart"),
            &[],
            b"part-bytes",
        )
        .await;
        assert_eq!(
            uploaded.status, 200,
            "case partNumber={number}: a part number inside the range must be served, got {} \
             with body {:?}",
            uploaded.status,
            text(&uploaded)
        );
    }
}

#[tokio::test]
async fn a_listing_attribute_outside_the_published_set_names_the_header_and_the_entry() {
    let router = router();
    let name = "refusal-envelopes-listings";
    bucket(&router, name).await;

    // `OptionalObjectAttributes` publishes the single-value enum `[RestoreStatus]`, so an
    // entry outside it names no field the listing could report. The rows differ along the
    // entry and along where in the header it sits; each is driven through every listing that
    // binds the header.
    let expected = "Invalid attribute name specified.";
    let rows: [(&str, &str, &str); 4] = [
        ("a near miss", "RestoreState", "RestoreState"),
        ("another casing", "restorestatus", "restorestatus"),
        ("a field of another API", "Checksum", "Checksum"),
        (
            "after a published entry",
            "RestoreStatus, Bogus",
            "Bogus",
        ),
    ];
    for (case, header, refused) in rows {
        for (call, query) in [
            ("ListObjectVersions", "?versions"),
            ("ListObjects", "/"),
            ("ListObjectsV2", "?list-type=2"),
        ] {
            let uri = match query {
                "/" => format!("/{name}/"),
                _ => format!("/{name}{query}"),
            };
            let answer = send_bytes(
                &router,
                "GET",
                &uri,
                &[("x-amz-optional-object-attributes", header)],
                b"",
            )
            .await;
            assert_refusal(
                &format!("{call}: {case}"),
                &answer,
                INVALID_ARGUMENT,
                expected,
                Some(("x-amz-optional-object-attributes", refused)),
            );
        }
    }
}

/// The credential scope a client of the S3 EXPRESS control endpoint presents — the signing
/// name that surface's own endpoint is reached under.
const S3_EXPRESS_AUTHORIZATION: &str = "AWS4-HMAC-SHA256 \
     Credential=emulator-test-key/20260101/us-east-1/s3express/aws4_request, \
     SignedHeaders=host, Signature=not-verified";

/// The host that endpoint is addressed as.
const S3_EXPRESS_CONTROL_HOST: &str = "s3express-control.us-east-1.amazonaws.com";

/// The published length bounds of the directory-bucket listing's continuation token
/// (`DirectoryBucketToken`: `length {min 0, max 1024}`).
const DIRECTORY_BUCKET_TOKEN_MAX_CHARS: usize = 1_024;

/// `GET /?x-id=ListDirectoryBuckets` with `query` appended, signed for the S3 Express control
/// endpoint.
async fn list_directory_buckets(router: &MultiServiceRouter, query: &str) -> Answer {
    send_bytes_signed(
        router,
        S3_EXPRESS_AUTHORIZATION,
        "GET",
        S3_EXPRESS_CONTROL_HOST,
        &format!("/?x-id=ListDirectoryBuckets{query}"),
        &[],
        b"",
    )
    .await
}

#[tokio::test]
async fn the_zonal_surface_words_its_own_header_and_token_refusals() {
    let router = router();
    let name = "refusal-envelopes--use1-az4--x-s3";
    directory_bucket(&router, name, "use1-az4").await;

    // `SessionMode` publishes `[ReadOnly, ReadWrite]`, so a value outside it names no session
    // the surface could create — a request it cannot carry out, named by the HEADER alone.
    let expected = "Invalid header: x-amz-create-session-mode";
    for value in ["WriteOnly", "readonly", "Admin", "READWRITE"] {
        let answer = send(
            &router,
            "GET",
            &format!("/{name}?session"),
            &[("x-amz-create-session-mode", value)],
            "",
        )
        .await;
        assert_refusal(
            &format!("x-amz-create-session-mode: {value}"),
            &answer,
            INVALID_REQUEST,
            expected,
            None,
        );
    }

    // Both published modes are served, so the rows above are about the value.
    for value in ["ReadOnly", "ReadWrite"] {
        let answer = send(
            &router,
            "GET",
            &format!("/{name}?session"),
            &[("x-amz-create-session-mode", value)],
            "",
        )
        .await;
        assert_eq!(
            answer.status, 200,
            "case {value:?}: a published session mode must be served, got {} with body {:?}",
            answer.status,
            text(&answer)
        );
    }

    // A continuation token INSIDE the published length bounds that names no page of this
    // listing, at several widths including the published maximum: the surface's own terse
    // refusal of a token it did not issue.
    for (case, token) in [
        ("a word", "not-a-token".to_string()),
        ("one character", "Q".to_string()),
        (
            "the published maximum width",
            "Q".repeat(DIRECTORY_BUCKET_TOKEN_MAX_CHARS),
        ),
    ] {
        let answer = list_directory_buckets(&router, &format!("&continuation-token={token}")).await;
        assert_refusal(case, &answer, INVALID_REQUEST, "Invalid Token", None);
    }

    // A token PAST those bounds is refused for the request rather than for the cursor: the
    // value is outside what the shape carrying it publishes, which that surface answers with
    // its own terse sentence.
    for (case, width) in [
        ("one character past the maximum", DIRECTORY_BUCKET_TOKEN_MAX_CHARS + 1),
        ("far past it", DIRECTORY_BUCKET_TOKEN_MAX_CHARS * 2),
    ] {
        let token = "Q".repeat(width);
        let answer = list_directory_buckets(&router, &format!("&continuation-token={token}")).await;
        assert_refusal(case, &answer, INVALID_REQUEST, "Request invalid", None);
    }

    // And the token the published minimum admits — none at all — is the first page.
    for (case, query) in [
        ("no token at all", String::new()),
        ("the token stated empty", "&continuation-token=".to_string()),
    ] {
        let answer = list_directory_buckets(&router, &query).await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected the first page, got {} with body {:?}",
            answer.status,
            text(&answer)
        );
        assert!(
            answer.body.windows(name.len()).any(|window| window == name.as_bytes()),
            "case {case:?}: the page must report the directory bucket {name:?}, got {:?}",
            text(&answer)
        );
    }
}
