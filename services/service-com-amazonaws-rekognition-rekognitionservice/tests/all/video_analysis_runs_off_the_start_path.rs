// SPDX-License-Identifier: CC0-1.0

//! What a stored-video analysis MEASURES of a frame whose geometry is a caller's, and what the
//! job it was started for then reports, end to end over the wire (`awsJson1_1`, `POST /` with
//! `X-Amz-Target: RekognitionService.Start…` / `.Get…`), dispatched through the same
//! [`MultiServiceRouter`] the production emulator mounts, with this service and the emulator's
//! own Amazon S3 on ONE engine.
//!
//! THE RULE UNDER TEST: a `Start…` of this family "starts asynchronous detection … in a stored
//! video" and "returns a job identifier (`JobId`) that you use to get the results of the
//! operation", so the analysis of the media is the JOB's work: the start records its job and
//! answers, and the job reaches its terminal status — one a poller of the matching `Get…`
//! observes — reporting what that analysis measured off the media, whatever the geometry of
//! that media is. What one frame of it may cost is bounded
//! ([`MAX_MEASURED_FRAME_PIXELS`]): a larger frame is measured RESAMPLED down to that budget,
//! and since every member a detection reports is a fraction of its frame, the resolution a
//! frame is measured at is not the scale the answer is reported on.
//!
//! The tables span what the rule generalises over: which analysis of the family started the job
//! (every `Start…`/`Get…` pair this service implements, including the two whose detections
//! nothing in this process measures and the one whose `VideoMetadata` is an array) and the
//! geometry of the media it runs on (a clip whose frames fit inside the measured-frame budget
//! and one whose frames hold more than it, so the second's frames are the resampled ones).
//!
//! WHEN a job is finished, and the pagination of a finished one, are the subject of
//! `video_job_analysis_completion`; what a face analysis measures of the clip's own pictures is
//! `video_measured_face_detection`'s. The span the clock owes a job is waited for here as a
//! CONDITION, under a deadline generous enough that a loaded host still reaches it, and nothing
//! asserts on elapsed time.

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_rekognition_rekognitionservice::state::video_media::MAX_MEASURED_FRAME_PIXELS;
use smithy_server_runtime::MultiServiceRouter;

// The router harness with the object store mounted, the dispatch helpers, the reduced reply and
// the drawn portrait come from the suites that already own them.
use crate::face_collections::{call, Reply};
use crate::face_detection::{harness_with_object_store, s3, DrawnFace, Portrait};

/// The bucket the clips of this suite live in.
const BUCKET: &str = "rekognition-measured-frame-budget-videos";

/// How long a job is given to reach its terminal status, and how often it is looked at while it
/// has not. The deadline is generous — far beyond the span the store owes the transition at —
/// because what is waited for is the CONDITION and not an elapsed time.
const SETTLE_DEADLINE: Duration = Duration::from_secs(120);
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// One fixture clip: where it is staged, the pictures it carries and the rate they run at.
#[derive(Debug, Clone)]
struct Clip {
    /// What the row is, named in every assertion of it.
    case: &'static str,
    key: &'static str,
    width: u32,
    height: u32,
    frames: u32,
    rate: u32,
    /// Whether a picture of this clip fits inside the pixels one frame of a stored-video
    /// analysis is measured at ([`MAX_MEASURED_FRAME_PIXELS`]): the row's own side of that
    /// budget, checked against the geometry below.
    frames_fit_the_budget: bool,
    /// Where the drawn face sits on a picture of this clip, and how far apart its eyes are.
    face: (f32, f32, f32),
}

impl Clip {
    /// The span the clip covers, in milliseconds: its pictures over the rate they run at.
    fn duration_millis(&self) -> i64 {
        i64::from(self.frames) * 1000 / i64::from(self.rate)
    }

    /// How many pixels one of its pictures holds.
    fn frame_pixels(&self) -> u64 {
        u64::from(self.width) * u64::from(self.height)
    }

    /// The picture every frame of this clip shows: the drawn portrait the still-image suites
    /// submit, on this clip's own canvas, so a face reported for a frame is the face the test
    /// drew.
    fn portrait(&self) -> Portrait {
        let (x, y, span) = self.face;
        Portrait::one_face()
            .with_size(self.width, self.height)
            .with_faces(vec![DrawnFace::new(x, y, span)])
    }
}

/// The clips this suite starts analyses on: one whose frames fit inside the pixels one frame of
/// a stored-video analysis is measured at, and one whose frames hold more than that, so its
/// pictures are measured resampled down to that budget.
fn clips() -> Vec<Clip> {
    vec![
        Clip {
            case: "a clip whose frames fit the measured-frame budget",
            key: "settling/small.mp4",
            width: 320,
            height: 320,
            frames: 6,
            rate: 3,
            frames_fit_the_budget: true,
            face: (160.0, 150.0, 56.0),
        },
        Clip {
            case: "a clip whose frames hold more pixels than one measured frame",
            key: "settling/large.mp4",
            width: 720,
            height: 480,
            frames: 4,
            rate: 2,
            frames_fit_the_budget: false,
            face: (360.0, 230.0, 100.0),
        },
    ]
}

/// One analysis of the stored-video family, as this suite drives it: the operation that starts a
/// job, the one that reports it, the members its own start needs, the member its results are
/// reported in, and whether its `VideoMetadata` is the array `GetSegmentDetection` models.
#[derive(Debug, Clone)]
struct Analysis {
    start: &'static str,
    get: &'static str,
    extra: Value,
    results: &'static str,
    metadata_is_list: bool,
}

/// Every stored-video `Start…`/`Get…` pair this service implements. The rule under test is about
/// the JOB, so it holds for all of them alike — the ones whose detections a detector in this
/// process measures and the ones whose detections would be a trained model's judgement.
///
/// The result members are the ones the model names
/// (`smithy_query(query="operation",operation="GetFaceDetection,GetLabelDetection,\
/// GetContentModeration,GetSegmentDetection,GetCelebrityRecognition,GetTextDetection")`).
fn family() -> Vec<Analysis> {
    vec![
        Analysis {
            start: "StartFaceDetection",
            get: "GetFaceDetection",
            extra: json!({}),
            results: "Faces",
            metadata_is_list: false,
        },
        Analysis {
            start: "StartLabelDetection",
            get: "GetLabelDetection",
            extra: json!({}),
            results: "Labels",
            metadata_is_list: false,
        },
        Analysis {
            start: "StartContentModeration",
            get: "GetContentModeration",
            extra: json!({}),
            results: "ModerationLabels",
            metadata_is_list: false,
        },
        Analysis {
            start: "StartCelebrityRecognition",
            get: "GetCelebrityRecognition",
            extra: json!({}),
            results: "Celebrities",
            metadata_is_list: false,
        },
        Analysis {
            start: "StartTextDetection",
            get: "GetTextDetection",
            extra: json!({}),
            results: "TextDetections",
            metadata_is_list: false,
        },
        Analysis {
            start: "StartSegmentDetection",
            get: "GetSegmentDetection",
            // "An array of segment types to detect in the video"
            // (`smithy_query(query="shape",shape="StartSegmentDetectionRequest")`) is required,
            // so this analysis cannot be started without one.
            extra: json!({ "SegmentTypes": ["SHOT"] }),
            results: "Segments",
            metadata_is_list: true,
        },
    ]
}

/// One picture of `clip` as the red-green-blue samples the encoder takes: the drawn portrait,
/// whose tones are a grey picture, with each sample repeated over the three channels.
fn frame_samples(clip: &Clip) -> Vec<u8> {
    let gray = clip.portrait().render();
    let mut rgb = Vec::with_capacity((clip.width * clip.height * 3) as usize);
    for pixel in gray.pixels() {
        rgb.extend_from_slice(&[pixel.0[0], pixel.0[0], pixel.0[0]]);
    }
    rgb
}

/// `clip` as an MP4 file — a real H.264 video, encoded with the same codec this emulator decodes
/// and framed by the workspace's one H.264/MP4 seam, so what the service measures off it is what
/// this fixture really encoded.
fn encoded(clip: &Clip) -> Vec<u8> {
    let rgb = frame_samples(clip);
    let mut encoder = ::openh264::encoder::Encoder::with_api_config(
        ::openh264::OpenH264API::from_source(),
        ::openh264::encoder::EncoderConfig::new()
            .rate_control_mode(::openh264::encoder::RateControlMode::Quality)
            .max_frame_rate(::openh264::encoder::FrameRate::from_hz(clip.rate as f32)),
    )
    .expect("the fixture's encoder starts");
    let mut stream = Vec::new();
    for _ in 0..clip.frames {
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

/// The emulator with every clip of [`clips`] staged in [`BUCKET`].
async fn seeded() -> MultiServiceRouter {
    let router = harness_with_object_store();
    assert_eq!(
        s3(&router, &format!("/{BUCKET}"), &[]).await,
        200,
        "the video bucket must be created first"
    );
    for clip in clips() {
        assert_eq!(
            s3(&router, &format!("/{BUCKET}/{}", clip.key), &encoded(&clip)).await,
            200,
            "case {:?}: the fixture clip must be stored",
            clip.case
        );
    }
    router
}

/// Start `analysis` on the clip at `key`, and answer the `JobId` it minted.
async fn start_on(router: &MultiServiceRouter, case: &str, analysis: &Analysis, key: &str) -> String {
    let mut body = analysis.extra.clone();
    body.as_object_mut()
        .expect("the analysis's own members are an object")
        .insert(
            "Video".to_string(),
            json!({ "S3Object": { "Bucket": BUCKET, "Name": key } }),
        );
    let reply = call(router, analysis.start, body).await;
    assert_eq!(
        reply.status, 200,
        "case {case:?}: {} must be carried out, got {} with {:?}",
        analysis.start, reply.status, reply.body
    );
    reply.string("JobId").unwrap_or_else(|| {
        panic!(
            "case {case:?}: {} answers with a JobId, got {:?}",
            analysis.start, reply.body
        )
    })
}

/// One read of `job_id` through `analysis`, with the choices `extra` makes.
async fn read(router: &MultiServiceRouter, analysis: &Analysis, job_id: &str, extra: Value) -> Reply {
    let mut body = extra;
    body.as_object_mut()
        .expect("the read's own members are an object")
        .insert("JobId".to_string(), json!(job_id));
    call(router, analysis.get, body).await
}

/// Read the job until it reports its terminal status, or until [`SETTLE_DEADLINE`] has passed
/// without it doing so. Every answer served while it is still running is checked too: a running
/// analysis reports no result, no cursor and no property of the media.
async fn settled(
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
            reply.status, 200,
            "case {case:?}: {} must answer for a job this service started, got {} with {:?}",
            analysis.get, reply.status, reply.body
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
        for member in [analysis.results, "VideoMetadata", "NextToken"] {
            assert!(
                reply.field(member).is_none(),
                "case {case:?}: {} reports no {member} while the analysis is running, got {:?}",
                analysis.get,
                reply.body
            );
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the job {} started must reach SUCCEEDED, last answer {:?}",
            analysis.start,
            reply.body
        );
        // The poll waits for the CONDITION; the interval is only how often it looks again.
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The `VideoMetadata` of one answer, as the analysis models the member: the object itself, or
/// the single element of the array `GetSegmentDetection` models.
fn reported_metadata(case: &str, analysis: &Analysis, reply: &Reply) -> Value {
    let member = reply.field("VideoMetadata").cloned().unwrap_or_else(|| {
        panic!(
            "case {case:?}: {} reports VideoMetadata for a finished job, got {:?}",
            analysis.get, reply.body
        )
    });
    if !analysis.metadata_is_list {
        return member;
    }
    let array = member.as_array().cloned().unwrap_or_else(|| {
        panic!(
            "case {case:?}: {} models VideoMetadata as an array, got {member:?}",
            analysis.get
        )
    });
    array.first().cloned().unwrap_or_else(|| {
        panic!(
            "case {case:?}: {} reports one measured video stream, got {array:?}",
            analysis.get
        )
    })
}

/// RULE: every analysis of the family settles on the span the clock owes its job — a poller of
/// the matching `Get…` sees the status leave `IN_PROGRESS` — and the finished job reports the
/// measurement its own analysis took off the media, whatever the geometry of that media is.
#[tokio::test]
async fn every_analysis_of_the_family_settles_and_reports_what_it_measured() {
    let router = seeded().await;
    for clip in clips() {
        // Every job is started first and polled afterwards, so the span the clock owes each of
        // them runs alongside the others rather than one after another.
        let mut started: Vec<(Analysis, String)> = Vec::new();
        for analysis in family() {
            let job_id = start_on(&router, clip.case, &analysis, clip.key).await;
            started.push((analysis, job_id));
        }
        for (analysis, job_id) in &started {
            let reply = settled(&router, clip.case, analysis, job_id, json!({})).await;
            let metadata = reported_metadata(clip.case, analysis, &reply);
            for (member, expected) in [
                ("FrameWidth", i64::from(clip.width)),
                ("FrameHeight", i64::from(clip.height)),
                ("DurationMillis", clip.duration_millis()),
            ] {
                let actual = metadata.get(member).and_then(Value::as_i64);
                assert_eq!(
                    actual,
                    Some(expected),
                    "case {:?}: {} reports the {member} the clip's own track declares, expected \
                     {expected}, got {actual:?}",
                    clip.case,
                    analysis.get
                );
            }
            assert!(
                reply.field(analysis.results).is_some_and(Value::is_array),
                "case {:?}: {} reports its {} array for a finished job, got {:?}",
                clip.case,
                analysis.get,
                analysis.results,
                reply.body
            );
        }
    }
}

/// RULE: a frame larger than the pixels one measured frame is measured at is measured RESAMPLED
/// down to that budget — so the face its pictures carry is still found, and every member reported
/// for it is a fraction of the frame the clip declares, which is the same scale a frame inside the
/// budget is reported on.
#[tokio::test]
async fn a_frame_past_the_measured_budget_is_measured_at_the_same_reported_scale() {
    let router = seeded().await;
    let faces = family()
        .into_iter()
        .find(|analysis| analysis.get == "GetFaceDetection")
        .expect("the family includes the face analysis");

    for clip in clips() {
        // The clip's own geometry against the pixels one measured frame is measured at, which is
        // what makes the second row's frames the resampled ones.
        assert_eq!(
            clip.frame_pixels() <= MAX_MEASURED_FRAME_PIXELS,
            clip.frames_fit_the_budget,
            "case {:?}: the table spans both sides of the measured-frame budget of \
             {MAX_MEASURED_FRAME_PIXELS} pixels, got {} pixels a frame",
            clip.case,
            clip.frame_pixels()
        );

        let job_id = start_on(&router, clip.case, &faces, clip.key).await;
        let whole = settled(&router, clip.case, &faces, &job_id, json!({})).await;
        let detections = whole.list("Faces");
        assert!(
            !detections.is_empty(),
            "case {:?}: the clip's frames carry the drawn face, got {:?}",
            clip.case,
            whole.body
        );

        let (eyes_x, eyes_y, span) = clip.face;
        // Where the fixture DREW the features, at the clip's own geometry: the two eyes one span
        // apart on the eye line and the mouth one span below it, which is how
        // `face_detection::DrawnFace` lays an unrolled face out.
        let drawn_features: [(&str, (f32, f32)); 3] = [
            ("the left eye", (eyes_x - span / 2.0, eyes_y)),
            ("the right eye", (eyes_x + span / 2.0, eyes_y)),
            ("the mouth", (eyes_x, eyes_y + span)),
        ];
        let (frame_width, frame_height) = (f64::from(clip.width), f64::from(clip.height));
        let mut last = -1i64;
        for detection in &detections {
            let at = detection
                .get("Timestamp")
                .and_then(Value::as_i64)
                .unwrap_or_else(|| {
                    panic!(
                        "case {:?}: a detection carries its moment, got {detection:?}",
                        clip.case
                    )
                });
            assert!(
                (0..clip.duration_millis()).contains(&at),
                "case {:?}: a detection's moment is inside the clip's own span, got {at}",
                clip.case
            );
            assert!(
                at >= last,
                "case {:?}: the faces run by the time they were detected, got {at} after {last}",
                clip.case
            );
            last = at;

            // The box is reported as the fractions of the FRAME a `BoundingBox` carries, so the
            // drawn eyes and mouth — expressed as fractions of the clip's own geometry — must
            // fall inside it whichever resolution the frame was measured at.
            let (left, top, width, height) = reported_box(clip.case, detection);
            for (name, (x, y)) in drawn_features {
                let (x, y) = (f64::from(x) / frame_width, f64::from(y) / frame_height);
                assert!(
                    x >= left && x <= left + width && y >= top && y <= top + height,
                    "case {:?}: the reported box must enclose {name} at ({x:.3}, {y:.3}), got \
                     ({left:.3}, {top:.3}) {width:.3}x{height:.3}",
                    clip.case
                );
            }
        }
    }
}

/// The `BoundingBox` of a reported detection, as the `(left, top, width, height)` fractions of
/// its own frame the member carries
/// (`smithy_query(query="shape",shape="BoundingBox")`: `Left`, `Top`, `Width`, `Height`).
fn reported_box(case: &str, detection: &Value) -> (f64, f64, f64, f64) {
    let found = detection
        .get("Face")
        .and_then(|face| face.get("BoundingBox"))
        .unwrap_or_else(|| {
            panic!("case {case:?}: a measured face carries its box, got {detection:?}")
        });
    let member = |name: &str| {
        found.get(name).and_then(Value::as_f64).unwrap_or_else(|| {
            panic!("case {case:?}: a box carries {name}, got {found:?}")
        })
    };
    (
        member("Left"),
        member("Top"),
        member("Width"),
        member("Height"),
    )
}
