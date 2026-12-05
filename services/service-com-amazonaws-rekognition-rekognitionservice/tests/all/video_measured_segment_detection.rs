// SPDX-License-Identifier: CC0-1.0

//! What a stored-video SEGMENT analysis measures, end to end over the wire (`awsJson1_1`,
//! `POST /` with `X-Amz-Target: RekognitionService.StartSegmentDetection` /
//! `.GetSegmentDetection`), dispatched through the same [`MultiServiceRouter`] the production
//! emulator mounts, with this service and the emulator's own Amazon S3 on ONE engine — the
//! video a job runs on is always an object of the object store.
//!
//! THE RULE UNDER TEST: a finished stored-video analysis reports the detections its own start
//! MEASURED off the media's pictures. `GetSegmentDetection` reports "an array of segments
//! detected in a video … sorted by the segment types (TECHNICAL_CUE or SHOT) specified in the
//! SegmentTypes input parameter of StartSegmentDetection. Within each segment type the array is
//! sorted by timestamp values", so:
//!
//! * a SHOT is one continuous take: the runs of the clip's own frames that go on looking the
//!   same are its shots, the media's start and end bound the first and the last of them, and
//!   each carries the position it was detected at and a confidence inside the modelled 50..100;
//! * the TECHNICAL_CUE a measurement of the pixels can tell is a BLACK stretch, which the API
//!   defines in pixels — "max_black_pixel_value = minimum_luminance + MaxPixelThreshold *
//!   luminance_range" and at least `MinCoveragePercentage` of a frame's pixels below it
//!   (`smithy_query(query="shape",shape="BlackFrame")`) — reported as `BlackFrames`, with the
//!   stretches beside it reported as `Content`;
//! * every other member of a reported segment follows from those two moments and the rate and
//!   duration the container declares: `DurationMillis` is the end less the start, the frame
//!   numbers are those moments on a frame index starting at 0, and the SMPTE timecodes are
//!   "HH:MM:SS:fr";
//! * "Amazon Rekognition Video doesn't return any segments with a confidence level lower than
//!   this specified value", per kind, and each selected kind reports the version of the detector
//!   that measured it.
//!
//! Media this process cannot decode measured nothing, so such a job reports an empty array and
//! leaves the version and the media's own properties absent rather than inventing either.
//!
//! The tables span what the rule generalises over: how many takes the clip holds and how they
//! are lit (one continuous take, a cut a second, a black opening, black between two takes),
//! which kinds the request names and in which order, the black levels and the confidence floors
//! the start narrows by (each at the bounds the model admits), and how many segments a page is
//! cut from. Each fixture clip is ENCODED here from drawn pictures, so every assertion compares
//! the service's answer against the clip the test built rather than against a recorded answer.
//!
//! The one thing the clock owes a job — its transition to the terminal status — is waited for as
//! a CONDITION: the job is polled until it reports SUCCEEDED, under a deadline generous enough
//! that a loaded host still reaches it, and nothing here asserts on elapsed time.

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_rekognition_rekognitionservice::state::video_segments;
use smithy_server_runtime::MultiServiceRouter;

// The router harness with the object store mounted, the dispatch helpers and the reduced reply
// come from the suites that already own them rather than being built again here.
use crate::face_collections::{call, Reply};
use crate::face_detection::{harness_with_object_store, s3};

/// The bucket the clips of this suite live in.
const BUCKET: &str = "rekognition-segment-measured-videos";

/// The key the object that is not a container at all is staged at.
const OPAQUE_KEY: &str = "segments/not-a-video.mp4";

/// The fixture clips' own geometry and rate, and how many coded pictures one SECOND of a clip
/// holds. A second is the span the measurement samples a frame at, so one second of a clip is
/// one measured frame.
const CLIP_WIDTH: u32 = 96;
const CLIP_HEIGHT: u32 = 96;
const CLIP_RATE: u32 = 5;
const SCENE_FRAMES: u32 = CLIP_RATE;

/// The grey levels the seconds of a clip are painted in: one that is black under the documented
/// black level, and three that are not, each far enough from the others that a change from one
/// to another is a different picture rather than the drift within one take.
const BLACK_LEVEL: u8 = 24;
const DIM_LEVEL: u8 = 72;
const MID_LEVEL: u8 = 136;
const BRIGHT_LEVEL: u8 = 216;

/// The largest luminance a pixel carries and is still black for a start that names no
/// `MaxPixelThreshold`: "the default value of MaxPixelThreshold is 0.2, which maps to a
/// max_black_pixel_value of 51 for a full range video"
/// (`smithy_query(query="doc",shape="BlackFrame",member="MaxPixelThreshold")`).
const DEFAULT_BLACK_PIXEL_VALUE: u8 = 51;

/// The two kinds of segment the model admits: "valid values are TECHNICAL_CUE and SHOT"
/// (`smithy_query(query="shape",shape="SegmentType")`).
const SHOT: &str = "SHOT";
const TECHNICAL_CUE: &str = "TECHNICAL_CUE";

/// The two `TechnicalCueType` values a measurement of the pixels can tell apart
/// (`smithy_query(query="shape",shape="TechnicalCueType")`).
const BLACK_FRAMES_CUE: &str = "BlackFrames";
const CONTENT_CUE: &str = "Content";

/// The bounds `SegmentConfidence` admits: "range 50..100"
/// (`smithy_query(query="shape",shape="SegmentConfidence")`).
const CONFIDENCE_MIN: f64 = 50.0;
const CONFIDENCE_MAX: f64 = 100.0;

/// How long a job is given to reach its terminal status, and how often it is looked at while it
/// has not. The deadline is generous — far beyond the span the store owes the transition at —
/// because what is waited for is the CONDITION and not an elapsed time.
const SETTLE_DEADLINE: Duration = Duration::from_secs(120);
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// One fixture clip: the tones its seconds are painted in, in order, and the key it is staged
/// at.
#[derive(Debug, Clone, Copy)]
struct Clip {
    case: &'static str,
    key: &'static str,
    scenes: &'static [u8],
}

impl Clip {
    /// How long the clip runs: one second per scene.
    fn duration_millis(&self) -> i64 {
        i64::try_from(self.scenes.len()).expect("a short clip") * 1_000
    }
}

/// The clips this suite stages: one continuous take, a cut a second, a black second before the
/// picture, and a black stretch between two takes.
const ONE_TAKE: Clip = Clip {
    case: "two seconds of one continuous take",
    key: "segments/one-take.mp4",
    scenes: &[MID_LEVEL, MID_LEVEL],
};
const THREE_TAKES: Clip = Clip {
    case: "three takes, one cut a second",
    key: "segments/three-takes.mp4",
    scenes: &[MID_LEVEL, BRIGHT_LEVEL, DIM_LEVEL],
};
const BLACK_OPENING: Clip = Clip {
    case: "a black second before the picture",
    key: "segments/black-opening.mp4",
    scenes: &[BLACK_LEVEL, BRIGHT_LEVEL],
};
const BLACK_BETWEEN_TAKES: Clip = Clip {
    case: "two black seconds between two takes",
    key: "segments/black-between-takes.mp4",
    scenes: &[BRIGHT_LEVEL, BLACK_LEVEL, BLACK_LEVEL, DIM_LEVEL],
};
const CLIPS: &[Clip] = &[ONE_TAKE, THREE_TAKES, BLACK_OPENING, BLACK_BETWEEN_TAKES];

// ---------------------------------------------------------------------------
// The fixture media
// ---------------------------------------------------------------------------

/// One picture of a scene painted in `level`: a flat field, with a small bright marker whose
/// place follows `index` for a scene that is not black — so two frames of one take are not the
/// same bytes, and a boundary between them would have to be measured rather than assumed. A
/// black scene carries no marker: a black frame is black.
fn fixture_picture(level: u8, index: u32) -> Vec<u8> {
    let mut rgb = vec![level; (CLIP_WIDTH * CLIP_HEIGHT * 3) as usize];
    if level <= DEFAULT_BLACK_PIXEL_VALUE {
        return rgb;
    }
    let column = (index * 8) % (CLIP_WIDTH - 8);
    for row in 0..8u32 {
        for offset in 0..8u32 {
            let at = ((row * CLIP_WIDTH + column + offset) * 3) as usize;
            if let Some(pixel) = rgb.get_mut(at..at + 3) {
                pixel.copy_from_slice(&[240, 240, 240]);
            }
        }
    }
    rgb
}

/// The fixture clip of `scenes`: [`SCENE_FRAMES`] coded pictures per scene, of [`CLIP_WIDTH`] by
/// [`CLIP_HEIGHT`], shown [`CLIP_RATE`] times a second, in an MP4 file — a real H.264 video,
/// encoded with the same codec this emulator decodes and framed by the workspace's one
/// H.264/MP4 seam.
fn fixture_clip(scenes: &[u8]) -> Vec<u8> {
    let mut encoder = ::openh264::encoder::Encoder::with_api_config(
        ::openh264::OpenH264API::from_source(),
        ::openh264::encoder::EncoderConfig::new()
            .rate_control_mode(::openh264::encoder::RateControlMode::Quality)
            .max_frame_rate(::openh264::encoder::FrameRate::from_hz(CLIP_RATE as f32)),
    )
    .expect("the fixture's encoder starts");
    let mut stream = Vec::new();
    for (scene, level) in scenes.iter().enumerate() {
        let scene = u32::try_from(scene).expect("a short clip");
        for index in 0..SCENE_FRAMES {
            let rgb = fixture_picture(*level, scene * SCENE_FRAMES + index);
            let yuv =
                ::openh264::formats::YUVBuffer::from_rgb8_source(::openh264::formats::RgbSliceU8::new(
                    &rgb,
                    (CLIP_WIDTH as usize, CLIP_HEIGHT as usize),
                ));
            stream.extend_from_slice(
                &encoder
                    .encode(&yuv)
                    .expect("the fixture's picture encodes")
                    .to_vec(),
            );
        }
    }
    let units = ::service_common::h264_mp4::annex_b_units(&stream);
    let track = ::service_common::h264_mp4::VideoTrack {
        width: u16::try_from(CLIP_WIDTH).expect("a short side"),
        height: u16::try_from(CLIP_HEIGHT).expect("a short side"),
        timescale: CLIP_RATE,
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

/// The emulator with every clip of [`CLIPS`] and the opaque object staged in [`BUCKET`].
async fn seeded() -> MultiServiceRouter {
    let router = harness_with_object_store();
    assert_eq!(
        s3(&router, &format!("/{BUCKET}"), &[]).await,
        200,
        "the video bucket must be created first"
    );
    for clip in CLIPS {
        assert_eq!(
            s3(&router, &format!("/{BUCKET}/{}", clip.key), &fixture_clip(clip.scenes)).await,
            200,
            "case {:?}: the fixture clip must be stored",
            clip.case
        );
    }
    assert_eq!(
        s3(
            &router,
            &format!("/{BUCKET}/{OPAQUE_KEY}"),
            b"not a container at all"
        )
        .await,
        200,
        "the opaque object must be stored"
    );
    router
}

// ---------------------------------------------------------------------------
// What the rule says a clip's segments are
// ---------------------------------------------------------------------------

/// Whether a scene painted in `level` is a BLACK scene under the black level `black_pixel_value`:
/// every pixel of such a scene is at or below it, so the whole frame is black.
fn is_black_scene(level: u8, black_pixel_value: u8) -> bool {
    level <= black_pixel_value
}

/// The runs of consecutive seconds of `scenes` that `same` holds across, as (first, last) scene
/// indexes, both ends inside the run.
fn runs(scenes: &[u8], same: impl Fn(u8, u8) -> bool) -> Vec<(usize, usize)> {
    let mut runs: Vec<(usize, usize)> = Vec::new();
    for (index, level) in scenes.iter().enumerate() {
        match runs.last_mut() {
            Some(last) if same(scenes[last.1], *level) => last.1 = index,
            _ => runs.push((index, index)),
        }
    }
    runs
}

/// One segment the rule says a clip reports: its kind, the moments it lies between, and the kind
/// of body it carries.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Expected {
    segment_type: &'static str,
    start: i64,
    end: i64,
    /// `ShotSegment.Index` — the position the shot was detected at — for a shot.
    index: Option<i64>,
    /// `TechnicalCueSegment.Type` for a technical cue.
    cue_type: Option<&'static str>,
}

/// The shots the rule says `clip` reports: one per run of seconds that look the same, indexed in
/// the order of the clip's own timeline, the last one running to the end of the media.
fn expected_shots(clip: &Clip) -> Vec<Expected> {
    runs(clip.scenes, |one, other| one == other)
        .into_iter()
        .enumerate()
        .map(|(index, (first, last))| Expected {
            segment_type: SHOT,
            start: scene_starts_at(first),
            end: scene_starts_at(last + 1).min(clip.duration_millis()),
            index: Some(i64::try_from(index).expect("a short clip")),
            cue_type: None,
        })
        .collect()
}

/// The technical cues the rule says `clip` reports under the black level `black_pixel_value`: one
/// per run of seconds that are black and one per run that is not.
fn expected_cues(clip: &Clip, black_pixel_value: u8) -> Vec<Expected> {
    runs(clip.scenes, move |one, other| {
        is_black_scene(one, black_pixel_value) == is_black_scene(other, black_pixel_value)
    })
    .into_iter()
    .map(|(first, last)| Expected {
        segment_type: TECHNICAL_CUE,
        start: scene_starts_at(first),
        end: scene_starts_at(last + 1).min(clip.duration_millis()),
        index: None,
        cue_type: Some(if is_black_scene(clip.scenes[first], black_pixel_value) {
            BLACK_FRAMES_CUE
        } else {
            CONTENT_CUE
        }),
    })
    .collect()
}

/// When the scene at `index` starts, in the clip's own timeline.
fn scene_starts_at(index: usize) -> i64 {
    i64::try_from(index).expect("a short clip") * 1_000
}

/// The segments the rule says `clip` reports for a start that named `segment_types`: the kinds in
/// the order that start named them, each kind's own segments in the order of the clip's timeline.
fn expected_segments(clip: &Clip, segment_types: &[&str]) -> Vec<Expected> {
    segment_types
        .iter()
        .flat_map(|segment_type| match *segment_type {
            SHOT => expected_shots(clip),
            _ => expected_cues(clip, DEFAULT_BLACK_PIXEL_VALUE),
        })
        .collect()
}

/// `millis` of the media as the SMPTE timecode the model states a segment reports it in: "the
/// frame-accurate SMPTE timecode, from the start of a video … in HH:MM:SS:fr format"
/// (`smithy_query(query="shape",shape="SegmentDetection")`), the frame part counting the frames
/// of the second the moment falls in. The fixtures show a whole number of frames a second, which
/// is not a drop frame-rate, so the frame part is separated by a colon.
fn smpte(millis: i64) -> String {
    let seconds = millis / 1_000;
    let frame = (millis % 1_000) * i64::from(CLIP_RATE) / 1_000;
    format!(
        "{:02}:{:02}:{:02}:{:02}",
        seconds / 3_600,
        (seconds / 60) % 60,
        seconds % 60,
        frame
    )
}

// ---------------------------------------------------------------------------
// Driving the service
// ---------------------------------------------------------------------------

/// `Video` naming the staged object `key`.
fn staged_video(key: &str) -> Value {
    json!({ "S3Object": { "Bucket": BUCKET, "Name": key } })
}

/// Start a segment analysis of `key` for `segment_types`, with the members `extra` adds, and
/// answer its `JobId`.
async fn start_segments(
    router: &MultiServiceRouter,
    case: &str,
    key: &str,
    segment_types: &[&str],
    extra: Value,
) -> String {
    let mut body = extra;
    let members = body.as_object_mut().expect("the extra members are an object");
    members.insert("Video".to_string(), staged_video(key));
    members.insert("SegmentTypes".to_string(), json!(segment_types));
    let reply = call(router, "StartSegmentDetection", body).await;
    assert_eq!(
        reply.status, 200,
        "case {case:?}: the start must be carried out, got {} with {:?}",
        reply.status, reply.body
    );
    reply.string("JobId").unwrap_or_else(|| {
        panic!("case {case:?}: a start answers with a JobId, got {:?}", reply.body)
    })
}

/// Read `job_id` until it reports its terminal status, or until [`SETTLE_DEADLINE`] has passed
/// without it doing so.
async fn finished(router: &MultiServiceRouter, case: &str, job_id: &str, extra: Value) -> Reply {
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let mut body = extra.clone();
        body.as_object_mut()
            .expect("the extra members are an object")
            .insert("JobId".to_string(), json!(job_id));
        let reply = call(router, "GetSegmentDetection", body).await;
        assert_eq!(
            reply.status, 200,
            "case {case:?}: reading a job the service started must answer, got {} with {:?}",
            reply.status, reply.body
        );
        if reply.string("JobStatus").as_deref() == Some("SUCCEEDED") {
            return reply;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the job must reach SUCCEEDED, last answer {:?}",
            reply.body
        );
        ::tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Every member of one reported segment, against what the rule says it is.
fn assert_segment(case: &str, actual: &Value, expected: &Expected) {
    assert_eq!(
        actual.get("Type").and_then(Value::as_str),
        Some(expected.segment_type),
        "case {case:?}: expected a {} segment, got {actual:?}",
        expected.segment_type
    );
    assert_eq!(
        actual.get("StartTimestampMillis").and_then(Value::as_i64),
        Some(expected.start),
        "case {case:?}: expected the segment to start at {}, got {actual:?}",
        expected.start
    );
    assert_eq!(
        actual.get("EndTimestampMillis").and_then(Value::as_i64),
        Some(expected.end),
        "case {case:?}: expected the segment to end at {}, got {actual:?}",
        expected.end
    );
    // "The duration of the detected segment in milliseconds", which is what the two moments it
    // lies between make it.
    assert_eq!(
        actual.get("DurationMillis").and_then(Value::as_i64),
        Some(expected.end - expected.start),
        "case {case:?}: expected the duration to be the end less the start, got {actual:?}"
    );

    // "The frame number of the start of a video segment, using a frame index that starts with
    // 0", counted at the rate the clip's own track declares, and the duration in frames counting
    // both the frame it starts on and the one it ends on.
    let rate = i64::from(CLIP_RATE);
    let first_frame = expected.start * rate / 1_000;
    let last_frame = (expected.end * rate / 1_000 - 1).max(first_frame);
    assert_eq!(
        actual.get("StartFrameNumber").and_then(Value::as_i64),
        Some(first_frame),
        "case {case:?}: expected the segment to start on frame {first_frame}, got {actual:?}"
    );
    assert_eq!(
        actual.get("EndFrameNumber").and_then(Value::as_i64),
        Some(last_frame),
        "case {case:?}: expected the segment to end on frame {last_frame}, got {actual:?}"
    );
    assert_eq!(
        actual.get("DurationFrames").and_then(Value::as_i64),
        Some(last_frame - first_frame + 1),
        "case {case:?}: expected the span counted in frames, got {actual:?}"
    );

    for (member, millis) in [
        ("StartTimecodeSMPTE", expected.start),
        ("EndTimecodeSMPTE", expected.end),
        ("DurationSMPTE", expected.end - expected.start),
    ] {
        assert_eq!(
            actual.get(member).and_then(Value::as_str),
            Some(smpte(millis).as_str()),
            "case {case:?}: expected {member} of {millis} ms, got {actual:?}"
        );
    }

    let body = match expected.segment_type {
        SHOT => {
            assert!(
                actual.get("TechnicalCueSegment").is_none(),
                "case {case:?}: a shot carries no technical cue, got {actual:?}"
            );
            let shot = actual
                .get("ShotSegment")
                .unwrap_or_else(|| panic!("case {case:?}: a shot carries a ShotSegment, got {actual:?}"));
            assert_eq!(
                shot.get("Index").and_then(Value::as_i64),
                expected.index,
                "case {case:?}: expected the shot's own position, got {shot:?}"
            );
            shot
        }
        _ => {
            assert!(
                actual.get("ShotSegment").is_none(),
                "case {case:?}: a technical cue carries no shot, got {actual:?}"
            );
            let cue = actual.get("TechnicalCueSegment").unwrap_or_else(|| {
                panic!("case {case:?}: a cue carries a TechnicalCueSegment, got {actual:?}")
            });
            assert_eq!(
                cue.get("Type").and_then(Value::as_str),
                expected.cue_type,
                "case {case:?}: expected the cue the clip's own pixels are, got {cue:?}"
            );
            cue
        }
    };
    let confidence = body.get("Confidence").and_then(Value::as_f64);
    assert!(
        confidence.is_some_and(|confidence| {
            (CONFIDENCE_MIN..=CONFIDENCE_MAX).contains(&confidence)
        }),
        "case {case:?}: expected a confidence inside {CONFIDENCE_MIN}..{CONFIDENCE_MAX}, got \
         {body:?}"
    );
}

/// The `Segments` of an answer, with the members the whole answer must carry already checked.
fn segments_of(case: &str, reply: &Reply, segment_types: &[&str]) -> Vec<Value> {
    // Each selected kind reports the version of the detector that measured its segments.
    let selected: Vec<Value> = segment_types
        .iter()
        .map(|segment_type| {
            json!({ "Type": segment_type, "ModelVersion": video_segments::SEGMENT_MODEL_VERSION })
        })
        .collect();
    assert_eq!(
        reply.field("SelectedSegmentTypes"),
        Some(&Value::Array(selected)),
        "case {case:?}: expected the kinds the start asked for, each with the detector's own \
         version, got {:?}",
        reply.field("SelectedSegmentTypes")
    );
    assert!(
        reply.field("Segments").is_some(),
        "case {case:?}: a finished analysis reports its segments, got {:?}",
        reply.body
    );
    reply.list("Segments")
}

// ---------------------------------------------------------------------------
// The tests
// ---------------------------------------------------------------------------

/// A finished analysis reports the segments its own start measured off the clip: the runs of
/// frames that go on looking the same as its shots, the black stretches and the stretches beside
/// them as its technical cues, for the kinds the start named and in that order.
#[tokio::test]
async fn the_segments_of_a_clip_are_the_runs_of_its_own_measured_frames() {
    let router = seeded().await;
    let requested: &[&[&str]] = &[
        &[SHOT],
        &[TECHNICAL_CUE],
        &[SHOT, TECHNICAL_CUE],
        &[TECHNICAL_CUE, SHOT],
    ];

    // Every job is started first and polled afterwards: the jobs run beside each other, so the
    // suite waits for the one condition once rather than once per row.
    let mut started = Vec::new();
    for clip in CLIPS {
        for segment_types in requested {
            let case = format!("{}, asked for {segment_types:?}", clip.case);
            let job_id =
                start_segments(&router, &case, clip.key, segment_types, json!({})).await;
            started.push((case, *clip, *segment_types, job_id));
        }
    }

    for (case, clip, segment_types, job_id) in &started {
        let reply = finished(&router, case, job_id, json!({})).await;
        let segments = segments_of(case, &reply, segment_types);
        let expected = expected_segments(clip, segment_types);
        assert_eq!(
            segments.len(),
            expected.len(),
            "case {case:?}: expected {} segments ({expected:?}), got {segments:?}",
            expected.len()
        );
        for (actual, expected) in segments.iter().zip(&expected) {
            assert_segment(case, actual, expected);
        }

        // The clip's own measured span bounds its segments: the first of each kind starts at the
        // beginning of the media and the last ends no later than the duration the container
        // declares.
        let duration = reply
            .list("VideoMetadata")
            .first()
            .and_then(|metadata| metadata.get("DurationMillis").and_then(Value::as_i64));
        assert_eq!(
            duration,
            Some(clip.duration_millis()),
            "case {case:?}: expected the span the clip covers, got {:?}",
            reply.field("VideoMetadata")
        );
        for segment_type in *segment_types {
            let of_kind: Vec<&Value> = segments
                .iter()
                .filter(|segment| segment.get("Type").and_then(Value::as_str) == Some(*segment_type))
                .collect();
            assert_eq!(
                of_kind
                    .first()
                    .and_then(|first| first.get("StartTimestampMillis"))
                    .and_then(Value::as_i64),
                Some(0),
                "case {case:?}: the first {segment_type} starts at the beginning of the media, \
                 got {of_kind:?}"
            );
            assert_eq!(
                of_kind
                    .last()
                    .and_then(|last| last.get("EndTimestampMillis"))
                    .and_then(Value::as_i64),
                duration,
                "case {case:?}: the last {segment_type} ends at the end of the media, got \
                 {of_kind:?}"
            );
        }
    }

    // A clip that never cuts is ONE shot covering it, measured at the top of the modelled range:
    // the media's own start and end are the only boundaries it lies between.
    let case = "the one take's own confidence";
    let job_id = start_segments(&router, case, ONE_TAKE.key, &[SHOT], json!({})).await;
    let reply = finished(&router, case, &job_id, json!({})).await;
    let segments = reply.list("Segments");
    assert_eq!(
        segments
            .first()
            .and_then(|shot| shot.get("ShotSegment"))
            .and_then(|shot| shot.get("Confidence"))
            .and_then(Value::as_f64),
        Some(CONFIDENCE_MAX),
        "case {case:?}: a take bounded by the media's own ends is measured at \
         {CONFIDENCE_MAX}, got {segments:?}"
    );
}

/// The filters the start states narrow what its segments are and which of them are reported: the
/// black level a pixel is black below, how much of a frame has to be black for the frame to be
/// one, and the confidence floor per kind.
#[tokio::test]
async fn the_filters_the_start_states_narrow_the_segments_it_reports() {
    let router = seeded().await;

    /// One row: the clip, the kinds asked for, the `Filters` the start carries, and the
    /// segments the rule says the answer then holds.
    struct FilterCase {
        case: &'static str,
        clip: Clip,
        segment_types: &'static [&'static str],
        filters: Value,
        expected: Vec<Expected>,
    }

    let cases = vec![
        FilterCase {
            case: "every pixel is black below the top of the threshold range",
            clip: BLACK_OPENING,
            segment_types: &[TECHNICAL_CUE],
            filters: json!({ "TechnicalCueFilter": { "BlackFrame": { "MaxPixelThreshold": 1.0 } } }),
            // A frame whose every pixel is black is a black frame, so the whole clip is one
            // black stretch.
            expected: expected_cues(&BLACK_OPENING, u8::MAX),
        },
        FilterCase {
            case: "no pixel is black below the bottom of the threshold range",
            clip: BLACK_OPENING,
            segment_types: &[TECHNICAL_CUE],
            filters: json!({ "TechnicalCueFilter": { "BlackFrame": { "MaxPixelThreshold": 0.0 } } }),
            // Nothing is black below pure black, so the clip holds no black frame at all.
            expected: expected_cues(&BLACK_OPENING, 0),
        },
        FilterCase {
            case: "a frame needs none of its pixels black to be a black frame",
            clip: BLACK_BETWEEN_TAKES,
            segment_types: &[TECHNICAL_CUE],
            filters: json!({
                "TechnicalCueFilter": { "BlackFrame": { "MinCoveragePercentage": 0.0 } },
            }),
            // Every frame covers the coverage asked for, so the clip is one black stretch.
            expected: vec![Expected {
                segment_type: TECHNICAL_CUE,
                start: 0,
                end: BLACK_BETWEEN_TAKES.duration_millis(),
                index: None,
                cue_type: Some(BLACK_FRAMES_CUE),
            }],
        },
        FilterCase {
            case: "every pixel of a frame needs to be black for it to be a black frame",
            clip: BLACK_OPENING,
            segment_types: &[TECHNICAL_CUE],
            filters: json!({
                "TechnicalCueFilter": { "BlackFrame": { "MinCoveragePercentage": 100.0 } },
            }),
            // The black second is black through and through, so asking for all of it changes
            // nothing.
            expected: expected_cues(&BLACK_OPENING, DEFAULT_BLACK_PIXEL_VALUE),
        },
        FilterCase {
            case: "the shot floor at the bottom of the confidence range reports every take",
            clip: THREE_TAKES,
            segment_types: &[SHOT],
            filters: json!({ "ShotFilter": { "MinSegmentConfidence": CONFIDENCE_MIN } }),
            expected: expected_shots(&THREE_TAKES),
        },
        FilterCase {
            case: "the shot floor at the top of the confidence range reports the one take",
            clip: ONE_TAKE,
            segment_types: &[SHOT],
            filters: json!({ "ShotFilter": { "MinSegmentConfidence": CONFIDENCE_MAX } }),
            // The one take is bounded by the media's own ends, so it is measured at the top of
            // the range and the floor keeps it.
            expected: expected_shots(&ONE_TAKE),
        },
        FilterCase {
            case: "the shot floor at the top of the confidence range reports no cut take",
            clip: THREE_TAKES,
            segment_types: &[SHOT],
            filters: json!({ "ShotFilter": { "MinSegmentConfidence": CONFIDENCE_MAX } }),
            // A take bounded by a measured cut is measured below the top of the range, so the
            // floor reports none of them.
            expected: Vec::new(),
        },
        FilterCase {
            case: "the cue floor at the top of the confidence range drops a half-black stretch",
            clip: BLACK_OPENING,
            segment_types: &[TECHNICAL_CUE],
            filters: json!({
                "TechnicalCueFilter": {
                    "MinSegmentConfidence": CONFIDENCE_MAX,
                    "BlackFrame": { "MinCoveragePercentage": 0.0 },
                },
            }),
            // Taking every frame as black makes the clip one stretch that is half black, which
            // is measured below the top of the range, so nothing is reported for it.
            expected: Vec::new(),
        },
        FilterCase {
            case: "both filters at once, each at a bound of its own range",
            clip: BLACK_BETWEEN_TAKES,
            segment_types: &[TECHNICAL_CUE, SHOT],
            filters: json!({
                "ShotFilter": { "MinSegmentConfidence": CONFIDENCE_MIN },
                "TechnicalCueFilter": {
                    "MinSegmentConfidence": CONFIDENCE_MIN,
                    "BlackFrame": { "MaxPixelThreshold": 0.2, "MinCoveragePercentage": 99.0 },
                },
            }),
            expected: expected_cues(&BLACK_BETWEEN_TAKES, DEFAULT_BLACK_PIXEL_VALUE)
                .into_iter()
                .chain(expected_shots(&BLACK_BETWEEN_TAKES))
                .collect(),
        },
    ];

    let mut started = Vec::new();
    for case in &cases {
        let job_id = start_segments(
            &router,
            case.case,
            case.clip.key,
            case.segment_types,
            json!({ "Filters": case.filters }),
        )
        .await;
        started.push(job_id);
    }

    for (case, job_id) in cases.iter().zip(&started) {
        let reply = finished(&router, case.case, job_id, json!({})).await;
        let segments = segments_of(case.case, &reply, case.segment_types);
        assert_eq!(
            segments.len(),
            case.expected.len(),
            "case {:?}: expected {} segments ({:?}), got {segments:?}",
            case.case,
            case.expected.len(),
            case.expected
        );
        for (actual, expected) in segments.iter().zip(&case.expected) {
            assert_segment(case.case, actual, expected);
        }
    }
}

/// `MaxResults` and `NextToken` page the measured segments: "use the MaxResults parameter to
/// limit the number of segment detections returned. If there are more results than specified in
/// MaxResults, the value of NextToken in the operation response contains a pagination token for
/// getting the next set of results" (the operation's own documentation).
#[tokio::test]
async fn a_page_of_segments_is_cut_from_the_measured_list() {
    let router = seeded().await;
    let segment_types: &[&str] = &[SHOT, TECHNICAL_CUE];
    let case = "paging the measured segments";
    let job_id = start_segments(
        &router,
        case,
        BLACK_BETWEEN_TAKES.key,
        segment_types,
        json!({}),
    )
    .await;

    let whole = finished(&router, case, &job_id, json!({})).await;
    let all = segments_of(case, &whole, segment_types);
    assert!(
        whole.field("NextToken").is_none(),
        "case {case:?}: a page holding every segment carries no cursor, got {:?}",
        whole.body
    );
    assert_eq!(
        all.len(),
        expected_segments(&BLACK_BETWEEN_TAKES, segment_types).len(),
        "case {case:?}: the unpaged read reports every measured segment, got {all:?}"
    );

    for page_size in [1usize, 2, 5, all.len()] {
        let case = format!("pages of {page_size}");
        let mut walked: Vec<Value> = Vec::new();
        let mut token: Option<String> = None;
        loop {
            let mut read = json!({ "MaxResults": page_size });
            if let Some(token) = &token {
                read["NextToken"] = json!(token);
            }
            let reply = finished(&router, &case, &job_id, read).await;
            let page = reply.list("Segments");
            assert!(
                !page.is_empty() && page.len() <= page_size,
                "case {case:?}: a page holds between one and {page_size} segments, got {page:?}"
            );
            walked.extend(page);
            token = reply.string("NextToken");
            assert_eq!(
                token.is_some(),
                walked.len() < all.len(),
                "case {case:?}: a cursor is served exactly while segments remain, got {:?} after \
                 {} of {}",
                reply.field("NextToken"),
                walked.len(),
                all.len()
            );
            if token.is_none() {
                break;
            }
        }
        assert_eq!(
            walked, all,
            "case {case:?}: following the cursors reports every segment exactly once, in the \
             order the unpaged read holds them"
        );
    }
}

/// Media this process cannot decode measured no picture, so a job over it reports no segment,
/// no version of the detector and none of the media's own properties — rather than inventing a
/// shot nothing measured.
#[tokio::test]
async fn media_this_process_cannot_decode_reports_no_segment() {
    let router = seeded().await;
    let segment_types: &[&str] = &[SHOT, TECHNICAL_CUE];
    let case = "an object that is not a container at all";
    let job_id = start_segments(&router, case, OPAQUE_KEY, segment_types, json!({})).await;
    let reply = finished(&router, case, &job_id, json!({})).await;

    assert!(
        reply.field("Segments").is_some() && reply.list("Segments").is_empty(),
        "case {case:?}: a job that measured nothing reports the empty array, got {:?}",
        reply.body
    );
    let selected: Vec<Value> = segment_types
        .iter()
        .map(|segment_type| json!({ "Type": segment_type }))
        .collect();
    assert_eq!(
        reply.field("SelectedSegmentTypes"),
        Some(&Value::Array(selected)),
        "case {case:?}: the kinds the start asked for are reported, with no version of a \
         detector that measured nothing, got {:?}",
        reply.field("SelectedSegmentTypes")
    );
    for member in ["VideoMetadata", "AudioMetadata", "NextToken", "StatusMessage"] {
        assert!(
            reply.field(member).is_none(),
            "case {case:?}: {member} is not something this job measured, got {:?}",
            reply.field(member)
        );
    }
}
