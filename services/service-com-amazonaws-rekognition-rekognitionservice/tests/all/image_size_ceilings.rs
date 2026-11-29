// SPDX-License-Identifier: CC0-1.0

//! The SIZE of the image an operation analyses, end to end over the wire (`awsJson1_1`,
//! `POST /` with `X-Amz-Target: RekognitionService.<operation>`), dispatched through the same
//! [`MultiServiceRouter`] the production emulator mounts, with the emulator's own Amazon S3
//! mounted beside this service on ONE engine so an image can be submitted either way.
//!
//! THE RULE UNDER TEST: the image content an operation analyses is bounded by the ceiling AWS
//! publishes FOR THAT OPERATION, and content past it is refused with `ImageTooLargeException`
//! ("Image size is too large") whichever way it was submitted — inline bytes or an object of
//! the store. `DetectProtectiveEquipment`'s published ceiling is 4 MB, below the 5 MB the
//! model's own `ImageBlob` length constraint admits
//! (`smithy_query(query="shape",shape="ImageBlob")`: `blob, length 1..5242880`), and
//! `ImageTooLargeException` names that operation for exactly this condition ("the input image
//! size exceeds the allowed limit. If you are calling DetectProtectiveEquipment, the image
//! size or resolution exceeds the allowed limit"). An image past the member's own constraint
//! never reaches a handler at all: the boundary refuses it as the constraint violation it is,
//! naming the member path and the modelled limit. The operations of the general image surface
//! are bounded by their own, larger ceiling, so the same bytes one operation refuses as too
//! large are analysed by another.
//!
//! The table spans what the rule generalises over: the size of the image (far under the
//! ceiling, exactly at it, one byte past it, between it and the member limit, at the member
//! limit, one byte past the member limit), how it is submitted (inline, from an S3 object) and
//! which operation analyses it (the one with the smaller ceiling, and two of the general
//! surface). Each image is a REAL PNG the service decodes, padded to its exact length with an
//! ancillary chunk, so every answer is about the size of a readable image and not about its
//! format.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The router harness, the dispatch helper, the reduced reply and the drawn portrait come from
// the suites that already own them rather than being built a second time here.
use crate::face_collections::{bytes_image, call, Reply};
use crate::face_detection::{harness_with_object_store, s3, Portrait, BUCKET};

/// `DetectProtectiveEquipment`'s own published ceiling on the image it analyses: 4 MB, as
/// `ImageTooLargeException`'s documentation names that operation for.
const PPE_CEILING: usize = 4 * 1024 * 1024;

/// The largest inline image the MODEL admits, which is the length constraint on `ImageBlob`
/// (`smithy_query(query="shape",shape="ImageBlob")`: `length 1..5242880`). Sizes between the
/// ceiling above and this one reach the handler and are refused by it; sizes past it are
/// refused at the boundary.
const IMAGE_BLOB_MAX: usize = 5_242_880;

/// The wording `ImageTooLargeException` is answered with. Fixed text for the class: it
/// interpolates nothing from the request.
const IMAGE_TOO_LARGE_MESSAGE: &str = "Image size is too large";

/// The keys the staged images of this suite live under.
const STAGED_AT_CEILING: &str = "ppe/at-the-ceiling.png";
const STAGED_PAST_CEILING: &str = "ppe/past-the-ceiling.png";

/// A readable PNG of exactly `size` bytes: the drawn portrait every other suite submits, padded
/// to length with one ancillary PNG chunk.
///
/// The chunk type is ancillary (lower-case first letter), private (lower-case second),
/// reserved-safe (upper-case third) and safe to copy (lower-case fourth), which is exactly what
/// a decoder is required to read past, and it carries its own CRC-32 so the file is well formed
/// (ISO/IEC 15948, clause 5.3). The padding is therefore part of a real image rather than
/// trailing bytes, so an answer about it is an answer about the image's SIZE.
fn png_of_size(size: usize) -> Vec<u8> {
    let png = Portrait::one_face().png();
    let end_at = png.len() - 12;
    assert!(
        size >= png.len() + 12,
        "the fixture pads upwards: asked for {size} bytes, the portrait alone is {} and a chunk \
         costs 12",
        png.len()
    );
    let payload = vec![0u8; size - png.len() - 12];
    let mut padded = Vec::with_capacity(size);
    padded.extend_from_slice(&png[..end_at]);
    padded.extend_from_slice(&chunk(b"paDd", &payload));
    // The end-of-image chunk stays last, as the format requires.
    padded.extend_from_slice(&png[end_at..]);
    assert_eq!(
        padded.len(),
        size,
        "the fixture must be exactly the asked size"
    );
    padded
}

/// One PNG chunk: its payload length, its type, its payload and the CRC-32 of the two last.
fn chunk(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let mut digest = ::crc32fast::Hasher::new();
    digest.update(kind);
    digest.update(payload);
    let mut bytes = Vec::with_capacity(payload.len() + 12);
    bytes.extend_from_slice(
        &u32::try_from(payload.len())
            .expect("the padding fits a chunk")
            .to_be_bytes(),
    );
    bytes.extend_from_slice(kind);
    bytes.extend_from_slice(payload);
    bytes.extend_from_slice(&digest.finalize().to_be_bytes());
    bytes
}

/// The emulator with the two staged images in place.
async fn seeded() -> MultiServiceRouter {
    let router = harness_with_object_store();
    assert_eq!(
        s3(&router, &format!("/{BUCKET}"), &[]).await,
        200,
        "the image bucket must be created first"
    );
    for (key, size) in [
        (STAGED_AT_CEILING, PPE_CEILING),
        (STAGED_PAST_CEILING, PPE_CEILING + 1),
    ] {
        assert_eq!(
            s3(&router, &format!("/{BUCKET}/{key}"), &png_of_size(size)).await,
            200,
            "the image {key:?} must be stored"
        );
    }
    router
}

/// `Image` naming the staged object `key`.
fn staged_image(key: &str) -> Value {
    json!({ "S3Object": { "Bucket": BUCKET, "Name": key } })
}

/// One `DetectProtectiveEquipment` call.
async fn detect_equipment(router: &MultiServiceRouter, image: Value) -> Reply {
    call(router, "DetectProtectiveEquipment", json!({ "Image": image })).await
}

/// What an answer that ANALYSED the image carries: the model behind the detection and the list
/// of persons measured in it.
fn assert_analysed(case: &str, reply: &Reply) {
    assert_eq!(
        reply.status, 200,
        "case {case:?}: an image inside the ceiling is analysed, got {} with {:?}",
        reply.status, reply.body
    );
    assert!(
        reply.field("Persons").is_some(),
        "case {case:?}: an analysed image reports the persons measured in it, got {:?}",
        reply.body
    );
}

/// What a refusal for the size of the image carries: the status, the envelope's `__type`, the
/// body's own `Code`, the class's fixed wording, and no answer about an image nothing analysed.
fn assert_too_large(case: &str, reply: &Reply) {
    assert_eq!(
        reply.status, 400,
        "case {case:?}: expected HTTP 400, got {} with {:?}",
        reply.status, reply.body
    );
    assert_eq!(
        reply.error_code(),
        "ImageTooLargeException",
        "case {case:?}: expected __type ImageTooLargeException, got {:?}",
        reply.body
    );
    assert_eq!(
        reply.string("Code").as_deref(),
        Some("ImageTooLargeException"),
        "case {case:?}: expected the body's own Code ImageTooLargeException, got {:?}",
        reply.body
    );
    assert_eq!(
        reply.string("Message").as_deref(),
        Some(IMAGE_TOO_LARGE_MESSAGE),
        "case {case:?}: expected the message {IMAGE_TOO_LARGE_MESSAGE:?}, got {:?}",
        reply.body
    );
    assert!(
        reply.field("Persons").is_none() && reply.field("Summary").is_none(),
        "case {case:?}: a refusal carries no person and no summary, got {:?}",
        reply.body
    );
}

/// RULE: an inline image up to this operation's own ceiling is analysed, and every size past it
/// is refused as too large — up to the model's own constraint, past which the boundary refuses
/// the request for the member it violated.
#[tokio::test]
async fn an_inline_image_is_analysed_up_to_this_operations_ceiling_and_refused_past_it() {
    let router = seeded().await;
    // (case, the size of the image, how it must be answered)
    let sizes: [(&str, usize, Answer); 6] = [
        ("far under the ceiling", 64 * 1024, Answer::Analysed),
        // The recorded case this issue was filed from: exactly the ceiling is analysed, and one
        // byte more is not.
        ("exactly the ceiling", PPE_CEILING, Answer::Analysed),
        ("one byte past the ceiling", PPE_CEILING + 1, Answer::TooLarge),
        (
            "between the ceiling and the member limit",
            PPE_CEILING + 256 * 1024,
            Answer::TooLarge,
        ),
        ("exactly the member limit", IMAGE_BLOB_MAX, Answer::TooLarge),
        (
            "one byte past the member limit",
            IMAGE_BLOB_MAX + 1,
            Answer::Refused,
        ),
    ];
    for (case, size, answer) in sizes {
        let reply = detect_equipment(&router, bytes_image(&png_of_size(size))).await;
        match answer {
            Answer::Analysed => assert_analysed(case, &reply),
            Answer::TooLarge => assert_too_large(case, &reply),
            Answer::Refused => assert_constraint_violation(case, &reply),
        }
    }
}

/// How one size must be answered.
#[derive(Debug, Clone, Copy)]
enum Answer {
    /// The image is inside the ceiling, so it is analysed.
    Analysed,
    /// It is past the ceiling the operation publishes, so the handler refuses it as too large.
    TooLarge,
    /// It is past the model's own constraint, so the boundary refuses the request.
    Refused,
}

/// What the boundary's refusal of an image past the model's own `ImageBlob` constraint carries:
/// the constraint violation, naming the member path and the modelled limit — and NO value,
/// because a blob's content is never echoed and the length alone is not a value any caller
/// sent.
fn assert_constraint_violation(case: &str, reply: &Reply) {
    assert_eq!(
        reply.status, 400,
        "case {case:?}: expected HTTP 400, got {} with {:?}",
        reply.status, reply.body
    );
    assert_eq!(
        reply.error_code(),
        "ValidationException",
        "case {case:?}: expected ValidationException, got {:?}",
        reply.body
    );
    let message = reply.string("message").unwrap_or_default();
    assert_eq!(
        message,
        format!(
            "1 validation error detected: Value at 'image.bytes' failed to satisfy constraint: \
             Member must have length less than or equal to {IMAGE_BLOB_MAX}"
        ),
        "case {case:?}: the clause names the member path and the modelled limit and quotes no \
         value, got {message:?}"
    );
}

/// RULE: the ceiling bounds the image CONTENT, so an S3-sourced image is bounded by the same
/// ceiling as an inline one — the model's constraint on the inline member is not what enforces
/// it.
#[tokio::test]
async fn an_s3_sourced_image_is_bounded_by_the_same_ceiling() {
    let router = seeded().await;
    assert_analysed(
        "a staged object of exactly the ceiling",
        &detect_equipment(&router, staged_image(STAGED_AT_CEILING)).await,
    );
    assert_too_large(
        "a staged object one byte past the ceiling",
        &detect_equipment(&router, staged_image(STAGED_PAST_CEILING)).await,
    );
}

/// RULE: the ceiling is the CALLING operation's. The image one byte past this operation's
/// ceiling is inside the general image surface's, so the operations of that surface analyse the
/// very bytes this one refuses — whichever way the image is submitted.
#[tokio::test]
async fn the_general_image_surface_analyses_what_this_operation_refuses() {
    let router = seeded().await;
    let past = png_of_size(PPE_CEILING + 1);
    for (case, image) in [
        ("one byte past the ceiling, inline", bytes_image(&past)),
        (
            "one byte past the ceiling, from the store",
            staged_image(STAGED_PAST_CEILING),
        ),
    ] {
        assert_too_large(
            &format!("{case}, through the operation whose ceiling it is past"),
            &detect_equipment(&router, image.clone()).await,
        );
        for operation in ["DetectFaces", "DetectLabels"] {
            let reply = call(&router, operation, json!({ "Image": image.clone() })).await;
            assert_eq!(
                reply.status,
                200,
                "case {case:?}: {operation} analyses an image inside ITS ceiling, got {} with \
                 {:?}",
                reply.status,
                reply.body
            );
        }
    }
}
