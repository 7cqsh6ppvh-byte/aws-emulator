// SPDX-License-Identifier: CC0-1.0

//! What every `Get…` of the STORED-VIDEO family reports about the MEDIA, end to end over the
//! wire (`awsJson1_1`, `POST /` with `X-Amz-Target: RekognitionService.Start…` / `.Get…`),
//! dispatched through the same [`MultiServiceRouter`] the production emulator mounts, with this
//! service and the emulator's own Amazon S3 on ONE engine — the video an analysis runs on is
//! always an object of the object store.
//!
//! THE RULE UNDER TEST: a finished stored-video analysis reports `VideoMetadata` — "information
//! about a video that Amazon Rekognition analyzed", which "is returned in every page of
//! paginated responses"
//! (`smithy_query(query="doc",shape="GetContentModerationResponse",member="VideoMetadata")`) —
//! and every member of it is a MEASUREMENT of the container the job's own `Start…` was given
//! (`smithy_query(query="shape",shape="VideoMetadata")`: `Codec`, `DurationMillis`, `Format`,
//! `FrameRate`, `FrameHeight`, `FrameWidth`, `ColorRange`). The measurement is a property of the
//! media and of nothing else, so every analysis of the family reports the SAME values for the
//! same object, whatever that analysis detects and however the request that staged the object
//! named it; a member no parse produced, and media this process cannot read at all, are left
//! ABSENT rather than filled in.
//!
//! The tables span what the rule generalises over: which analysis of the family reports it
//! (every `Start…`/`Get…` pair this service implements, including the two whose detections
//! nothing in this process measures, and the one whose member is an array), which container the
//! job runs on (several geometries, lengths and rates, each encoded here from drawn pictures),
//! how the object was named (a key whose extension disagrees with the bytes, because the
//! measurement comes from the bytes), which page of a paginated answer carries it, and how media
//! fails to be readable at all.
//!
//! The one thing the clock owes a job — its transition to the terminal status — is waited for as
//! a CONDITION: each job is polled until it reports SUCCEEDED, under a deadline generous enough
//! that a loaded host still reaches it, and nothing here asserts on elapsed time.

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The router harness with the object store mounted and the dispatch helpers come from the suites
// that already own them rather than being built again here.
use crate::face_collections::{call, Reply};
use crate::face_detection::{harness_with_object_store, s3};

/// The bucket the videos of this suite live in.
const BUCKET: &str = "rekognition-family-metadata-videos";

/// The key an object that is not a container at all is staged at, and the one a real clip cut
/// off before its movie header is staged at.
const OPAQUE_KEY: &str = "family/not-a-container.mp4";
const TRUNCATED_KEY: &str = "family/cut-off.mp4";

/// How many leading bytes of a real clip the truncated object keeps: enough to look like the
/// start of a container and far too few to be one.
const TRUNCATED_PREFIX: usize = 64;

/// The compression the fixtures are coded in, as `Codec` names it, and the container they are,
/// as `Format` names it ("possible values are MP4, MOV and AVI",
/// `smithy_query(query="shape",shape="VideoMetadata")`).
const CLIP_CODEC: &str = "h264";
const MP4_FORMAT: &str = "MP4";

/// The members `VideoMetadata` carries (`smithy_query(query="shape",shape="VideoMetadata")`).
const MEASURED_MEMBERS: &[&str] = &[
    "Codec",
    "DurationMillis",
    "Format",
    "FrameRate",
    "FrameHeight",
    "FrameWidth",
];

/// `ColorRange` is "a description of the range of luminance values in a video, either LIMITED
/// (16 to 235) or FULL (0 to 255)", so it is reported as one of the two values its enum admits
/// or not at all — never a value outside them, and never a range nothing read
/// (`smithy_query(query="shape",shape="VideoColorRange")`).
const COLOR_RANGE_MEMBER: &str = "ColorRange";
const COLOR_RANGE_VALUES: &[&str] = &["FULL", "LIMITED"];

/// How wide of the measured rate counts as the rate the clip was encoded at: the rate is a
/// quotient of the container's own sample count and span, so it is compared as a number.
const RATE_TOLERANCE: f64 = 0.01;

/// How long a job is given to reach its terminal status, and how often it is looked at while it
/// has not. The deadline is generous — far beyond the span the store owes the transition at —
/// because what is waited for is the CONDITION and not an elapsed time.
const SETTLE_DEADLINE: Duration = Duration::from_secs(120);
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// One fixture clip: the pictures it carries, their geometry, and the rate they are shown at.
#[derive(Debug, Clone, Copy)]
struct Clip {
    /// What the row is, named in every assertion of it.
    case: &'static str,
    /// Where the clip is staged in [`BUCKET`].
    key: &'static str,
    width: u32,
    height: u32,
    frames: u32,
    rate: u32,
}

impl Clip {
    /// The span the clip covers, in milliseconds: its pictures over the rate they are shown at.
    fn duration_millis(&self) -> i64 {
        i64::from(self.frames) * 1000 / i64::from(self.rate)
    }
}

/// The clips this suite measures, differing in geometry, length, rate and how the object they
/// are staged as is NAMED — the last row carries the same kind of bytes under a key whose
/// extension says something else, because `Format` is measured off the container's own brand.
fn clips() -> Vec<Clip> {
    vec![
        Clip {
            case: "a square clip",
            key: "family/square.mp4",
            width: 96,
            height: 96,
            frames: 6,
            rate: 3,
        },
        Clip {
            case: "a wide clip, shorter and slower",
            key: "family/wide.mp4",
            width: 128,
            height: 48,
            frames: 4,
            rate: 2,
        },
        Clip {
            case: "an MP4 staged under a key that says MOV",
            key: "family/named-as.mov",
            width: 48,
            height: 64,
            frames: 4,
            rate: 4,
        },
    ]
}

/// One analysis of the stored-video family, as this suite drives it: the operation that starts a
/// job, the one that reports it, the members its own start needs, and whether its
/// `VideoMetadata` member is the array `GetSegmentDetection` models.
#[derive(Debug, Clone)]
struct Analysis {
    start: &'static str,
    get: &'static str,
    extra: Value,
    metadata_is_list: bool,
}

/// Every stored-video analysis this service implements a `Start…`/`Get…` pair for: the two whose
/// detections a detector in this process measures (labels, faces) and the two whose detections
/// would be a trained model's judgement (moderation labels, segments). The rule under test is
/// about the MEDIA, so it holds for all four alike.
fn family() -> Vec<Analysis> {
    vec![
        Analysis {
            start: "StartContentModeration",
            get: "GetContentModeration",
            extra: json!({}),
            metadata_is_list: false,
        },
        Analysis {
            start: "StartLabelDetection",
            get: "GetLabelDetection",
            extra: json!({}),
            metadata_is_list: false,
        },
        Analysis {
            start: "StartFaceDetection",
            get: "GetFaceDetection",
            extra: json!({}),
            metadata_is_list: false,
        },
        Analysis {
            start: "StartSegmentDetection",
            get: "GetSegmentDetection",
            // "An array of segment types to detect in the video"
            // (`smithy_query(query="shape",shape="StartSegmentDetectionRequest")`) is required,
            // so this analysis cannot be started without one.
            extra: json!({ "SegmentTypes": ["SHOT"] }),
            metadata_is_list: true,
        },
    ]
}

/// One picture of `clip`: a flat field with a bright bar whose place follows `index`, so two
/// pictures of one clip differ and an answer measured off the wrong clip cannot pass.
fn picture(clip: &Clip, index: u32) -> Vec<u8> {
    let mut rgb = vec![40u8; (clip.width * clip.height * 3) as usize];
    let bar = (clip.width / 8).max(1);
    let column = (index * bar) % clip.width;
    for row in 0..clip.height {
        for offset in 0..bar {
            let x = (column + offset) % clip.width;
            let at = ((row * clip.width + x) * 3) as usize;
            if let Some(pixel) = rgb.get_mut(at..at + 3) {
                pixel.copy_from_slice(&[225, 225, 225]);
            }
        }
    }
    rgb
}

/// `clip` as an MP4 file — a real H.264 video, encoded with the same codec this emulator
/// decodes and framed by the workspace's one H.264/MP4 seam, so the properties the service
/// measures are the ones this fixture really encoded.
fn encoded(clip: &Clip) -> Vec<u8> {
    let mut encoder = ::openh264::encoder::Encoder::with_api_config(
        ::openh264::OpenH264API::from_source(),
        ::openh264::encoder::EncoderConfig::new()
            .rate_control_mode(::openh264::encoder::RateControlMode::Quality)
            .max_frame_rate(::openh264::encoder::FrameRate::from_hz(clip.rate as f32)),
    )
    .expect("the fixture's encoder starts");
    let mut stream = Vec::new();
    for index in 0..clip.frames {
        let rgb = picture(clip, index);
        let yuv =
            ::openh264::formats::YUVBuffer::from_rgb8_source(::openh264::formats::RgbSliceU8::new(
                &rgb,
                (clip.width as usize, clip.height as usize),
            ));
        stream.extend_from_slice(
            &encoder
                .encode(&yuv)
                .expect("the fixture's picture encodes")
                .to_vec(),
        );
    }
    let units = ::service_common::h264_mp4::annex_b_units(&stream);
    let track = ::service_common::h264_mp4::VideoTrack {
        width: u16::try_from(clip.width).expect("a short side"),
        height: u16::try_from(clip.height).expect("a short side"),
        timescale: clip.rate,
        seq_param_set: ::service_common::h264_mp4::parameter_set(
            &units,
            ::service_common::h264_mp4::SEQUENCE_PARAMETER_SET,
        )
        .expect("the fixture carries a sequence parameter set"),
        pic_param_set: ::service_common::h264_mp4::parameter_set(
            &units,
            ::service_common::h264_mp4::PICTURE_PARAMETER_SET,
        )
        .expect("the fixture carries a picture parameter set"),
    };
    let timed: Vec<::service_common::h264_mp4::TimedSample> =
        ::service_common::h264_mp4::avcc_samples(&units)
            .into_iter()
            .map(|sample| ::service_common::h264_mp4::TimedSample {
                sample,
                duration: 1,
            })
            .collect();
    ::service_common::h264_mp4::mux_avc(&track, &timed).expect("the fixture muxes")
}

/// The emulator with [`BUCKET`] created, ready for this suite to stage media in it.
async fn seeded() -> MultiServiceRouter {
    let router = harness_with_object_store();
    assert_eq!(
        s3(&router, &format!("/{BUCKET}"), &[]).await,
        200,
        "the video bucket must be created first"
    );
    router
}

/// Stage `bytes` at `key` in [`BUCKET`].
async fn stage(router: &MultiServiceRouter, case: &str, key: &str, bytes: &[u8]) {
    assert_eq!(
        s3(router, &format!("/{BUCKET}/{key}"), bytes).await,
        200,
        "case {case:?}: the media must be stored at {key}"
    );
}

/// `Video` naming the staged object `key`.
fn staged_video(key: &str) -> Value {
    json!({ "S3Object": { "Bucket": BUCKET, "Name": key } })
}

/// Start `analysis` on the object at `key`, and answer the `JobId` it minted.
async fn start_on(
    router: &MultiServiceRouter,
    case: &str,
    analysis: &Analysis,
    key: &str,
) -> String {
    let mut body = analysis.extra.clone();
    body.as_object_mut()
        .expect("the analysis's own members are an object")
        .insert("Video".to_string(), staged_video(key));
    let reply = call(router, analysis.start, body).await;
    assert_eq!(
        reply.status,
        200,
        "case {case:?}: {} must be carried out, got {} with {:?}",
        analysis.start,
        reply.status,
        reply.body
    );
    reply.string("JobId").unwrap_or_else(|| {
        panic!(
            "case {case:?}: {} answers with a JobId, got {:?}",
            analysis.start, reply.body
        )
    })
}

/// One read of `job_id` through `analysis`, with the choices `extra` makes.
async fn read(
    router: &MultiServiceRouter,
    analysis: &Analysis,
    job_id: &str,
    extra: Value,
) -> Reply {
    let mut body = extra;
    body.as_object_mut()
        .expect("the read's own members are an object")
        .insert("JobId".to_string(), json!(job_id));
    call(router, analysis.get, body).await
}

/// Read the job until it reports its terminal status, or until [`SETTLE_DEADLINE`] has passed
/// without it doing so.
async fn finished(
    router: &MultiServiceRouter,
    case: &str,
    analysis: &Analysis,
    job_id: &str,
    extra: Value,
) -> Reply {
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let reply = read(router, analysis, job_id, extra.clone()).await;
        assert_eq!(
            reply.status,
            200,
            "case {case:?}: {} must answer for a job this service started, got {} with {:?}",
            analysis.get,
            reply.status,
            reply.body
        );
        if reply.string("JobStatus").as_deref() == Some("SUCCEEDED") {
            return reply;
        }
        assert_eq!(
            reply.string("JobStatus").as_deref(),
            Some("IN_PROGRESS"),
            "case {case:?}: {} reports a job running until it is finished, got {:?}",
            analysis.get,
            reply.body
        );
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the job {} started must reach SUCCEEDED, last answer {:?}",
            analysis.start,
            reply.body
        );
        // The poll waits for the CONDITION; the interval is only how often it looks again, which
        // is a sleep inside a poll loop and not a wait for an elapsed time.
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The `VideoMetadata` of one answer, as the analysis models the member: the object itself, or
/// the single element of the array `GetSegmentDetection` models ("currently, Amazon Rekognition
/// Video returns a single object in the VideoMetadata array",
/// `smithy_query(query="doc",shape="GetSegmentDetectionResponse",member="VideoMetadata")`).
fn reported_metadata(case: &str, analysis: &Analysis, reply: &Reply) -> Option<Value> {
    let member = reply.field("VideoMetadata")?;
    if !analysis.metadata_is_list {
        return Some(member.clone());
    }
    let array = member.as_array().unwrap_or_else(|| {
        panic!(
            "case {case:?}: {} models VideoMetadata as an array, got {member:?}",
            analysis.get
        )
    });
    assert_eq!(
        array.len(),
        1,
        "case {case:?}: {} reports one measured video stream, got {array:?}",
        analysis.get
    );
    array.first().cloned()
}

/// Every member of `metadata`, checked against the clip the fixture really encoded.
fn assert_measured(case: &str, analysis: &Analysis, clip: &Clip, metadata: &Value) {
    let what = format!("{case:?} through {}", analysis.get);
    for member in MEASURED_MEMBERS {
        assert!(
            metadata.get(member).is_some_and(|value| !value.is_null()),
            "case {what}: a measured answer carries {member}, got {metadata:?}"
        );
    }
    let color_range = metadata.get(COLOR_RANGE_MEMBER);
    assert!(
        color_range.is_none_or(|value| {
            value.is_null()
                || value
                    .as_str()
                    .is_some_and(|value| COLOR_RANGE_VALUES.contains(&value))
        }),
        "case {what}: {COLOR_RANGE_MEMBER} is one of {COLOR_RANGE_VALUES:?} where it was read \
         and absent where it was not, got {metadata:?}"
    );
    assert_eq!(
        metadata.get("Codec").and_then(Value::as_str),
        Some(CLIP_CODEC),
        "case {what}: the codec the clip's track declares, got {metadata:?}"
    );
    assert_eq!(
        metadata.get("Format").and_then(Value::as_str),
        Some(MP4_FORMAT),
        "case {what}: the container the clip's own brand declares, got {metadata:?}"
    );
    assert_eq!(
        metadata.get("FrameWidth").and_then(Value::as_i64),
        Some(i64::from(clip.width)),
        "case {what}: the width the clip's track declares, got {metadata:?}"
    );
    assert_eq!(
        metadata.get("FrameHeight").and_then(Value::as_i64),
        Some(i64::from(clip.height)),
        "case {what}: the height the clip's track declares, got {metadata:?}"
    );
    assert_eq!(
        metadata.get("DurationMillis").and_then(Value::as_i64),
        Some(clip.duration_millis()),
        "case {what}: the span the clip covers, got {metadata:?}"
    );
    let rate = metadata
        .get("FrameRate")
        .and_then(Value::as_f64)
        .unwrap_or_default();
    assert!(
        (rate - f64::from(clip.rate)).abs() < RATE_TOLERANCE,
        "case {what}: the rate the clip shows its pictures at, expected {}, got {rate}",
        clip.rate
    );
}

/// RULE: every `Get…` of the family reports, for a finished job, the properties MEASURED off the
/// container its own `Start…` was given — and the same object measures the same whichever
/// analysis read it and whatever the key it was staged under says.
#[tokio::test]
async fn every_analysis_of_the_family_reports_what_was_measured_off_the_media() {
    let router = seeded().await;
    for clip in clips() {
        stage(&router, clip.case, clip.key, &encoded(&clip)).await;

        // Every analysis of the family is started on the one staged object, so what each of them
        // reports is a measurement of the same media.
        let mut started: Vec<(Analysis, String)> = Vec::new();
        for analysis in family() {
            let job_id = start_on(&router, clip.case, &analysis, clip.key).await;
            started.push((analysis, job_id));
        }

        let mut agreed: Vec<(&'static str, Value)> = Vec::new();
        for (analysis, job_id) in &started {
            let reply = finished(&router, clip.case, analysis, job_id, json!({})).await;
            let metadata = reported_metadata(clip.case, analysis, &reply).unwrap_or_else(|| {
                panic!(
                    "case {:?}: {} reports VideoMetadata for a finished job, got {:?}",
                    clip.case, analysis.get, reply.body
                )
            });
            assert_measured(clip.case, analysis, &clip, &metadata);
            agreed.push((analysis.get, metadata));
        }

        // One object, one measurement: the family agrees member for member.
        let Some((first_operation, first)) = agreed.first() else {
            panic!("case {:?}: the family under test is not empty", clip.case);
        };
        for (operation, metadata) in &agreed {
            assert_eq!(
                metadata, first,
                "case {:?}: {operation} must report the same measurement as {first_operation}, \
                 got {metadata:?} and {first:?}",
                clip.case
            );
        }
    }
}

/// RULE: a member no parse produced stays absent — media this process cannot read measured
/// nothing, so no `Get…` of the family reports a property of a video nothing read, however the
/// media fails to be a container.
#[tokio::test]
async fn media_nothing_could_read_reports_no_measurement_through_any_analysis() {
    let router = seeded().await;
    let clip = clips()[0];
    let encoded_clip = encoded(&clip);
    // (case, key, the bytes staged there): rows differing along HOW the media fails to be a
    // container this process reads — bytes that are not one at all, and a real clip cut off
    // before its movie header.
    let unreadable: Vec<(&str, &str, Vec<u8>)> = vec![
        (
            "bytes that are not a container",
            OPAQUE_KEY,
            b"not a container at all".to_vec(),
        ),
        (
            "a real clip cut off before its header",
            TRUNCATED_KEY,
            encoded_clip
                .iter()
                .take(TRUNCATED_PREFIX)
                .copied()
                .collect(),
        ),
    ];

    for (case, key, bytes) in &unreadable {
        stage(&router, case, key, bytes).await;
        let mut started: Vec<(Analysis, String)> = Vec::new();
        for analysis in family() {
            let job_id = start_on(&router, case, &analysis, key).await;
            started.push((analysis, job_id));
        }
        for (analysis, job_id) in &started {
            let reply = finished(&router, case, analysis, job_id, json!({})).await;
            assert!(
                reply.field("VideoMetadata").is_none(),
                "case {case:?}: {} measured nothing of this media, so VideoMetadata stays \
                 absent, got {:?}",
                analysis.get,
                reply.body
            );
        }
    }
}

/// RULE: `VideoMetadata` "is returned in every page of paginated responses", so a caller that
/// walks a finished analysis one result at a time is told the same measurement on every page it
/// is served.
#[tokio::test]
async fn every_page_of_a_paginated_answer_carries_the_same_measurement() {
    let router = seeded().await;
    let clip = clips()[0];
    stage(&router, clip.case, clip.key, &encoded(&clip)).await;

    // The analysis with a detector in this process, so its results are many enough for a page to
    // be cut from them.
    let analysis = family()
        .into_iter()
        .find(|analysis| analysis.get == "GetLabelDetection")
        .expect("the family includes the label analysis");
    let job_id = start_on(&router, clip.case, &analysis, clip.key).await;
    let whole = finished(&router, clip.case, &analysis, &job_id, json!({})).await;
    let measured = reported_metadata(clip.case, &analysis, &whole)
        .unwrap_or_else(|| panic!("case {:?}: the whole answer is measured, got {:?}", clip.case, whole.body));
    let results = whole.list("Labels").len();
    assert!(
        results > 0,
        "case {:?}: the clip's own frames carry labels to page through, got {:?}",
        clip.case,
        whole.body
    );

    // One result per page, following the cursor the service mints, until it mints none.
    let mut pages = 0usize;
    let mut next_token: Option<String> = None;
    loop {
        let body = match &next_token {
            Some(token) => json!({ "MaxResults": 1, "NextToken": token }),
            None => json!({ "MaxResults": 1 }),
        };
        let page = read(&router, &analysis, &job_id, body).await;
        assert_eq!(
            page.status,
            200,
            "case {:?}: every page must be served, got {} with {:?}",
            clip.case,
            page.status,
            page.body
        );
        pages += 1;
        assert_eq!(
            reported_metadata(clip.case, &analysis, &page).as_ref(),
            Some(&measured),
            "case {:?}: page {pages} must carry the same measurement, got {:?}",
            clip.case,
            page.body
        );
        assert_eq!(
            page.list("Labels").len(),
            1,
            "case {:?}: page {pages} is cut to the size the read asked for, got {:?}",
            clip.case,
            page.body
        );
        next_token = page.string("NextToken");
        if next_token.is_none() {
            break;
        }
        assert!(
            pages <= results,
            "case {:?}: paging must end once every one of the {results} results was served",
            clip.case
        );
    }
    assert_eq!(
        pages, results,
        "case {:?}: one page per result, got {pages} for {results} results",
        clip.case
    );
}
