// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for the media type this API's storage reads label a served file's
//! bytes with.
//!
//! Every case drives the real wire path — the production `MultiServiceRouter`, restJson1
//! serialization, the modelled-constraint walk and the handlers — so what is asserted is
//! the header a signed AWS SDK request reads off the response. The HTTP harness, the upload
//! helpers and the read-set forming helper are the ones `private_workflow_runs`,
//! `multipart_read_set_uploads`, `read_set_upload_parts` and `read_set_data_reads` own.
//!
//! The rule under test: a read whose SUCCESS body is a stored file's bytes — the response's
//! whole `@httpPayload`, a streaming blob the model declares no media type for — is
//! labelled with the media type this API's storage endpoint announces, and not with the
//! opaque-download type the payload's blob implies. The recorded part read is ONE row of
//! that class; the table below spans the others, because the rule holds whatever the bytes
//! are:
//!
//! * which file of the read set is read, and whether the request names one at all;
//! * which part of that file, and how many parts formed it;
//! * how long the part is, and whether its bytes are text, a JSON document of their own, or
//!   not even valid UTF-8.
//!
//! And only that one header is this service's: a refusal of the same read carries the
//! modelled error document under the media type its own producer stamped, and so does a
//! read whose body is a JSON document rather than a file.

use serde_json::Value;
use smithy_server_runtime::MultiServiceRouter;

use crate::multipart_read_set_uploads::{create_store, emulator_holding_its_engine};
use crate::private_workflow_runs::{error_code, REGION};
use crate::read_set_data_reads::form_read_set;

/// The access key id these calls present as the SigV4 identity.
const AKID: &str = "AKIDOMICSTEST";

/// The media type this API's storage endpoint labels a served file part with — the value
/// the recorded wire carries on a part read, which is also the one this restJson1 service's
/// own renderer stamps on a JSON document.
const ANNOUNCED_MEDIA_TYPE: &str = "application/json";

/// The media type a `restJson1` renderer derives from an un-labelled blob `@httpPayload`:
/// the opaque download Smithy maps a blob to. No answer of this service carries it.
const PAYLOAD_IMPLIED_MEDIA_TYPE: &str = "application/octet-stream";

/// One answer as a client reads it: the status line, the media type the response announces,
/// the raw body bytes, and the body parsed as a document when it is one.
struct Answered {
    status: u16,
    media_type: String,
    body: Vec<u8>,
    document: Value,
}

/// Dispatch one GET through the router and read the answer a client would see.
async fn get(router: &MultiServiceRouter, uri: &str) -> Answered {
    let request = http::Request::builder()
        .method("GET")
        .uri(uri)
        .header("host", format!("omics.{REGION}.amazonaws.com"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential={AKID}/20260101/{REGION}/omics/aws4_request, \
                 SignedHeaders=host, Signature=0000"
            ),
        )
        .body(bytes::Bytes::new())
        .expect("a well-formed test request");

    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let media_type = response
        .headers()
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_string();
    let error_type = response
        .headers()
        .get("x-amzn-errortype")
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    let body = response.into_body().to_vec();
    // A file payload is bytes rather than JSON, so a success parses as nothing; a refusal
    // carries the modelled document, with `x-amzn-errortype` folded in as the harness does.
    let mut document: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    if let (Some(error_type), Value::Object(map)) = (error_type, &mut document) {
        map.entry("__type")
            .or_insert_with(|| Value::String(error_type));
    }
    Answered {
        status,
        media_type,
        body,
        document,
    }
}

/// `GET /sequencestore/{store}/readset/{id}?partNumber=..[&file=..]` — the read set data
/// read, whose success body is the part's bytes.
async fn read_set_part(
    router: &MultiServiceRouter,
    sequence_store_id: &str,
    read_set_id: &str,
    file: Option<&str>,
    part_number: i32,
) -> Answered {
    let file_query = file.map(|file| format!("&file={file}")).unwrap_or_default();
    get(
        router,
        &format!(
            "/sequencestore/{sequence_store_id}/readset/{read_set_id}\
             ?partNumber={part_number}{file_query}"
        ),
    )
    .await
}

/// A part of a FASTQ file, as text.
const ONE_READ: &[u8] = b"@one\nACGT\n+\nIIII\n";

/// A longer part of the same file: the rule does not depend on how many bytes are served.
const LONGER: &[u8] = b"@long\nACGTACGTACGTACGTACGTACGTACGTACGTACGTACGT\n+\n\
                        IIIIIIIIIIIIIIIIIIIIIIIIIIIIIIIIIIIIIIII\n";

/// A part whose bytes happen to BE a JSON document: the label is the service's, not a
/// conclusion drawn from the body's shape.
const JSON_SHAPED: &[u8] = br#"{"readSet":"these bytes are not this API's envelope"}"#;

/// A part that is not valid UTF-8 at all — the kind of body an opaque-download label would
/// be derived for.
const BINARY: &[u8] = &[0x00, 0x01, 0x02, 0xff, 0xfe, 0x80, 0x7f, 0x0a];

/// The smallest part there is.
const ONE_BYTE: &[u8] = b"\n";

/// One row of the table: the read to make, and the bytes it must answer.
struct Row {
    case: &'static str,
    file: Option<&'static str>,
    part_number: i32,
    expected: &'static [u8],
}

#[tokio::test]
async fn every_file_payload_read_announces_the_storage_endpoints_media_type() {
    let (router, _engine) = emulator_holding_its_engine();
    let store = create_store(&router, "the store of the announced reads").await;

    // One read set holding parts that differ along everything the rule generalises over:
    // which source file, how many parts formed it, how long each part is and what its bytes
    // are.
    let parts = vec![
        ("SOURCE1", 1, ONE_READ.to_vec()),
        ("SOURCE1", 2, LONGER.to_vec()),
        ("SOURCE1", 3, JSON_SHAPED.to_vec()),
        ("SOURCE2", 1, BINARY.to_vec()),
        ("SOURCE2", 2, ONE_BYTE.to_vec()),
    ];
    let read_set = form_read_set(&router, "announced media type", &store, &parts).await;

    let rows = [
        Row {
            case: "the first part of the first source",
            file: Some("SOURCE1"),
            part_number: 1,
            expected: ONE_READ,
        },
        Row {
            case: "a longer part",
            file: Some("SOURCE1"),
            part_number: 2,
            expected: LONGER,
        },
        Row {
            case: "a part whose bytes are themselves a JSON document",
            file: Some("SOURCE1"),
            part_number: 3,
            expected: JSON_SHAPED,
        },
        Row {
            case: "a part that is not valid UTF-8",
            file: Some("SOURCE2"),
            part_number: 1,
            expected: BINARY,
        },
        Row {
            case: "a part of one byte",
            file: Some("SOURCE2"),
            part_number: 2,
            expected: ONE_BYTE,
        },
        Row {
            case: "a read naming no file at all",
            file: None,
            part_number: 1,
            expected: ONE_READ,
        },
        Row {
            case: "a read naming no file, past the first part",
            file: None,
            part_number: 2,
            expected: LONGER,
        },
    ];

    for row in rows {
        let answered = read_set_part(&router, &store, &read_set, row.file, row.part_number).await;
        assert_eq!(
            answered.status, 200,
            "case {:?}: expected 200, got {} {:?}",
            row.case, answered.status, answered.document
        );
        assert_eq!(
            answered.media_type, ANNOUNCED_MEDIA_TYPE,
            "case {:?}: expected the media type this storage endpoint announces, got {:?}",
            row.case, answered.media_type
        );
        assert_eq!(
            answered.body, row.expected,
            "case {:?}: expected the bytes the part was ingested with, got {:?}",
            row.case, answered.body
        );
    }

    // Reading the same part again answers the same label: the header is a property of the
    // response, not of how often it was asked for.
    let first = read_set_part(&router, &store, &read_set, Some("SOURCE1"), 1).await;
    let again = read_set_part(&router, &store, &read_set, Some("SOURCE1"), 1).await;
    assert_eq!(
        again.media_type, first.media_type,
        "a repeated read must announce the same media type, got {:?} after {:?}",
        again.media_type, first.media_type
    );
}

#[tokio::test]
async fn only_a_served_file_payload_is_relabelled() {
    let (router, _engine) = emulator_holding_its_engine();
    let store = create_store(&router, "the store of the untouched answers").await;
    let parts = vec![("SOURCE1", 1, ONE_READ.to_vec())];
    let read_set = form_read_set(&router, "untouched answers", &store, &parts).await;

    // A refusal of the very same read carries the modelled error document, under the media
    // type the error envelope's own producer stamped — nothing of it is relabelled.
    let refused = read_set_part(&router, &store, &read_set, Some("SOURCE1"), 9).await;
    assert_eq!(
        refused.status, 404,
        "a part the file does not hold: expected 404, got {} {:?}",
        refused.status, refused.document
    );
    assert_eq!(
        error_code(&refused.document),
        "ResourceNotFoundException",
        "a part the file does not hold: expected ResourceNotFoundException, got {:?}",
        refused.document
    );
    assert!(
        refused.media_type.starts_with(ANNOUNCED_MEDIA_TYPE),
        "a part the file does not hold: expected the error envelope's own media type, got {:?}",
        refused.media_type
    );

    // And a read whose body is a DOCUMENT rather than a file is none of this rule's
    // business: it keeps the media type this restJson1 service's renderer stamps.
    let metadata = get(
        &router,
        &format!("/sequencestore/{store}/readset/{read_set}/metadata"),
    )
    .await;
    assert_eq!(
        metadata.status, 200,
        "the read set's metadata: expected 200, got {} {:?}",
        metadata.status, metadata.document
    );
    assert!(
        metadata.media_type.starts_with(ANNOUNCED_MEDIA_TYPE),
        "the read set's metadata: expected this service's document media type, got {:?}",
        metadata.media_type
    );

    // No answer of this service is labelled the opaque download an un-labelled blob payload
    // implies — the reference data read, the other read of this class, included.
    let reference = get(
        &router,
        "/referencestore/1234567890/reference/1234567890?partNumber=1&file=SOURCE",
    )
    .await;
    assert_ne!(
        reference.media_type, PAYLOAD_IMPLIED_MEDIA_TYPE,
        "the reference data read: expected an answer this service labelled itself, got {} {:?}",
        reference.status, reference.document
    );
}
