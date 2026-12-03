// SPDX-License-Identifier: CC0-1.0

//! What a request REFUSED before (or instead of) its handler's own work is answered with: the
//! S3 error code and the sentence S3 publishes for that class of fault, never the model
//! validator's own constraint clause and never the framework's generic code.
//!
//! Every assertion drives a real HTTP request through the router, so what is pinned is the
//! wire behaviour: status, error code, error message, and what the addressed resource holds
//! afterwards.
//!
//! The rules under test, one per table:
//!
//! 1. A value outside the set a modelled ENUM publishes, carried in a request HEADER, is
//!    refused with the refusal S3 publishes for THAT HEADER: the checksum family naming the
//!    header alone (400 `InvalidRequest`, "Value for <header> header is invalid."), every
//!    other header naming it with the value as sent (400 `InvalidArgument`,
//!    "Invalid <header> header: <value>"), and a member S3 publishes its own sentence for
//!    keeping that sentence (`x-amz-server-side-encryption`). The rows differ along the
//!    header, the operation that binds it, and the way the value misses the published set.
//! 2. A TIMESTAMP element of a request DOCUMENT carries an instant, read in the format the
//!    member declares; text that states none in that format makes the document one that does
//!    not validate against the published schema (400 `MalformedXML`).
//! 3. A UNION payload that names none of its members is such a document too.
//! 4. An integer QUERY ARGUMENT that states no count or position is refused 400
//!    `InvalidArgument` with the sentence its fault publishes and the
//!    `<ArgumentName>` / `<ArgumentValue>` pair naming the parameter and the value as sent.
//! 5. A create whose location constraint the endpoint it was sent to cannot serve is
//!    incompatible with that endpoint, whichever value the constraint names.

use std::collections::BTreeSet;

use aws_smithy_types::date_time::Format;
use service_com_amazonaws_s3_amazons3::service::wire::REQUEST_DOCUMENT_TIMESTAMP_ELEMENTS;
use service_com_amazonaws_s3_amazons3::state::{
    illegal_location_constraint_message, integer_argument_bounds_message, invalid_header_message,
    invalid_header_value_message, not_an_integer_argument_message, MALFORMED_XML_CODE,
    MALFORMED_XML_MESSAGE, MAX_PARTS_ARGUMENT, MAX_UPLOADS_ARGUMENT,
    NON_NEGATIVE_INTEGER_ARGUMENT_BOUNDS, PART_NUMBER_MARKER_ARGUMENT,
    PRECONDITION_FAILED_MESSAGE, UNSUPPORTED_ENCRYPTION_METHOD_MESSAGE,
};
use smithy_server_runtime::MultiServiceRouter;

use super::bucket_lifecycle::{
    create_bucket, elements_of, router, send, send_bytes_signed, send_in_region, Answer,
};
use super::directory_bucket_sessions_and_appends::directory_bucket;
use super::object_and_tagging_roundtrip::{bucket, get_object, put_object, text};
use super::refusal_codes::model;

/// The XML namespace botocore puts on an S3 request payload.
const XMLNS: &str = "http://s3.amazonaws.com/doc/2006-03-01/";

/// The payload the objects of this suite hold.
const PAYLOAD: &[u8] = b"boundary-refusal-payload";

/// One row of the enum-header table: the case, the request to send, and the code and message
/// it must be refused with.
struct HeaderRow {
    case: &'static str,
    method: &'static str,
    uri: String,
    headers: Vec<(&'static str, String)>,
    code: &'static str,
    message: String,
}

/// The rows: one refused request per HEADER the rule covers, each on a different operation
/// and each missing the published set a different way — a value of another member's
/// vocabulary, a published value in the wrong case, a near-miss, and an empty value.
fn header_rows(bucket_name: &str, key: &str) -> Vec<HeaderRow> {
    let mode = "x-amz-checksum-mode";
    let kind = "x-amz-checksum-type";
    let encryption = "x-amz-server-side-encryption";
    let namespace = "x-amz-bucket-namespace";
    let mut rows: Vec<HeaderRow> = Vec::new();
    // The CHECKSUM family: the mode a read asks a stored checksum with, and the type a
    // multipart write settles its checksum under. S3 names the header and nothing else.
    for value in ["DISABLED", "yes", "ENABLED,ENABLED", ""] {
        rows.push(HeaderRow {
            case: "a checksum mode outside ChecksumMode on GetObject",
            method: "GET",
            uri: format!("/{bucket_name}/{key}"),
            headers: vec![(mode, value.to_string())],
            code: "InvalidRequest",
            message: invalid_header_value_message(mode),
        });
    }
    rows.push(HeaderRow {
        case: "a checksum mode outside ChecksumMode on GetObjectAnnotation",
        method: "GET",
        uri: format!(
            "/{bucket_name}/{key}?annotation&annotationName=note&x-id=GetObjectAnnotation"
        ),
        headers: vec![(mode, "DISABLED".to_string())],
        code: "InvalidRequest",
        message: invalid_header_value_message(mode),
    });
    for value in ["PER_PART", "composite", "WHOLE_OBJECT"] {
        rows.push(HeaderRow {
            case: "a checksum type outside ChecksumType on CreateMultipartUpload",
            method: "POST",
            uri: format!("/{bucket_name}/{key}?uploads"),
            headers: vec![
                ("x-amz-checksum-algorithm", "CRC32".to_string()),
                (kind, value.to_string()),
            ],
            code: "InvalidRequest",
            message: invalid_header_value_message(kind),
        });
    }
    // The ENCRYPTION METHOD a write asks for, which S3 publishes its own sentence for.
    for value in ["aes256", "AES257", "aws:KMS"] {
        rows.push(HeaderRow {
            case: "an encryption method outside ServerSideEncryption on PutObject",
            method: "PUT",
            uri: format!("/{bucket_name}/written-by-row"),
            headers: vec![(encryption, value.to_string())],
            code: "InvalidArgument",
            message: UNSUPPORTED_ENCRYPTION_METHOD_MESSAGE.to_string(),
        });
    }
    rows.push(HeaderRow {
        case: "an encryption method outside ServerSideEncryption on CopyObject",
        method: "PUT",
        uri: format!("/{bucket_name}/copied-by-row"),
        headers: vec![
            ("x-amz-copy-source", format!("{bucket_name}/{key}")),
            (encryption, "aes256".to_string()),
        ],
        code: "InvalidArgument",
        message: UNSUPPORTED_ENCRYPTION_METHOD_MESSAGE.to_string(),
    });
    // The NAMESPACE a create declares, which is named with the value the request sent.
    for value in ["regional", "GLOBAL", "account_regional"] {
        rows.push(HeaderRow {
            case: "a namespace outside BucketNamespace on CreateBucket",
            method: "PUT",
            uri: "/boundary-refusal-namespace".to_string(),
            headers: vec![(namespace, value.to_string())],
            code: "InvalidArgument",
            message: invalid_header_message(namespace, value),
        });
    }
    rows
}

#[tokio::test]
async fn an_enum_header_outside_its_published_set_is_refused_in_s3_words() {
    let router = router();
    let name = "boundary-refusal-headers";
    bucket(&router, name).await;
    let key = "subject.bin";
    let stored = put_object(&router, name, key, PAYLOAD, &[]).await;
    assert_eq!(
        stored.status,
        200,
        "the object the rows read must be stored first, got {} with body {:?}",
        stored.status,
        text(&stored)
    );

    for row in header_rows(name, key) {
        let headers: Vec<(&str, &str)> = row
            .headers
            .iter()
            .map(|(name, value)| (*name, value.as_str()))
            .collect();
        let answer = send(&router, row.method, &row.uri, &headers, "").await;
        let case = format!("{} ({:?})", row.case, headers);
        assert_eq!(
            answer.status, 400,
            "case {case:?}: expected HTTP 400, got {} with body {:?}",
            answer.status,
            text(&answer)
        );
        assert_eq!(
            answer.error_code(),
            row.code,
            "case {case:?}: expected the error code {:?}, got {:?} with body {:?}",
            row.code,
            answer.error_code(),
            text(&answer)
        );
        assert_eq!(
            answer.error_message(),
            row.message,
            "case {case:?}: expected the message {:?}, got {:?}",
            row.message,
            answer.error_message()
        );
        // And nothing of the validator's own clause leaks: neither the framework's code nor
        // the constraint sentence that names the modelled member path and the model's value
        // list.
        for leaked in [
            "ValidationException",
            "failed to satisfy constraint",
            "enum value set",
        ] {
            assert!(
                !text(&answer).contains(leaked),
                "case {case:?}: the refusal must not carry {leaked:?}, got {:?}",
                text(&answer)
            );
        }
    }

    // The refused writes wrote nothing: a refused encryption method leaves no object and no
    // copy behind, and a refused namespace leaves the bucket name free.
    for absent in ["written-by-row", "copied-by-row"] {
        let read = get_object(&router, name, absent, "", &[]).await;
        assert_eq!(
            read.status, 404,
            "case {absent:?}: a refused write must store nothing, got {} with body {:?}",
            read.status,
            text(&read)
        );
    }
    let head = send(&router, "HEAD", "/boundary-refusal-namespace", &[], "").await;
    assert_eq!(
        head.status, 404,
        "a refused create must leave the name free, got {}",
        head.status
    );

    // And the published values of each header are SERVED, so the rows above refuse the value
    // rather than the call.
    let served = get_object(&router, name, key, "", &[("x-amz-checksum-mode", "ENABLED")]).await;
    assert_eq!(
        served.status,
        200,
        "the published checksum mode must be served, got {} with body {:?}",
        served.status,
        text(&served)
    );
    let encrypted = put_object(
        &router,
        name,
        "encrypted.bin",
        PAYLOAD,
        &[("x-amz-server-side-encryption", "AES256")],
    )
    .await;
    assert_eq!(
        encrypted.status,
        200,
        "the published encryption method must be served, got {} with body {:?}",
        encrypted.status,
        text(&encrypted)
    );
}

/// `PUT /<bucket>?lifecycle` — `PutBucketLifecycleConfiguration`, with ONE rule whose
/// expiration is dated `date`.
async fn put_lifecycle_date(router: &MultiServiceRouter, name: &str, date: &str) -> Answer {
    let body = format!(
        "<LifecycleConfiguration xmlns=\"{XMLNS}\"><Rule><ID>dated</ID><Status>Enabled</Status>\
         <Filter><Prefix></Prefix></Filter><Expiration><Date>{date}</Date></Expiration>\
         </Rule></LifecycleConfiguration>"
    );
    send(router, "PUT", &format!("/{name}?lifecycle"), &[], &body).await
}

#[tokio::test]
async fn a_document_timestamp_that_states_no_instant_is_malformed_xml() {
    let router = router();
    let name = "boundary-refusal-lifecycle";
    bucket(&router, name).await;

    // The rows differ along the FORM the text takes: a month/day/year date, a word, a
    // reordered date, an impossible day, an HTTP-date (which this member does not declare),
    // an epoch second, and the element spelled empty.
    for (case, date) in [
        ("a month/day/year date", "12/31/2026"),
        ("a word", "not-a-date"),
        ("a day-first date", "31-12-2026"),
        ("an impossible month", "2026-13-01T00:00:00Z"),
        ("an HTTP-date", "Thu, 31 Dec 2026 00:00:00 GMT"),
        ("an epoch second", "1798675200"),
        ("no text at all", ""),
    ] {
        let refused = put_lifecycle_date(&router, name, date).await;
        assert_eq!(
            refused.status, 400,
            "case {case:?}: expected HTTP 400, got {} with body {:?}",
            refused.status,
            text(&refused)
        );
        assert_eq!(
            refused.error_code(),
            MALFORMED_XML_CODE,
            "case {case:?}: expected the code S3 publishes for a document that does not \
             validate, got {:?} with body {:?}",
            refused.error_code(),
            text(&refused)
        );
        assert_eq!(
            refused.error_message(),
            MALFORMED_XML_MESSAGE,
            "case {case:?}: expected that code's published sentence, got {:?}",
            refused.error_message()
        );
    }

    // The format the member DECLARES is served, and round-trips: the configuration reads back
    // with the instant the document stated.
    let accepted = put_lifecycle_date(&router, name, "2026-12-31T00:00:00Z").await;
    assert_eq!(
        accepted.status,
        200,
        "an ISO 8601 date-time must be served, got {} with body {:?}",
        accepted.status,
        text(&accepted)
    );
    let read = send(&router, "GET", &format!("/{name}?lifecycle"), &[], "").await;
    assert_eq!(
        read.status,
        200,
        "the configuration must read back, got {} with body {:?}",
        read.status,
        text(&read)
    );
    assert!(
        text(&read).contains("2026-12-31T00:00:00"),
        "the rule must read back with the instant it was written with, got {:?}",
        text(&read)
    );
}

/// `POST /<bucket>?delete` — `DeleteObjects`, with the `Delete` container as the payload.
async fn delete_objects(router: &MultiServiceRouter, name: &str, entries: &str) -> Answer {
    let body = format!("<Delete xmlns=\"{XMLNS}\">{entries}</Delete>");
    send(router, "POST", &format!("/{name}?delete"), &[], &body).await
}

/// The `(key, code, message)` triples a batch delete reported as per-entry failures.
fn entry_errors(answer: &Answer) -> Vec<(String, String, String)> {
    let body = text(answer);
    elements_of(&body, "Error")
        .iter()
        .map(|entry| {
            let one = |element: &str| {
                elements_of(entry, element)
                    .first()
                    .cloned()
                    .unwrap_or_default()
            };
            (one("Key"), one("Code"), one("Message"))
        })
        .collect()
}

#[tokio::test]
async fn a_batch_delete_judges_a_per_entry_condition_in_the_form_the_member_declares() {
    let router = router();
    let name = "boundary-conditions--use1-az4--x-s3";
    directory_bucket(&router, name, "use1-az4").await;

    // Two objects, so a batch can take one away and report the other.
    let guarded = "batch/guarded.bin";
    let plain = "batch/plain.bin";
    for key in [guarded, plain] {
        let stored = put_object(&router, name, key, PAYLOAD, &[]).await;
        assert_eq!(
            stored.status,
            200,
            "the fixture write of {key:?} must succeed, got {} with body {:?}",
            stored.status,
            text(&stored)
        );
    }
    let held = get_object(&router, name, guarded, "", &[]).await;
    let held_time = held
        .header("last-modified")
        .expect("a read reports the object's last-modified");

    // The condition is carried per identifier, in each form a client writes an instant in: the
    // HTTP-date the member declares (`ObjectIdentifier$LastModifiedTime` is `http-date`, which
    // is what the `last-modified` of a read spells) and the ISO 8601 date-time an SDK that
    // ignores that trait writes. A time that is not the object's does not hold, and a size
    // that is not its length does not either.
    let rows: Vec<(&str, String)> = vec![
        (
            "an HTTP-date that is not the object's",
            "<LastModifiedTime>Thu, 01 Jan 2015 00:00:00 GMT</LastModifiedTime>".to_string(),
        ),
        (
            "an ISO 8601 date-time that is not the object's",
            "<LastModifiedTime>2015-01-01T00:00:00Z</LastModifiedTime>".to_string(),
        ),
        (
            "a size one byte short of the object's",
            format!("<Size>{}</Size>", PAYLOAD.len() - 1),
        ),
    ];
    for (case, condition) in rows {
        let answer = delete_objects(
            &router,
            name,
            &format!("<Object><Key>{guarded}</Key>{condition}</Object>"),
        )
        .await;
        assert_eq!(
            answer.status,
            200,
            "case {case:?}: the batch itself is served, got {} with body {:?}",
            answer.status,
            text(&answer)
        );
        assert_eq!(
            entry_errors(&answer),
            vec![(
                guarded.to_string(),
                "412 Precondition Failed".to_string(),
                PRECONDITION_FAILED_MESSAGE.to_string(),
            )],
            "case {case:?}: expected one precondition entry for the guarded key, got {:?}",
            text(&answer)
        );
        let after = get_object(&router, name, guarded, "", &[]).await;
        assert_eq!(
            after.status, 200,
            "case {case:?}: the guarded key must survive, got {} with body {:?}",
            after.status,
            text(&after)
        );
    }

    // A condition that HOLDS, in the same HTTP-date form, deletes the key it guards and the
    // unconditional entry beside it — so the condition is judged rather than refused.
    let answer = delete_objects(
        &router,
        name,
        &format!(
            "<Object><Key>{guarded}</Key><LastModifiedTime>{held_time}</LastModifiedTime>\
             <Size>{}</Size></Object><Object><Key>{plain}</Key></Object>",
            PAYLOAD.len()
        ),
    )
    .await;
    assert_eq!(
        answer.status,
        200,
        "the conditional batch must be served, got {} with body {:?}",
        answer.status,
        text(&answer)
    );
    assert_eq!(
        entry_errors(&answer),
        Vec::new(),
        "a condition that holds reports no failure, got {:?}",
        text(&answer)
    );
    for key in [guarded, plain] {
        let after = get_object(&router, name, key, "", &[]).await;
        assert_eq!(
            after.status, 404,
            "{key:?} must be gone, got {} with body {:?}",
            after.status,
            text(&after)
        );
    }
}

#[tokio::test]
async fn an_object_encryption_payload_naming_no_method_is_malformed_xml() {
    let router = router();
    let name = "boundary-refusal-encryption";
    bucket(&router, name).await;
    let key = "re-encrypted.bin";
    let stored = put_object(&router, name, key, PAYLOAD, &[]).await;
    assert_eq!(
        stored.status,
        200,
        "the object must be stored first, got {} with body {:?}",
        stored.status,
        text(&stored)
    );

    // The rows differ along HOW the union names no member: an empty container, a
    // self-closing one, and one carrying an element the union does not declare.
    for (case, payload) in [
        (
            "an empty container",
            format!("<ObjectEncryption xmlns=\"{XMLNS}\"></ObjectEncryption>"),
        ),
        (
            "a self-closing container",
            format!("<ObjectEncryption xmlns=\"{XMLNS}\"/>"),
        ),
        (
            "a member the union does not declare",
            format!("<ObjectEncryption xmlns=\"{XMLNS}\"><SSE-S3></SSE-S3></ObjectEncryption>"),
        ),
    ] {
        let refused = send(
            &router,
            "PUT",
            &format!("/{name}/{key}?encryption"),
            &[],
            &payload,
        )
        .await;
        assert_eq!(
            refused.status, 400,
            "case {case:?}: expected HTTP 400, got {} with body {:?}",
            refused.status,
            text(&refused)
        );
        assert_eq!(
            refused.error_code(),
            MALFORMED_XML_CODE,
            "case {case:?}: expected the code S3 publishes for a document that does not \
             validate, got {:?} with body {:?}",
            refused.error_code(),
            text(&refused)
        );
        assert_eq!(
            refused.error_message(),
            MALFORMED_XML_MESSAGE,
            "case {case:?}: expected that code's published sentence, got {:?}",
            refused.error_message()
        );
    }
}

/// One row of the numeric-argument table: the case, the request, the argument the refusal
/// names, the value it echoes, and the sentence it carries.
struct ArgumentRow {
    case: &'static str,
    method: &'static str,
    uri: String,
    argument: &'static str,
    value: &'static str,
    message: String,
}

#[tokio::test]
async fn a_numeric_query_argument_that_states_no_count_or_position_is_refused_by_name() {
    let router = router();
    let name = "boundary-refusal-arguments";
    bucket(&router, name).await;
    let key = "paged.bin";
    let initiated = send(&router, "POST", &format!("/{name}/{key}?uploads"), &[], "").await;
    assert_eq!(
        initiated.status,
        200,
        "the upload the rows page must be initiated first, got {} with body {:?}",
        initiated.status,
        text(&initiated)
    );
    let upload_id = initiated
        .element("UploadId")
        .expect("an initiation reports the upload id");

    let bounds = |argument: &'static str| {
        integer_argument_bounds_message(argument, &NON_NEGATIVE_INTEGER_ARGUMENT_BOUNDS)
    };
    // The rows differ along the ARGUMENT, the operation that binds it, and WHICH fault the
    // text carries: an integer outside the bounds the argument takes (its sentence states
    // those bounds) and text that is no integer at all (its sentence says so).
    let rows: Vec<ArgumentRow> = vec![
        ArgumentRow {
            case: "a negative page bound of uploads",
            method: "GET",
            uri: format!("/{name}?uploads&max-uploads=-1"),
            argument: MAX_UPLOADS_ARGUMENT,
            value: "-1",
            message: bounds(MAX_UPLOADS_ARGUMENT),
        },
        ArgumentRow {
            case: "the lowest integer as a page bound of uploads",
            method: "GET",
            uri: format!("/{name}?uploads&max-uploads=-2147483648"),
            argument: MAX_UPLOADS_ARGUMENT,
            value: "-2147483648",
            message: bounds(MAX_UPLOADS_ARGUMENT),
        },
        ArgumentRow {
            case: "a negative page bound of parts",
            method: "GET",
            uri: format!("/{name}/{key}?uploadId={upload_id}&max-parts=-1"),
            argument: MAX_PARTS_ARGUMENT,
            value: "-1",
            message: bounds(MAX_PARTS_ARGUMENT),
        },
        ArgumentRow {
            case: "a negative part position",
            method: "GET",
            uri: format!("/{name}/{key}?uploadId={upload_id}&part-number-marker=-5"),
            argument: PART_NUMBER_MARKER_ARGUMENT,
            value: "-5",
            message: bounds(PART_NUMBER_MARKER_ARGUMENT),
        },
        ArgumentRow {
            case: "a part position that is no integer at all",
            method: "GET",
            uri: format!("/{name}/{key}?uploadId={upload_id}&part-number-marker=second"),
            argument: PART_NUMBER_MARKER_ARGUMENT,
            value: "second",
            message: not_an_integer_argument_message(PART_NUMBER_MARKER_ARGUMENT),
        },
        ArgumentRow {
            case: "a fractional part position",
            method: "GET",
            uri: format!("/{name}/{key}?uploadId={upload_id}&part-number-marker=4.5"),
            argument: PART_NUMBER_MARKER_ARGUMENT,
            value: "4.5",
            message: not_an_integer_argument_message(PART_NUMBER_MARKER_ARGUMENT),
        },
    ];

    for row in rows {
        let answer = send(&router, row.method, &row.uri, &[], "").await;
        let case = row.case;
        assert_eq!(
            answer.status, 400,
            "case {case:?}: expected HTTP 400, got {} with body {:?}",
            answer.status,
            text(&answer)
        );
        assert_eq!(
            answer.error_code(),
            "InvalidArgument",
            "case {case:?}: expected the InvalidArgument code, got {:?} with body {:?}",
            answer.error_code(),
            text(&answer)
        );
        assert_eq!(
            answer.error_message(),
            row.message,
            "case {case:?}: expected the message {:?}, got {:?}",
            row.message,
            answer.error_message()
        );
        assert_eq!(
            answer.element("ArgumentName").as_deref(),
            Some(row.argument),
            "case {case:?}: expected the argument {:?} to be named, got {:?}",
            row.argument,
            answer.element("ArgumentName")
        );
        assert_eq!(
            answer.element("ArgumentValue").as_deref(),
            Some(row.value),
            "case {case:?}: expected the value as sent, got {:?}",
            answer.element("ArgumentValue")
        );
    }

    // And a bound and a position a page CAN be asked for are served, so the rows above refuse
    // the value rather than the listing.
    for (case, uri) in [
        ("a page of one upload", format!("/{name}?uploads&max-uploads=1")),
        (
            "a page of parts above the first",
            format!("/{name}/{key}?uploadId={upload_id}&max-parts=1&part-number-marker=0"),
        ),
    ] {
        let served = send(&router, "GET", &uri, &[], "").await;
        assert_eq!(
            served.status,
            200,
            "case {case:?}: expected HTTP 200, got {} with body {:?}",
            served.status,
            text(&served)
        );
    }
}

/// The host of S3's GLOBAL endpoint, which is not an endpoint for any one Region — the one
/// endpoint a create may name any Region's location constraint at.
const GLOBAL_ENDPOINT_HOST: &str = "s3.amazonaws.com";

/// The credential scope a request to the global endpoint carries: that endpoint is signed for
/// `us-east-1` ("the signature calculations in Signature Version 4 must use us-east-1 as the
/// Region, even if the location constraint in the request specifies another Region",
/// `CreateBucket`'s own documentation). Neither the key id nor the signature is verified by
/// this harness, exactly as in the suite it borrows its dispatch from.
const GLOBAL_ENDPOINT_AUTHORIZATION: &str = "AWS4-HMAC-SHA256 \
     Credential=emulator-test-key/20260101/us-east-1/s3/aws4_request, \
     SignedHeaders=host, Signature=not-verified";

#[tokio::test]
async fn a_location_constraint_the_endpoint_cannot_serve_is_incompatible_with_it() {
    let router = router();

    // The rows differ along WHAT the constraint names: a Region the model publishes that is
    // not the endpoint's, the legacy alias of such a Region, a value that is no Region at
    // all, and no constraint at all — every one of which the endpoint reached cannot place a
    // bucket for.
    for (case, constraint) in [
        ("another published Region", Some("us-west-2")),
        ("the legacy alias of another Region", Some("EU")),
        ("a value that is no Region", Some("xx-nowhere-9")),
        ("no constraint at all", None),
    ] {
        let body = match constraint {
            None => String::new(),
            Some(named) => format!(
                "<CreateBucketConfiguration xmlns=\"{XMLNS}\">\
                 <LocationConstraint>{named}</LocationConstraint></CreateBucketConfiguration>"
            ),
        };
        // Addressed to the endpoint of ONE Region that is not the constraint's: ap-south-1,
        // which none of the rows names.
        let refused = send_in_region(
            &router,
            "ap-south-1",
            "PUT",
            "/boundary-constraint-bucket",
            &[],
            &body,
        )
        .await;
        assert_eq!(
            refused.status, 400,
            "case {case:?}: expected HTTP 400, got {} with body {:?}",
            refused.status,
            text(&refused)
        );
        assert_eq!(
            refused.error_code(),
            "IllegalLocationConstraintException",
            "case {case:?}: expected the code S3 publishes for a constraint the endpoint \
             cannot serve, got {:?} with body {:?}",
            refused.error_code(),
            text(&refused)
        );
        assert_eq!(
            refused.error_message(),
            illegal_location_constraint_message(constraint),
            "case {case:?}: expected the sentence naming the constraint as sent, got {:?}",
            refused.error_message()
        );
    }

    // The GLOBAL endpoint serves a create for any Region, so there it is the VALUE that is
    // judged: one naming no Region S3 publishes is the other refusal, naming the rejected
    // value in the member that envelope carries it in.
    let refused = send_bytes_signed(
        &router,
        GLOBAL_ENDPOINT_AUTHORIZATION,
        "PUT",
        GLOBAL_ENDPOINT_HOST,
        "/boundary-constraint-global",
        &[("content-type", "application/xml")],
        format!(
            "<CreateBucketConfiguration xmlns=\"{XMLNS}\">\
             <LocationConstraint>xx-nowhere-9</LocationConstraint></CreateBucketConfiguration>"
        )
        .as_bytes(),
    )
    .await;
    assert_eq!(
        refused.status,
        400,
        "the global endpoint must refuse a value that is no Region, got {} with body {:?}",
        refused.status,
        text(&refused)
    );
    assert_eq!(
        refused.error_code(),
        "InvalidLocationConstraint",
        "expected the code S3 publishes for a constraint that names no Region, got {:?} with \
         body {:?}",
        refused.error_code(),
        text(&refused)
    );
    assert_eq!(
        refused.element("LocationConstraint").as_deref(),
        Some("xx-nowhere-9"),
        "the refusal must name the rejected value, got {:?}",
        refused.element("LocationConstraint")
    );

    // And the Region the endpoint reached CAN place a bucket in is served, so the rows above
    // refuse the pairing rather than the create.
    let created =
        create_bucket(&router, "boundary-constraint-served", Some("ap-south-1"), None).await;
    assert_eq!(
        created.status,
        200,
        "the create naming the endpoint's own Region must be served, got {} with body {:?}",
        created.status,
        text(&created)
    );
}

/// The `@timestampFormat` of the catalog's entry, as the model spells that trait.
fn declared_format(format: &Format) -> &'static str {
    match format {
        Format::DateTime => "date-time",
        Format::HttpDate => "http-date",
        Format::EpochSeconds => "epoch-seconds",
        _ => "unknown",
    }
}

#[test]
fn the_request_document_timestamp_catalog_matches_the_model() {
    // Every member REACHED by a structured `@httpPayload` of an operation INPUT whose target
    // is a `timestamp`, under the element name restXml writes it with and with the
    // `@timestampFormat` that applies to it — read from the model rather than from a second
    // hand-written list.
    let model = model();
    let shapes = model["shapes"]
        .as_object()
        .expect("the model must carry a shapes object");
    let shape_of = |target: &str| shapes.get(target);
    let kind_of = |target: &str| {
        shape_of(target)
            .and_then(|shape| shape["type"].as_str())
            .unwrap_or_default()
            .to_string()
    };

    // The documents a request can carry: the structured `@httpPayload` members of every
    // operation input.
    let mut pending: Vec<String> = Vec::new();
    for (_, shape) in shapes.iter().filter(|(_, shape)| shape["type"] == "operation") {
        let Some(input) = shape["input"]["target"].as_str() else {
            continue;
        };
        let Some(members) = shape_of(input).and_then(|shape| shape["members"].as_object()) else {
            continue;
        };
        for (_, member) in members {
            if member["traits"].get("smithy.api#httpPayload").is_none() {
                continue;
            }
            let Some(target) = member["target"].as_str() else {
                continue;
            };
            if matches!(
                kind_of(target).as_str(),
                "structure" | "union" | "list" | "map"
            ) {
                pending.push(target.to_string());
            }
        }
    }

    // Everything those documents reach, walked once per shape.
    let mut walked: BTreeSet<String> = BTreeSet::new();
    let mut derived: BTreeSet<(String, String)> = BTreeSet::new();
    while let Some(target) = pending.pop() {
        if !walked.insert(target.clone()) {
            continue;
        }
        let Some(shape) = shape_of(&target) else {
            continue;
        };
        match kind_of(&target).as_str() {
            "structure" | "union" => {
                let Some(members) = shape["members"].as_object() else {
                    continue;
                };
                for (name, member) in members {
                    let Some(member_target) = member["target"].as_str() else {
                        continue;
                    };
                    match kind_of(member_target).as_str() {
                        "timestamp" => {
                            let element = member["traits"]["smithy.api#xmlName"]
                                .as_str()
                                .unwrap_or(name)
                                .to_string();
                            let format = member["traits"]["smithy.api#timestampFormat"]
                                .as_str()
                                .or_else(|| {
                                    shape_of(member_target)?["traits"]
                                        ["smithy.api#timestampFormat"]
                                        .as_str()
                                })
                                .unwrap_or("date-time")
                                .to_string();
                            derived.insert((element, format));
                        }
                        "structure" | "union" | "list" | "map" => {
                            pending.push(member_target.to_string())
                        }
                        _ => {}
                    }
                }
            }
            "list" => {
                if let Some(member) = shape["member"]["target"].as_str() {
                    pending.push(member.to_string());
                }
            }
            "map" => {
                if let Some(value) = shape["value"]["target"].as_str() {
                    pending.push(value.to_string());
                }
            }
            _ => {}
        }
    }

    let declared: BTreeSet<(String, String)> = REQUEST_DOCUMENT_TIMESTAMP_ELEMENTS
        .iter()
        .map(|(element, format)| ((*element).to_string(), declared_format(format).to_string()))
        .collect();
    assert_eq!(
        declared, derived,
        "REQUEST_DOCUMENT_TIMESTAMP_ELEMENTS must name exactly the timestamp members this \
         service's request documents reach, each with the format the model declares for it; \
         declared {declared:?}, the model reaches {derived:?}"
    );
}
