// SPDX-License-Identifier: CC0-1.0

//! `DetectLabels` narrowed by `MaxLabels` and `MinConfidence`, end to end over the wire
//! (`awsJson1_1`, `POST /` with `X-Amz-Target: RekognitionService.DetectLabels`) and through the
//! same [`MultiServiceRouter`] the production emulator mounts, for a frame submitted inline and
//! for the same bytes read back out of this emulator's own Amazon S3.
//!
//! THE RULE UNDER TEST: a frame this service decodes is reported by EVERY concept its own
//! readings establish, each at the share of the frame that reading establishes it over and never
//! at a reading belonging to another concept — so a frame several readings hold of is answered
//! with several labels at the several shares measured for them, and the request's own narrowing
//! has a ranked, spread answer to work on: "the service returns the specified number of highest
//! confidence labels", so `MaxLabels` is a hard cap over that order, and "Amazon Rekognition
//! doesn't return any labels with confidence lower than this specified value", so `MinConfidence`
//! is a monotone filter over the SAME scores — raising it can only remove labels of the wider
//! answer, never add one and never re-score one.
//!
//! Every frame below is DRAWN by the test, and the table spans what the rule generalises over:
//! the composition drawn (a surface graded within one colour family, a fine repeat, a graded
//! surface one boundary divides), the colour drawn (chromatic, achromatic), the size of the frame,
//! the encoded format, and whether the bytes were submitted inline or read from an S3 object. A
//! closing sweep draws graded frames from a stated seed, so a failing case is redrawn from the
//! seed its assertion names.

use image::{ImageFormat, Rgb, RgbImage};
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::face_collections::{bytes_image, call, harness, Reply};
use crate::face_detection::{harness_with_object_store, s3, BUCKET};
use crate::measured_labels_cover_every_frame::{encoded, striped, Draw};

/// `MinConfidence` is `Percent`, `range 0..100`, and `MaxLabels` is `UInteger`, `range 0..` with a
/// published ceiling of "1000 labels"
/// (`smithy_query(query="operation",operation="DetectLabels")`).
const PERCENT_MAX: f64 = 100.0;

/// The floor the narrowing relations are read at, and the raised floor they are read at again:
/// both are `Percent` values a client may send, and the second is high enough that a concept
/// established over only part of a frame no longer clears it.
const FLOOR: f64 = 70.0;
const RAISED_FLOOR: f64 = 95.0;

/// The cap a request asking for a whole answer sends.
const WIDE_CAP: i64 = 10;

/// One `DetectLabels` call.
async fn detect(router: &MultiServiceRouter, body: Value) -> Reply {
    call(router, "DetectLabels", body).await
}

/// The `Labels` of a successful answer, read with the model that produced it asserted present.
fn labels_of(case: &str, reply: &Reply) -> Vec<Value> {
    assert_eq!(
        reply.status, 200,
        "case {case:?}: DetectLabels answers a frame it can decode, got {} with {:?}",
        reply.status, reply.body
    );
    assert!(
        reply.string("LabelModelVersion").is_some(),
        "case {case:?}: label detection ran, so the model that ran is named, got {:?}",
        reply.body
    );
    reply
        .field("Labels")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: Labels is present, got {:?}", reply.body))
}

/// The names reported, in the order they were reported.
fn names(labels: &[Value]) -> Vec<String> {
    labels
        .iter()
        .filter_map(|label| label.get("Name").and_then(Value::as_str))
        .map(str::to_string)
        .collect()
}

/// One label's measured confidence.
fn confidence(case: &str, label: &Value) -> f64 {
    label
        .get("Confidence")
        .and_then(Value::as_f64)
        .unwrap_or_else(|| {
            panic!("case {case:?}: a label carries the confidence measured for it, got {label:?}")
        })
}

/// What the labels of `answer` are above `floor`, in the order the answer already holds them:
/// what a monotone filter over the same scores leaves of it.
fn above(case: &str, answer: &[Value], floor: f64) -> Vec<Value> {
    answer
        .iter()
        .filter(|label| confidence(case, label) >= floor)
        .cloned()
        .collect()
}

/// One frame read through one image source: the whole narrowing contract, asserted against the
/// one scored answer the service measured. Returns how many labels the raised floor removed from
/// the wide answer, so the table can assert that the filter is observable somewhere in it.
async fn assert_narrowing_relations(
    router: &MultiServiceRouter,
    case: &str,
    image: &Value,
) -> usize {
    let wide_reply = detect(
        router,
        json!({ "Image": image, "MaxLabels": WIDE_CAP, "MinConfidence": FLOOR }),
    )
    .await;
    let model = wide_reply.string("LabelModelVersion");
    let wide = labels_of(case, &wide_reply);

    // Several readings hold of this frame, so several labels are reported for it: an answer of
    // one label is an answer no cap and no floor can be observed on.
    assert!(
        wide.len() >= 2,
        "case {case:?}: this frame's own readings establish more than one concept of it, so it \
         is reported by more than one label above {FLOOR}, got {wide:?}"
    );
    for label in &wide {
        assert!(
            (FLOOR..=PERCENT_MAX).contains(&confidence(case, label)),
            "case {case:?}: every label of this answer clears the floor the request named and \
             is a percentage, got {label:?}"
        );
    }
    for pair in wide.windows(2) {
        assert!(
            confidence(case, &pair[0]) >= confidence(case, &pair[1]),
            "case {case:?}: \"the service returns the specified number of highest confidence \
             labels\", so the answer is ordered highest first, got {:?}",
            names(&wide)
        );
    }
    let spread: Vec<f64> = wide.iter().map(|label| confidence(case, label)).collect();
    assert!(
        spread.iter().any(|measured| *measured != spread[0]),
        "case {case:?}: each concept is reported at its OWN measurement, so the answer carries \
         confidences that differ rather than one value at the top of the scale, got {spread:?}"
    );

    // The cap is a hard cap over that order: one asks for the highest-confidence label, and a cap
    // past the answer's own length takes nothing away.
    for cap in 1..=(wide.len() + 1) {
        let capped = labels_of(
            case,
            &detect(
                router,
                json!({ "Image": image, "MaxLabels": cap, "MinConfidence": FLOOR }),
            )
            .await,
        );
        assert_eq!(
            capped,
            wide.iter().take(cap).cloned().collect::<Vec<Value>>(),
            "case {case:?}: a cap of {cap} keeps the {cap} highest-confidence labels of the wide \
             answer and re-scores none, got {capped:?} of {wide:?}"
        );
    }

    // The floor is a monotone filter over the same scores: every raised floor leaves exactly the
    // labels of the wide answer that clear it, so each answer is a subset of the one below it.
    let mut previous = names(&wide);
    for floor in [FLOOR, 80.0, 90.0, RAISED_FLOOR, PERCENT_MAX] {
        let narrowed_reply = detect(
            router,
            json!({ "Image": image, "MaxLabels": WIDE_CAP, "MinConfidence": floor }),
        )
        .await;
        assert_eq!(
            narrowed_reply.status, 200,
            "case {case:?}: a floor of {floor} is a Percent the operation answers, got {:?}",
            narrowed_reply.body
        );
        assert_eq!(
            narrowed_reply.string("LabelModelVersion"),
            model,
            "case {case:?}: the same detection answered both calls, so it names the same model"
        );
        let narrowed = narrowed_reply.list("Labels");
        assert_eq!(
            narrowed,
            above(case, &wide, floor),
            "case {case:?}: a floor of {floor} keeps the labels of the wide answer that clear \
             it, at the confidences already measured for them, got {narrowed:?} of {wide:?}"
        );
        for name in names(&narrowed) {
            assert!(
                previous.contains(&name),
                "case {case:?}: raising the floor to {floor} can only remove labels, so {name:?} \
                 was already in the answer below it, got {previous:?}"
            );
        }
        previous = names(&narrowed);
    }

    wide.len() - above(case, &wide, RAISED_FLOOR).len()
}

/// One row of the table: what was drawn and its bytes.
struct Frame {
    case: &'static str,
    key: &'static str,
    bytes: Vec<u8>,
}

/// A frame graded across its width WITHIN one colour family: every step in it is the gentle
/// detail of one surface rather than a boundary, and the one family its tones belong to covers
/// every pixel of it — two readings established to different degrees.
///
/// The tones stay between the lightness bounds the achromatic and chromatic families are told
/// apart by, so the whole ramp falls in one family.
fn narrowly_graded(width: u32, height: u32, from: [u8; 3], to: [u8; 3]) -> RgbImage {
    RgbImage::from_fn(width, height, |x, _| {
        let across = f64::from(x) / f64::from(width.max(1));
        Rgb([0, 1, 2].map(|channel| {
            let (start, end) = (f64::from(from[channel]), f64::from(to[channel]));
            (start + (end - start) * across) as u8
        }))
    })
}

/// The same graded surface with one block painted over it in a contrasting tone: the grade's own
/// detail, plus the boundaries the block's edges are.
fn graded_with_a_block(width: u32, height: u32, from: [u8; 3], to: [u8; 3]) -> RgbImage {
    let mut frame = narrowly_graded(width, height, from, to);
    for y in (height / 3)..(height / 3 + height / 6).min(height) {
        for x in (width / 3)..(width / 3 + width / 6).min(width) {
            frame.put_pixel(x, y, Rgb([250, 250, 250]));
        }
    }
    frame
}

/// The rows, one per thing the rule generalises over: the composition drawn, the colour drawn,
/// the size of the frame and the encoded format.
fn frames() -> Vec<Frame> {
    vec![
        Frame {
            case: "a frame graded within one achromatic family, as a decodable JPEG",
            key: "graded-achromatic.jpg",
            bytes: encoded(
                &narrowly_graded(64, 64, [90, 90, 90], [160, 160, 160]),
                ImageFormat::Jpeg,
            ),
        },
        Frame {
            case: "the same frame in the other format the service reads",
            key: "graded-achromatic.png",
            bytes: encoded(
                &narrowly_graded(64, 64, [90, 90, 90], [160, 160, 160]),
                ImageFormat::Png,
            ),
        },
        Frame {
            case: "a larger frame graded within one chromatic family",
            key: "graded-chromatic.png",
            bytes: encoded(
                &narrowly_graded(120, 96, [150, 40, 40], [205, 70, 70]),
                ImageFormat::Png,
            ),
        },
        Frame {
            case: "a finely repeated frame of two tones of one colour family",
            key: "repeated.png",
            bytes: encoded(&striped(120, 120, 2, 110, 150), ImageFormat::Png),
        },
        Frame {
            case: "a graded surface one block's edges divide",
            key: "graded-block.png",
            bytes: encoded(
                &graded_with_a_block(120, 96, [90, 90, 90], [160, 160, 160]),
                ImageFormat::Png,
            ),
        },
    ]
}

/// A frame this service decodes is answered with the several concepts its own readings establish,
/// at the several shares measured for them, and `MaxLabels` and `MinConfidence` then narrow that
/// one scored answer — the cap keeping its highest-confidence labels, the floor keeping the labels
/// of it that clear the floor. Asserted for every row of the table through both image sources the
/// operation accepts: "you pass the input image as base64-encoded image bytes or as a reference to
/// an image in an Amazon S3 bucket".
#[tokio::test]
async fn a_decodable_frame_is_answered_with_a_ranked_answer_both_sources_narrow_alike() {
    let router = harness_with_object_store();
    assert_eq!(
        s3(&router, &format!("/{BUCKET}"), &[]).await,
        200,
        "the bucket the frames are staged in must be created"
    );
    let mut narrowed_somewhere = 0_usize;
    for frame in frames() {
        let case = frame.case;
        let inline = bytes_image(&frame.bytes);
        narrowed_somewhere += assert_narrowing_relations(&router, case, &inline).await;

        assert_eq!(
            s3(&router, &format!("/{BUCKET}/{}", frame.key), &frame.bytes).await,
            200,
            "case {case:?}: the frame must be staged"
        );
        let staged = json!({ "S3Object": { "Bucket": BUCKET, "Name": frame.key } });
        assert_narrowing_relations(&router, case, &staged).await;
        let from_s3 = labels_of(
            case,
            &detect(
                &router,
                json!({ "Image": staged, "MaxLabels": WIDE_CAP, "MinConfidence": FLOOR }),
            )
            .await,
        );
        let submitted = labels_of(
            case,
            &detect(
                &router,
                json!({ "Image": inline, "MaxLabels": WIDE_CAP, "MinConfidence": FLOOR }),
            )
            .await,
        );
        assert_eq!(
            from_s3, submitted,
            "case {case:?}: a frame read from an S3 object measures what the same bytes measure \
             inline, got {from_s3:?} against {submitted:?}"
        );
    }
    assert!(
        narrowed_somewhere > 0,
        "the rows measure concepts on both sides of {RAISED_FLOOR}, so raising the floor to it \
         removes labels from at least one of them"
    );
}

/// The same relations, swept over GENERATED graded frames: whatever tone and size a frame graded
/// within one colour family comes out at, its readings establish more than one concept of it, at
/// confidences that differ, and the cap and the floor narrow that ranked answer. The seed of a
/// failing case is named by its assertion, so the frame that failed is drawn again from it.
#[tokio::test]
async fn a_swept_graded_frame_is_answered_with_a_ranked_answer_the_narrowing_works_on() {
    let router = harness();
    for case in 0..8_u64 {
        let seed = 0x9E37_79B9_7F4A_7C15_u64.wrapping_mul(case + 1);
        let mut draw = Draw::from(seed);
        // A tone and a span that keep the whole ramp inside the one achromatic family, so the
        // colour reading covers all of the frame while its surface carries detail everywhere:
        // the span is wide enough that every column of the frame is a tone of its own, which is
        // what a step is measured between.
        let base = 60 + draw.next_byte() % 11;
        let span = 110_u8;
        let (from, to) = ([base, base, base], [base + span, base + span, base + span]);
        // Narrow enough that the ramp changes tone at every column, and wide enough that a step
        // can be measured over most of the frame, which is what the textured surface is
        // established over.
        let width = 24 + u32::from(draw.next_byte() % 73);
        let height = 24 + u32::from(draw.next_byte() % 41);
        let drawn = format!(
            "a frame of {width}x{height} graded from {from:?} to {to:?} from seed {seed}"
        );
        let bytes = encoded(&narrowly_graded(width, height, from, to), ImageFormat::Png);
        assert_narrowing_relations(&router, &drawn, &bytes_image(&bytes)).await;
    }
}
