// SPDX-License-Identifier: CC0-1.0

//! The DIMENSIONS of the image an operation analyses, end to end over the wire (`awsJson1_1`,
//! `POST /` with `X-Amz-Target: RekognitionService.<operation>`), dispatched through the same
//! [`MultiServiceRouter`] the production emulator mounts, with the emulator's own Amazon S3
//! mounted beside this service on ONE engine so an image can be submitted either way.
//!
//! THE RULE UNDER TEST: an image operation analyses any image it can decode whose dimensions
//! are inside the ones AWS publishes FOR THAT OPERATION, however many pixels the image holds
//! in all, and refuses one outside them with that operation's own error class and message:
//!
//! * the general image surface analyses each side up to [`MAX_DIMENSION`] pixels and reports
//!   an image past that as one whose format it does not read — `InvalidImageFormatException`
//!   with that class's fixed sentence, which interpolates nothing from the request;
//! * `DetectLabels` is bounded by the same maximum and words its refusal as
//!   `ImageTooLargeException` STATING the dimensions measured and the maximum they are past;
//! * `DetectProtectiveEquipment` has its own FLOOR under each side
//!   ([`PPE_MIN_DIMENSION`]) and refuses an image under it for the parameter it violated —
//!   `InvalidParameterException` with that class's fixed sentence — as it does a
//!   `SummarizationAttributes` naming no equipment type at all.
//!
//! The tables span what the rule generalises over: which side carries the extreme (width,
//! height, both), how far from the bound it is (far inside, exactly at it, one pixel past it,
//! far past it), how many pixels the image holds in all (including more than the four million
//! a resampling analysis measures over, which is not a bound on the request), which operation
//! analyses it, and how the image was submitted (inline, from an object of the store). Each
//! image is a REAL PNG the service decodes, so every answer is about the image's DIMENSIONS
//! and not about its format.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The router harness, the dispatch helper, the reduced reply and the drawn portrait come from
// the suites that already own them rather than being built a second time here.
use crate::face_collections::{bytes_image, call, Reply};
use crate::face_detection::{harness_with_object_store, s3, Portrait, BUCKET};

/// The largest a side of an image the general image surface analyses may measure, in pixels:
/// Rekognition's documented maximum image dimension, which is also the limit `DetectLabels`
/// states in its own refusal.
const MAX_DIMENSION: u32 = 10_000;

/// The smallest a side of an image `DetectProtectiveEquipment` analyses may measure.
const PPE_MIN_DIMENSION: u32 = 64;

/// The wording each refusal class carries. Fixed text for the class: the first two
/// interpolate nothing from the request at all, and the third interpolates only the
/// dimensions measured and the maximum they were measured against
/// ([`over_dimension_message`]).
const INVALID_IMAGE_FORMAT_MESSAGE: &str = "Request has invalid image format";
const INVALID_PARAMETERS_MESSAGE: &str = "Request has invalid parameters";
const IMAGE_TOO_LARGE_MESSAGE: &str = "Image size is too large";

/// The most pixels a frame this emulator decodes may hold. NOT an AWS limit: an
/// emulator-side bound on how much memory one compressed image may be made to cost, answered
/// with the modelled too-large class in its own fixed wording. An image inside it is
/// analysed whatever its shape, which is what every other case of this suite submits.
const MAX_DECODED_PIXELS: u64 = 16 * 1024 * 1024;

/// Every `ProtectiveEquipmentType` the model declares
/// (`smithy_query(query="shape",shape="ProtectiveEquipmentType")`: FACE_COVER | HAND_COVER |
/// HEAD_COVER), so a summary naming any one of them is asked for by this suite.
const EQUIPMENT_TYPES: [&str; 3] = ["FACE_COVER", "HAND_COVER", "HEAD_COVER"];

/// The key the staged over-dimension image of this suite lives under.
const STAGED_PAST_MAXIMUM: &str = "dimensions/past-the-maximum.png";

/// A readable PNG of exactly `width` by `height` pixels, with no face drawn on it: an answer
/// about it is an answer about its dimensions.
fn png(width: u32, height: u32) -> Vec<u8> {
    Portrait::blank(width, height, 120).png()
}

/// `DetectLabels`' refusal for an image past the maximum dimension, as AWS words it: fixed
/// text around the measured width and height and the maximum they are past.
fn over_dimension_message(width: u32, height: u32) -> String {
    format!(
        "Input image dimensions {width} x {height} exceed maximum dimension size of \
         {MAX_DIMENSION} pixels"
    )
}

/// One `Image` the emulator analyses, inline.
async fn analyse(router: &MultiServiceRouter, operation: &str, image: Value) -> Reply {
    call(router, operation, json!({ "Image": image })).await
}

/// What a refusal carries: the status, the envelope's `__type`, the body's own `Code`, the
/// class's wording, and no answer about an image nothing analysed.
fn assert_refused(case: &str, reply: &Reply, code: &str, message: &str) {
    assert_eq!(
        reply.status, 400,
        "case {case:?}: expected HTTP 400, got {} with {:?}",
        reply.status, reply.body
    );
    assert_eq!(
        reply.error_code(),
        code,
        "case {case:?}: expected __type {code}, got {:?}",
        reply.body
    );
    assert_eq!(
        reply.string("Code").as_deref(),
        Some(code),
        "case {case:?}: expected the body's own Code {code}, got {:?}",
        reply.body
    );
    assert_eq!(
        reply.string("Message").as_deref(),
        Some(message),
        "case {case:?}: expected the message {message:?}, got {:?}",
        reply.body
    );
    for member in [
        "FaceDetails",
        "Labels",
        "LabelModelVersion",
        "CelebrityFaces",
        "UnrecognizedFaces",
        "Persons",
    ] {
        assert!(
            reply.field(member).is_none(),
            "case {case:?}: a refusal carries no {member}, got {:?}",
            reply.body
        );
    }
}

/// The dimensions INSIDE what the general image surface analyses, with what each one is here
/// to show. The third holds more pixels than the four million one analysis measures over, so
/// it pins that budget as a resolution the analysis runs at rather than a limit on the
/// request.
fn within_the_maximum() -> [(&'static str, u32, u32); 4] {
    [
        ("far inside the maximum", 320, 240),
        ("exactly the maximum, on the width", MAX_DIMENSION, 80),
        ("exactly the maximum, on the height", 80, MAX_DIMENSION),
        ("inside the maximum, past four million pixels", 5_000, 900),
    ]
}

/// The dimensions PAST what any of these operations analyses: one pixel past the maximum on
/// each side, and far past it on each side. Every row keeps the OTHER side short, so a case
/// about a dimension costs a strip rather than the hundred million pixels two extreme sides
/// would hold.
fn past_the_maximum() -> [(&'static str, u32, u32); 4] {
    [
        ("one pixel past the maximum, on the width", MAX_DIMENSION + 1, 80),
        ("one pixel past the maximum, on the height", 80, MAX_DIMENSION + 1),
        ("far past the maximum, on the width", 4 * MAX_DIMENSION, 80),
        ("far past the maximum, on the height", 80, 4 * MAX_DIMENSION),
    ]
}

/// RULE: every operation of the general image surface analyses an image whose sides are
/// inside the published maximum, whatever the image holds in all, and answers with the
/// members it always carries.
#[tokio::test]
async fn the_image_surface_analyses_every_image_inside_the_maximum_dimension() {
    let router = harness_with_object_store();
    for (case, width, height) in within_the_maximum() {
        let image = bytes_image(&png(width, height));
        let faces = analyse(&router, "DetectFaces", image.clone()).await;
        assert_eq!(
            faces.status, 200,
            "case {case:?}: DetectFaces analyses a {width}x{height} image, got {} with {:?}",
            faces.status, faces.body
        );
        assert!(
            faces.field("FaceDetails").is_some_and(Value::is_array),
            "case {case:?}: an analysed image reports the faces measured in it, got {:?}",
            faces.body
        );

        let labels = analyse(&router, "DetectLabels", image.clone()).await;
        assert_eq!(
            labels.status, 200,
            "case {case:?}: DetectLabels analyses a {width}x{height} image, got {} with {:?}",
            labels.status, labels.body
        );
        assert!(
            labels.field("Labels").is_some_and(Value::is_array)
                && labels.field("LabelModelVersion").is_some(),
            "case {case:?}: an analysed image reports Labels and the model behind them, got {:?}",
            labels.body
        );

        let celebrities = analyse(&router, "RecognizeCelebrities", image).await;
        assert_eq!(
            celebrities.status, 200,
            "case {case:?}: RecognizeCelebrities analyses a {width}x{height} image, got {} with \
             {:?}",
            celebrities.status, celebrities.body
        );
        assert!(
            celebrities
                .field("CelebrityFaces")
                .is_some_and(Value::is_array)
                && celebrities
                    .field("UnrecognizedFaces")
                    .is_some_and(Value::is_array),
            "case {case:?}: both lists of the partition are present, got {:?}",
            celebrities.body
        );
    }
}

/// RULE: past that maximum the image is not one these operations decode, so the refusal is
/// the unsupported-format class with its own fixed sentence — for every operation of the
/// surface, however the extreme side is reached.
#[tokio::test]
async fn the_image_surface_refuses_a_dimension_past_the_maximum_as_an_unreadable_format() {
    let router = harness_with_object_store();
    for (case, width, height) in past_the_maximum() {
        let image = bytes_image(&png(width, height));
        for operation in ["DetectFaces", "RecognizeCelebrities"] {
            let reply = analyse(&router, operation, image.clone()).await;
            assert_refused(
                &format!("{case}, through {operation}"),
                &reply,
                "InvalidImageFormatException",
                INVALID_IMAGE_FORMAT_MESSAGE,
            );
        }
        // The same gate guards an image the operation only reads faces OFF: the source image
        // of a comparison is refused before the target is looked at.
        let compared = call(
            &router,
            "CompareFaces",
            json!({
                "SourceImage": image,
                "TargetImage": bytes_image(&png(320, 240)),
            }),
        )
        .await;
        assert_refused(
            &format!("{case}, as the source image of CompareFaces"),
            &compared,
            "InvalidImageFormatException",
            INVALID_IMAGE_FORMAT_MESSAGE,
        );
    }
}

/// RULE: `DetectLabels` is bounded by the same maximum but words its refusal as the too-large
/// class STATING the dimensions it measured and the maximum they are past.
#[tokio::test]
async fn detect_labels_states_the_measured_dimensions_and_the_maximum() {
    let router = harness_with_object_store();
    for (case, width, height) in past_the_maximum() {
        let reply = analyse(&router, "DetectLabels", bytes_image(&png(width, height))).await;
        assert_refused(
            case,
            &reply,
            "ImageTooLargeException",
            &over_dimension_message(width, height),
        );
    }
}

/// RULE: the limits bound the IMAGE, so an image of the object store is bounded exactly as an
/// inline one is — the way it was submitted is not what the gate reads.
#[tokio::test]
async fn the_dimension_gate_is_the_same_for_an_image_of_the_store() {
    let router = harness_with_object_store();
    assert_eq!(
        s3(&router, &format!("/{BUCKET}"), &[]).await,
        200,
        "the image bucket must be created first"
    );
    let past = png(MAX_DIMENSION + 1, 80);
    assert_eq!(
        s3(&router, &format!("/{BUCKET}/{STAGED_PAST_MAXIMUM}"), &past).await,
        200,
        "the over-dimension image must be stored"
    );
    let staged = json!({ "S3Object": { "Bucket": BUCKET, "Name": STAGED_PAST_MAXIMUM } });
    assert_refused(
        "a staged object one pixel past the maximum, through DetectFaces",
        &analyse(&router, "DetectFaces", staged.clone()).await,
        "InvalidImageFormatException",
        INVALID_IMAGE_FORMAT_MESSAGE,
    );
    assert_refused(
        "a staged object one pixel past the maximum, through DetectLabels",
        &analyse(&router, "DetectLabels", staged).await,
        "ImageTooLargeException",
        &over_dimension_message(MAX_DIMENSION + 1, 80),
    );
}

/// RULE: `DetectProtectiveEquipment` analyses an image from its own minimum dimension
/// upwards, refusing one under that minimum on either side for the parameter it violated,
/// and refusing one past the maximum dimension the service analyses as the size-or-resolution
/// condition `ImageTooLargeException` names this operation for — two ends, two classes.
#[tokio::test]
async fn protective_equipment_analyses_from_its_minimum_dimension_upwards() {
    let router = harness_with_object_store();
    // (case, width, height, how the operation answers it)
    let sizes: [(&str, u32, u32, PpeAnswer); 8] = [
        ("exactly the minimum on both sides", PPE_MIN_DIMENSION, PPE_MIN_DIMENSION, PpeAnswer::Analysed),
        ("one pixel under the minimum, on the width", PPE_MIN_DIMENSION - 1, PPE_MIN_DIMENSION, PpeAnswer::UnderTheFloor),
        ("one pixel under the minimum, on the height", PPE_MIN_DIMENSION, PPE_MIN_DIMENSION - 1, PpeAnswer::UnderTheFloor),
        ("far under the minimum on both sides", 16, 16, PpeAnswer::UnderTheFloor),
        ("well inside the minimum", 320, 240, PpeAnswer::Analysed),
        // Longer than a square of 4096 on one side, which this operation analyses: its own
        // bound is the floor under each side, not a ceiling at that square.
        ("long on the width, inside the maximum", 4_097, PPE_MIN_DIMENSION, PpeAnswer::Analysed),
        ("long on the height, inside the maximum", PPE_MIN_DIMENSION, 4_097, PpeAnswer::Analysed),
        ("past the maximum dimension", MAX_DIMENSION + 1, PPE_MIN_DIMENSION, PpeAnswer::PastTheMaximum),
    ];
    for (case, width, height, answer) in sizes {
        let reply = analyse(
            &router,
            "DetectProtectiveEquipment",
            bytes_image(&png(width, height)),
        )
        .await;
        match answer {
            PpeAnswer::Analysed => {
                assert_eq!(
                    reply.status, 200,
                    "case {case:?}: a {width}x{height} image is analysed, got {} with {:?}",
                    reply.status, reply.body
                );
                assert!(
                    reply.field("Persons").is_some_and(Value::is_array)
                        && reply.field("ProtectiveEquipmentModelVersion").is_some(),
                    "case {case:?}: an analysed image reports the persons measured in it and \
                     the model behind them, got {:?}",
                    reply.body
                );
            }
            // Under this operation's own floor the image is the parameter that violated a
            // constraint; past the maximum it is the size-or-resolution the too-large class
            // is documented for, naming this operation.
            PpeAnswer::UnderTheFloor => assert_refused(
                case,
                &reply,
                "InvalidParameterException",
                INVALID_PARAMETERS_MESSAGE,
            ),
            PpeAnswer::PastTheMaximum => assert_refused(
                case,
                &reply,
                "ImageTooLargeException",
                IMAGE_TOO_LARGE_MESSAGE,
            ),
        }
    }
}

/// How `DetectProtectiveEquipment` answers one image's dimensions.
#[derive(Debug, Clone, Copy)]
enum PpeAnswer {
    /// Inside both ends: the image is analysed.
    Analysed,
    /// Under the floor this operation publishes under each side.
    UnderTheFloor,
    /// Past the maximum dimension the service analyses.
    PastTheMaximum,
}

/// RULE: the maximum dimension bounds each SIDE, not the pixels a frame holds, so an image
/// inside it is analysed however many pixels it carries — up to the frame this emulator can
/// decode, past which the answer is the modelled too-large class in its own fixed wording
/// (not the dimension sentence, which is about the published dimensions).
#[tokio::test]
async fn a_frame_past_what_the_emulator_decodes_is_refused_as_too_large() {
    let router = harness_with_object_store();
    // The smallest square past the decoded-frame bound, and a strip of the same area: the
    // bound is on the pixels held, so the shape does not change the answer.
    let side = (MAX_DECODED_PIXELS as f64).sqrt() as u32 + 1;
    for (case, width, height) in [
        ("a square just past the decoded-frame bound", side, side),
        ("a strip of the same area", side * 2, side / 2 + 2),
    ] {
        let image = bytes_image(&png(width, height));
        for operation in ["DetectFaces", "DetectLabels", "DetectProtectiveEquipment"] {
            assert_refused(
                &format!("{case}, through {operation}"),
                &analyse(&router, operation, image.clone()).await,
                "ImageTooLargeException",
                IMAGE_TOO_LARGE_MESSAGE,
            );
        }
    }
}

/// RULE: a summary is a summary OF equipment types, so `SummarizationAttributes` naming none
/// identifies nothing to summarize and violates the constraint on that parameter, while one
/// naming any modelled type is summarized.
#[tokio::test]
async fn protective_equipment_refuses_a_summary_that_names_no_equipment_type() {
    let router = harness_with_object_store();
    let image = bytes_image(&png(320, 240));
    for confidence in [50, 80, 100] {
        let reply = call(
            &router,
            "DetectProtectiveEquipment",
            json!({
                "Image": image.clone(),
                "SummarizationAttributes": {
                    "MinConfidence": confidence,
                    "RequiredEquipmentTypes": [],
                },
            }),
        )
        .await;
        assert_refused(
            &format!("a summary of no equipment type at MinConfidence {confidence}"),
            &reply,
            "InvalidParameterException",
            INVALID_PARAMETERS_MESSAGE,
        );
    }
    for equipment in EQUIPMENT_TYPES {
        let reply = call(
            &router,
            "DetectProtectiveEquipment",
            json!({
                "Image": image.clone(),
                "SummarizationAttributes": {
                    "MinConfidence": 80,
                    "RequiredEquipmentTypes": [equipment],
                },
            }),
        )
        .await;
        assert_eq!(
            reply.status, 200,
            "case {equipment:?}: a summary naming a modelled type is summarized, got {} with \
             {:?}",
            reply.status, reply.body
        );
        assert!(
            reply.field("Summary").is_some(),
            "case {equipment:?}: the request asked for a summary, got {:?}",
            reply.body
        );
    }
}
