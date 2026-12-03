// SPDX-License-Identifier: CC0-1.0

//! `DetectLabels` on a frame NOTHING DIVIDES — one drawn in a single colour, the picture a client
//! most often stores and then tags — end to end over the wire (`awsJson1_1`, `POST /` with
//! `X-Amz-Target: RekognitionService.DetectLabels`), submitted inline and read back out of this
//! emulator's own Amazon S3, through the same [`MultiServiceRouter`] the production emulator
//! mounts.
//!
//! THE RULE UNDER TEST: "for each object, scene, and concept the API returns one or more labels",
//! so every concept a frame's own readings establish is reported as a label of its own, at the
//! share of the frame that reading establishes it over. A frame no step of which divides it
//! establishes TWO of them — the colour family covering every pixel of it, and the unbroken
//! surface of one thing it is wherever a step could be measured — so such a frame is answered by a
//! RANKED list rather than by a single reading, and the two narrowing members have something to
//! narrow: "the service returns the specified number of highest confidence labels" (`MaxLabels`)
//! keeps a prefix of that list, and "Amazon Rekognition doesn't return any labels with confidence
//! lower than this specified value" (`MinConfidence`) keeps the labels of it that clear the floor,
//! at the confidences already measured for them. Neither re-scores a label and neither adds one.
//!
//! Every frame below is DRAWN by the test in one flat colour, and the test measures the same
//! surface share off the same pixels the service reads, so each expectation is computed rather
//! than recorded. The table spans what the rule generalises over: the colour drawn (chromatic,
//! achromatic, a hue two colour families share), the size of the frame — from one wide enough for
//! its surface to cover nearly all of it down to the smallest frame a step can be measured in at
//! all, where that share falls below the floors a request names — the encoded format, how the
//! image was submitted (inline or as an `S3Object`), and the narrowing asked for: every published
//! bound of `MinConfidence` and of `MaxLabels`, and one past each.

use image::{ImageFormat, RgbImage};
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::face_collections::{bytes_image, call, harness, Reply};
use crate::face_detection::{harness_with_object_store, s3, BUCKET};
// Drawn and measured with the kit the measurement suite owns, so one frame is drawn one way and
// one share measured one way for the whole crate.
use crate::measured_labels_cover_every_frame::{encoded, flat, steps};

/// The two concepts a frame nothing divides establishes.
const TEXTURE: &str = "Texture";
const MONOCHROME: &str = "Monochrome";

/// `MinConfidence` is `Percent`, `range 0..100`, and `MaxLabels` is `UInteger`, `range 0..` with a
/// published ceiling of "1000 labels"
/// (`smithy_query(query="operation",operation="DetectLabels")`).
const PERCENT_MIN: f64 = 0.0;
const PERCENT_MAX: f64 = 100.0;
const MAX_LABELS_LIMIT: i64 = 1_000;

/// The floor a request naming no `MinConfidence` is narrowed to: "if MinConfidence is not
/// specified, the operation returns labels with a confidence values greater than or equal to 55
/// percent".
const DEFAULT_MIN_CONFIDENCE: f64 = 55.0;

/// How far a reported percentage may sit from the one the test measured off the same pixels: the
/// two are the same arithmetic, so only the single precision the wire carries separates them.
const MEASURED_TOLERANCE: f64 = 0.05;

/// One `DetectLabels` call.
async fn detect(router: &MultiServiceRouter, body: Value) -> Reply {
    call(router, "DetectLabels", body).await
}

/// The `Labels` of a successful answer, with the model that produced it named.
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

/// One row of the table: a frame drawn in one flat colour, and the two readings it establishes —
/// the colour family covering every one of its pixels, and the share of it a step was measured
/// over, which is where its unbroken surface is established.
struct Uniform {
    case: &'static str,
    key: &'static str,
    bytes: Vec<u8>,
    surface: f64,
}

impl Uniform {
    fn drawn(
        case: &'static str,
        key: &'static str,
        width: u32,
        height: u32,
        colour: [u8; 3],
        format: ImageFormat,
    ) -> Self {
        let frame: RgbImage = flat(width, height, colour);
        // The same reading, off the same pixels: a frame drawn in one colour steps gentler than a
        // boundary wherever a step was measured at all, and divides nowhere.
        let (surface, divided) = steps(&frame);
        assert_eq!(
            divided, 0.0,
            "case {case:?}: a frame drawn in one colour is divided nowhere, got {divided}"
        );
        Self {
            case,
            key,
            bytes: encoded(&frame, format),
            surface,
        }
    }

    /// What the whole measurement of this frame is: the colour family covering all of it, then the
    /// unbroken surface across it, highest confidence first.
    fn measurement(&self) -> Vec<(&'static str, f64)> {
        vec![(MONOCHROME, PERCENT_MAX), (TEXTURE, self.surface)]
    }

    /// The labels of that measurement a narrowing leaves: those at or above the floor, the
    /// highest-confidence ones first, capped where the request named a cap.
    fn narrowed(&self, floor: f64, cap: Option<usize>) -> Vec<(&'static str, f64)> {
        self.measurement()
            .into_iter()
            .filter(|(_, measured)| *measured >= floor)
            .take(cap.unwrap_or(usize::MAX))
            .collect()
    }
}

/// The rows: one per thing the rule generalises over, each with the key it is staged in S3 under.
fn uniform_frames() -> Vec<Uniform> {
    vec![
        // The shape of the picture a client stores and then tags: a small baseline JPEG drawn in
        // one chromatic colour.
        Uniform::drawn("a frame drawn flat in one chromatic colour, as JPEG", "alpha.jpg", 64, 64, [200, 30, 30], ImageFormat::Jpeg),
        Uniform::drawn("the same frame in the other format the service reads", "alpha.png", 64, 64, [200, 30, 30], ImageFormat::Png),
        Uniform::drawn("a larger frame drawn flat in an achromatic colour", "white.png", 96, 96, [255, 255, 255], ImageFormat::Png),
        Uniform::drawn("a wide frame drawn flat in a colour two families share a hue with", "brown.png", 200, 120, [120, 70, 20], ImageFormat::Png),
        // Ten pixels of every twelve across and down carry a reading, so this frame's surface is
        // established over about seven tenths of it: above the default floor, below a floor of 95.
        Uniform::drawn("a small frame, whose surface covers less of it", "small.png", 12, 12, [40, 180, 60], ImageFormat::Png),
        // The smallest frame a step can be measured in at all: one reading in nine pixels, so its
        // surface is established over about a ninth of it and every floor above that removes it.
        Uniform::drawn("the smallest frame a step can be measured in", "tiny.png", 3, 3, [10, 10, 10], ImageFormat::Png),
    ]
}

/// The narrowings asked of each frame: (the case, the floor the request names, the cap it names).
/// Every published bound of both members is covered, and one past each.
fn narrowings() -> Vec<(&'static str, Option<f64>, Option<i64>)> {
    vec![
        ("no narrowing at all", None, None),
        ("the floor of the scale, which removes nothing", Some(PERCENT_MIN), None),
        ("a floor just above the floor of the scale", Some(1.0), None),
        ("the floor a request naming none is narrowed to", Some(DEFAULT_MIN_CONFIDENCE), None),
        ("a floor of seventy", Some(70.0), None),
        ("a floor of ninety-five", Some(95.0), None),
        ("the top of the scale", Some(PERCENT_MAX), None),
        ("the cap of one", Some(PERCENT_MIN), Some(1)),
        ("a cap of two", Some(PERCENT_MIN), Some(2)),
        ("a cap of three, which there is no third concept to fill", Some(PERCENT_MIN), Some(3)),
        ("the published ceiling of the cap", Some(PERCENT_MIN), Some(MAX_LABELS_LIMIT)),
        ("a cap past that ceiling", Some(PERCENT_MIN), Some(MAX_LABELS_LIMIT + 1)),
        ("the cap and a raised floor together", Some(95.0), Some(1)),
    ]
}

/// The request body for one frame and one narrowing.
fn request(image: Value, floor: Option<f64>, cap: Option<i64>) -> Value {
    let mut body = json!({ "Image": image });
    let members = body.as_object_mut().expect("the request is an object");
    if let Some(floor) = floor {
        members.insert("MinConfidence".to_string(), json!(floor));
    }
    if let Some(cap) = cap {
        members.insert("MaxLabels".to_string(), json!(cap));
    }
    body
}

/// The labels the answer must hold, name by name and confidence by confidence.
fn assert_answer(case: &str, labels: &[Value], expected: &[(&str, f64)]) {
    assert_eq!(
        names(labels),
        expected
            .iter()
            .map(|(name, _)| (*name).to_string())
            .collect::<Vec<String>>(),
        "case {case:?}: expected the labels of the measurement this narrowing leaves, \
         got {labels:?}"
    );
    for (label, (name, measured)) in labels.iter().zip(expected) {
        assert!(
            (confidence(case, label) - measured).abs() <= MEASURED_TOLERANCE,
            "case {case:?}: {name:?} is reported at the {measured} the test measured off the same \
             pixels, got {label:?}"
        );
    }
}

/// RULE: a frame nothing divides establishes both of the readings that can be taken off it, so it
/// is answered by a ranked list of them and every narrowing keeps the labels of that one scored
/// measurement it leaves — never a re-scored one and never a name the measurement did not hold.
#[tokio::test]
async fn a_frame_nothing_divides_is_answered_by_the_concepts_it_establishes() {
    let router = harness();
    for frame in uniform_frames() {
        let case = frame.case;
        for (narrowing, floor, cap) in narrowings() {
            let case = format!("{case}, {narrowing}");
            let labels = labels_of(
                &case,
                &detect(&router, request(bytes_image(&frame.bytes), floor, cap)).await,
            );
            let expected = frame.narrowed(
                floor.unwrap_or(DEFAULT_MIN_CONFIDENCE),
                cap.and_then(|cap| usize::try_from(cap).ok()),
            );
            assert_answer(&case, &labels, &expected);
            for pair in labels.windows(2) {
                assert!(
                    confidence(&case, &pair[0]) >= confidence(&case, &pair[1]),
                    "case {case:?}: \"the service returns the specified number of highest \
                     confidence labels\", so the answer is ordered highest first, got {labels:?}"
                );
            }
        }
    }
}

/// The consequence a client observes, and the one this suite is here for: for a frame whose
/// surface covers enough of it to clear the floor, the answer holds MORE THAN ONE label at
/// confidences that differ, so lowering `MaxLabels` shortens the list to a strict prefix of it and
/// raising `MinConfidence` drops its lower-confidence tail. Both relations are asserted against
/// the wide answer the same frame measures, so neither is a statement about one recorded value.
#[tokio::test]
async fn the_narrowing_relations_are_observable_on_a_frame_nothing_divides() {
    let router = harness();
    for frame in uniform_frames() {
        let case = frame.case;
        // Only a frame wide enough for its surface to clear the floor can show the relations; the
        // smaller rows of the table are what pins that the floor really does remove the weaker
        // reading.
        if frame.surface < 70.0 {
            let narrow = labels_of(
                case,
                &detect(
                    &router,
                    request(bytes_image(&frame.bytes), Some(70.0), None),
                )
                .await,
            );
            assert_eq!(
                names(&narrow),
                vec![MONOCHROME.to_string()],
                "case {case:?}: this frame's surface is established over {} per cent of it, which \
                 a floor of seventy removes, got {narrow:?}",
                frame.surface
            );
            continue;
        }
        let wide = labels_of(
            case,
            &detect(
                &router,
                request(bytes_image(&frame.bytes), Some(70.0), Some(10)),
            )
            .await,
        );
        assert!(
            wide.len() >= 2,
            "case {case:?}: this frame establishes the colour covering it and the unbroken \
             surface across it, so the answer holds both, got {wide:?}"
        );
        let scores: Vec<f64> = wide.iter().map(|label| confidence(case, label)).collect();
        assert!(
            scores.windows(2).all(|pair| pair[0] > pair[1]),
            "case {case:?}: the two readings are established over different shares of the frame, \
             so their confidences differ and a floor can sit between them, got {wide:?}"
        );
        // A cap keeps a strict prefix of that same list.
        for cap in 1..=wide.len() {
            let capped = labels_of(
                case,
                &detect(
                    &router,
                    request(
                        bytes_image(&frame.bytes),
                        Some(70.0),
                        Some(i64::try_from(cap).expect("the cap fits")),
                    ),
                )
                .await,
            );
            assert_eq!(
                capped,
                wide[..cap].to_vec(),
                "case {case:?}: a cap of {cap} keeps the {cap} highest-confidence labels of the \
                 wide answer, got {capped:?} of {wide:?}"
            );
        }
        // A floor between the two measurements drops the tail, and the names left are exactly the
        // labels of the wide answer that clear it.
        let between = (scores[0] + scores[scores.len() - 1]) / 2.0;
        for floor in [70.0, between, PERCENT_MAX] {
            let kept = labels_of(
                case,
                &detect(
                    &router,
                    request(bytes_image(&frame.bytes), Some(floor), Some(10)),
                )
                .await,
            );
            assert_eq!(
                kept,
                wide.iter()
                    .filter(|label| confidence(case, label) >= floor)
                    .cloned()
                    .collect::<Vec<Value>>(),
                "case {case:?}: a floor of {floor} keeps the labels of the wide answer that clear \
                 it, at the confidences already measured for them, got {kept:?} of {wide:?}"
            );
        }
        assert!(
            labels_of(
                case,
                &detect(
                    &router,
                    request(bytes_image(&frame.bytes), Some(between), Some(10)),
                )
                .await,
            )
            .len()
                < wide.len(),
            "case {case:?}: a floor between the two measurements leaves fewer labels than the \
             wide answer, got {wide:?}"
        );
    }
}

/// The same holds for the other image source the operation accepts: "you pass the input image as
/// base64-encoded image bytes or as a reference to an image in an Amazon S3 bucket", so a frame
/// PUT into this emulator's own Amazon S3 and named by `S3Object` is answered exactly as the same
/// bytes submitted inline — the ranked measurement, narrowed the way the request asked.
#[tokio::test]
async fn an_s3_sourced_frame_is_answered_and_narrowed_as_the_same_bytes_inline() {
    let router = harness_with_object_store();
    assert_eq!(
        s3(&router, &format!("/{BUCKET}"), &[]).await,
        200,
        "the bucket the frames are staged in must be created"
    );
    for frame in uniform_frames() {
        let case = frame.case;
        assert_eq!(
            s3(&router, &format!("/{BUCKET}/{}", frame.key), &frame.bytes).await,
            200,
            "case {case:?}: the frame must be staged"
        );
        let staged = json!({ "S3Object": { "Bucket": BUCKET, "Name": frame.key } });
        for (narrowing, floor, cap) in narrowings() {
            let case = format!("{case}, staged, {narrowing}");
            let from_s3 = labels_of(
                &case,
                &detect(&router, request(staged.clone(), floor, cap)).await,
            );
            let inline = labels_of(
                &case,
                &detect(&router, request(bytes_image(&frame.bytes), floor, cap)).await,
            );
            assert_eq!(
                from_s3, inline,
                "case {case:?}: a frame read from an S3 object measures what the same bytes \
                 measure inline, got {from_s3:?} against {inline:?}"
            );
            assert_answer(
                &case,
                &from_s3,
                &frame.narrowed(
                    floor.unwrap_or(DEFAULT_MIN_CONFIDENCE),
                    cap.and_then(|cap| usize::try_from(cap).ok()),
                ),
            );
        }
    }
}
