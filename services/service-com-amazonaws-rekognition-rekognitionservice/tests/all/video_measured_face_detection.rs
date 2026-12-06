// SPDX-License-Identifier: CC0-1.0

//! What a stored-video FACE analysis measures, end to end over the wire (`awsJson1_1`,
//! `POST /` with `X-Amz-Target: RekognitionService.StartFaceDetection` /
//! `.GetFaceDetection`), dispatched through the same [`MultiServiceRouter`] the production
//! emulator mounts, with this service and the emulator's own Amazon S3 on ONE engine — the
//! video a job runs on is always an object of the object store.
//!
//! THE RULE UNDER TEST: a finished stored-video face analysis reports what was MEASURED off
//! the media it was started on — "GetFaceDetection returns an array of detected faces (Faces)
//! sorted by the time the faces were detected" (the operation's own documentation), each
//! element "a detected face's details and the time, in milliseconds from the start of the
//! video, the face was detected" — beside `VideoMetadata`, "information about a video that
//! Amazon Rekognition analyzed". The faces are the ones the detector located in the submitted
//! frames, each carrying only members measured off those pixels, and the results are served a
//! page at a time. Media this process cannot decode measured nothing, so such a job reports an
//! empty array and leaves the media's properties absent rather than inventing either.
//!
//! The table spans what the rule generalises over: which media the job runs on (a real H.264
//! MP4 carrying a drawn face, and an object that is not a container at all), the attribute set
//! the start asks for (each value of `Attribute`, and none), and how many results a page is cut
//! from. The clip is ENCODED here from the same drawn portrait the still-image suites submit,
//! so each assertion compares the service's answer against the picture the test drew.
//!
//! The one thing the clock owes a job is waited for as a CONDITION: the job is polled until it
//! reports SUCCEEDED, under a deadline generous enough that a loaded host still reaches it, and
//! nothing here asserts on elapsed time.

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The router harness with the object store mounted, the dispatch helpers, the reduced reply and
// the drawn portrait come from the suites that already own them.
use crate::face_collections::{bytes_image, call, Reply};
use crate::face_detection::{harness_with_object_store, s3, Portrait};

/// The bucket the videos of this suite live in.
pub(crate) const BUCKET: &str = "rekognition-measured-face-videos";

/// The keys this suite stages its media at: a real MP4 carrying a drawn face, and an object
/// that is not a container at all.
pub(crate) const CLIP_KEY: &str = "faces/clip.mp4";
const OPAQUE_KEY: &str = "faces/not-a-video.mp4";

/// The clip's own length and rate. The geometry is the drawn portrait's own.
pub(crate) const CLIP_FRAMES: u32 = 6;
pub(crate) const CLIP_RATE: u32 = 3;

/// The attribute sets a start may ask its analysis for
/// (`smithy_query(query="shape",shape="Attribute")` holds the values `DEFAULT` and `ALL` among
/// them, which are the two this member admits for a video analysis).
const ATTRIBUTE_SETS: [Option<&str>; 3] = [None, Some("DEFAULT"), Some("ALL")];

/// The wording a `JobId` naming no job of the asked analysis is refused with. Fixed text for
/// the class: no part of it comes from the request, so the sentence is the same for every way
/// an identifier can fail to name a job of the analysis.
const VIDEO_JOB_NOT_FOUND_MESSAGE: &str = "Could not find JobId";

/// How long a job is given to reach its terminal status, and how often it is looked at while it
/// has not. The deadline is generous — far beyond the span the store owes the transition at —
/// because what is waited for is the CONDITION and not an elapsed time.
const SETTLE_DEADLINE: Duration = Duration::from_secs(120);
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// The portrait every frame of the clip shows: the one centred face the still-image suites
/// submit, so a face reported for a frame of this clip is the face that picture carries.
pub(crate) fn portrait() -> Portrait {
    Portrait::one_face()
}

/// One frame of the clip as the red-green-blue samples the encoder takes: the drawn portrait,
/// whose tones are a grey picture, with each sample repeated over the three channels.
fn frame_samples() -> (Vec<u8>, u32, u32) {
    let drawn = portrait();
    let gray = drawn.render();
    let mut rgb = Vec::with_capacity((drawn.width * drawn.height * 3) as usize);
    for pixel in gray.pixels() {
        rgb.extend_from_slice(&[pixel.0[0], pixel.0[0], pixel.0[0]]);
    }
    (rgb, drawn.width, drawn.height)
}

/// The fixture clip: [`CLIP_FRAMES`] coded pictures of the drawn portrait, shown [`CLIP_RATE`]
/// times a second, in an MP4 file — a real H.264 video, encoded with the same codec this
/// emulator decodes and framed by the workspace's one H.264/MP4 seam.
///
/// Shared with the suites of the other analyses that measure the FACES of a stored video, so
/// each of them is given the same pictures to measure.
pub(crate) fn fixture_clip() -> Vec<u8> {
    let (rgb, width, height) = frame_samples();
    let mut encoder = ::openh264::encoder::Encoder::with_api_config(
        ::openh264::OpenH264API::from_source(),
        ::openh264::encoder::EncoderConfig::new()
            .rate_control_mode(::openh264::encoder::RateControlMode::Quality)
            .max_frame_rate(::openh264::encoder::FrameRate::from_hz(CLIP_RATE as f32)),
    )
    .expect("the fixture's encoder starts");
    let mut stream = Vec::new();
    for _ in 0..CLIP_FRAMES {
        let yuv = ::openh264::formats::YUVBuffer::from_rgb8_source(
            ::openh264::formats::RgbSliceU8::new(&rgb, (width as usize, height as usize)),
        );
        stream.extend_from_slice(
            &encoder
                .encode(&yuv)
                .expect("the fixture's picture encodes")
                .to_vec(),
        );
    }
    let units = ::service_common::h264_mp4::annex_b_units(&stream);
    let track = ::service_common::h264_mp4::VideoTrack {
        width: u16::try_from(width).expect("a short side"),
        height: u16::try_from(height).expect("a short side"),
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

/// The emulator with the fixture clip and the opaque object staged in [`BUCKET`].
///
/// Shared with the suites that read what a face analysis of this clip reports, so the staged
/// media is staged one way.
pub(crate) async fn seeded() -> MultiServiceRouter {
    let router = harness_with_object_store();
    assert_eq!(
        s3(&router, &format!("/{BUCKET}"), &[]).await,
        200,
        "the video bucket must be created first"
    );
    assert_eq!(
        s3(&router, &format!("/{BUCKET}/{CLIP_KEY}"), &fixture_clip()).await,
        200,
        "the fixture clip must be stored"
    );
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

/// Start a face analysis on `key`, with the attribute set `attributes` asks for.
pub(crate) async fn start_faces(
    router: &MultiServiceRouter,
    case: &str,
    key: &str,
    attributes: Option<&str>,
) -> String {
    let mut body = json!({ "Video": { "S3Object": { "Bucket": BUCKET, "Name": key } } });
    if let Some(attributes) = attributes {
        body.as_object_mut()
            .expect("the request is an object")
            .insert("FaceAttributes".to_string(), json!(attributes));
    }
    let reply = call(router, "StartFaceDetection", body).await;
    assert_eq!(
        reply.status, 200,
        "case {case:?}: the start must be carried out, got {} with {:?}",
        reply.status, reply.body
    );
    reply.string("JobId").unwrap_or_else(|| {
        panic!("case {case:?}: a start answers with a JobId, got {:?}", reply.body)
    })
}

/// One `GetFaceDetection` read of `job_id`, with the choices `extra` makes.
pub(crate) async fn get_faces(
    router: &MultiServiceRouter,
    job_id: &str,
    extra: Value,
) -> Reply {
    let mut body = extra;
    body.as_object_mut()
        .expect("the extra members are an object")
        .insert("JobId".to_string(), json!(job_id));
    call(router, "GetFaceDetection", body).await
}

/// Read the job until it reports its terminal status, or until [`SETTLE_DEADLINE`] has passed
/// without it doing so.
pub(crate) async fn finished(
    router: &MultiServiceRouter,
    case: &str,
    job_id: &str,
    extra: Value,
) -> Reply {
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let reply = get_faces(router, job_id, extra.clone()).await;
        assert_eq!(
            reply.status, 200,
            "case {case:?}: reading a job the service started must answer, got {} with {:?}",
            reply.status, reply.body
        );
        if reply.string("JobStatus").as_deref() == Some("SUCCEEDED") {
            return reply;
        }
        assert_eq!(
            reply.string("JobStatus").as_deref(),
            Some("IN_PROGRESS"),
            "case {case:?}: a job is reported running until it is finished, got {:?}",
            reply.body
        );
        assert!(
            reply.field("Faces").is_none(),
            "case {case:?}: an analysis that is still running reports no result, got {:?}",
            reply.body
        );
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the job must reach SUCCEEDED, last answer {:?}",
            reply.body
        );
        // The poll waits for the CONDITION; the interval is only how often it looks again.
        std::thread::sleep(POLL_INTERVAL);
    }
}

/// How many faces the still-image detector reports for the very picture the clip's frames show,
/// through the operation whose whole job is reporting them.
async fn faces_in_the_picture(router: &MultiServiceRouter) -> usize {
    let reply = call(
        router,
        "DetectFaces",
        json!({ "Image": bytes_image(&portrait().png()) }),
    )
    .await;
    assert_eq!(
        reply.status, 200,
        "the same picture must be analysable as an image, got {} with {:?}",
        reply.status, reply.body
    );
    reply.list("FaceDetails").len()
}

/// RULE: a job started on a real stored MP4 reaches SUCCEEDED with the faces its frames carry,
/// each at the moment of the media it was measured at and carrying only measured members, and
/// reports the clip's own measured properties — for every attribute set a start may ask for.
#[tokio::test]
async fn a_finished_job_reports_the_faces_measured_in_the_clips_frames() {
    let router = seeded().await;
    let in_the_picture = faces_in_the_picture(&router).await;
    assert!(
        in_the_picture > 0,
        "the fixture portrait must carry a face for the clip's frames to carry one"
    );
    let drawn = portrait();
    let span = i64::from(CLIP_FRAMES) * 1000 / i64::from(CLIP_RATE);

    // Every job is started first and polled afterwards, so the span the clock owes each of them
    // runs alongside the others rather than one after another.
    let mut started: Vec<(String, String)> = Vec::new();
    for attributes in ATTRIBUTE_SETS {
        let case = format!("the attribute set {attributes:?}");
        started.push((
            case.clone(),
            start_faces(&router, &case, CLIP_KEY, attributes).await,
        ));
    }
    for (case, job_id) in &started {
        let reply = finished(&router, case, job_id, json!({ "MaxResults": 10 })).await;
        let faces = reply.list("Faces");
        assert!(
            !faces.is_empty(),
            "case {case:?}: the clip's frames carry the drawn face, got {:?}",
            reply.body
        );
        let mut last = -1i64;
        for detection in &faces {
            let at = detection
                .get("Timestamp")
                .and_then(Value::as_i64)
                .unwrap_or_else(|| {
                    panic!("case {case:?}: a detection carries its moment, got {detection:?}")
                });
            assert!(
                (0..span).contains(&at),
                "case {case:?}: a detection's moment is inside the clip's own span, got {at}"
            );
            assert!(
                at >= last,
                "case {case:?}: the faces run by the time they were detected, got {at} after \
                 {last}"
            );
            last = at;
            let face = detection
                .get("Face")
                .unwrap_or_else(|| panic!("case {case:?}: a detection carries its face, got {detection:?}"));
            // Every member the detector MEASURED off the frame's pixels, and none it did not.
            for member in ["BoundingBox", "Confidence", "Landmarks", "Pose", "Quality"] {
                assert!(
                    face.get(member).is_some(),
                    "case {case:?}: a measured face carries {member}, got {face:?}"
                );
            }
            for member in ["AgeRange", "Emotions", "Smile", "FaceOccluded", "EyeDirection"] {
                assert!(
                    face.get(member).is_none(),
                    "case {case:?}: {member} is a judgement nothing here makes, got {face:?}"
                );
            }
        }

        // The clip's own measured properties: the geometry the drawn portrait was encoded at,
        // and the span its pictures cover.
        let metadata = reply.field("VideoMetadata").cloned().unwrap_or(Value::Null);
        assert_eq!(
            metadata.get("FrameWidth").and_then(Value::as_i64),
            Some(i64::from(drawn.width)),
            "case {case:?}: the width the clip's track declares, got {metadata:?}"
        );
        assert_eq!(
            metadata.get("FrameHeight").and_then(Value::as_i64),
            Some(i64::from(drawn.height)),
            "case {case:?}: the height the clip's track declares, got {metadata:?}"
        );
        assert_eq!(
            metadata.get("DurationMillis").and_then(Value::as_i64),
            Some(span),
            "case {case:?}: the span the clip covers, got {metadata:?}"
        );

        // Reporting a job is a READ: the same request again answers exactly the same.
        let again = get_faces(&router, job_id, json!({ "MaxResults": 10 })).await;
        assert_eq!(
            again.body, reply.body,
            "case {case:?}: reading a job must not change what a later caller sees"
        );
    }
}

/// RULE: media this process cannot decode measured nothing, so its job still reaches SUCCEEDED
/// and reports an EMPTY array with no property of a video nothing read.
#[tokio::test]
async fn a_job_on_media_this_process_cannot_decode_measured_no_face() {
    let router = seeded().await;
    let case = "an object that is not a container";
    let job_id = start_faces(&router, case, OPAQUE_KEY, None).await;
    let reply = finished(&router, case, &job_id, json!({})).await;
    assert!(
        reply.field("Faces").is_some() && reply.list("Faces").is_empty(),
        "case {case:?}: a job that measured nothing reports the empty array, got {:?}",
        reply.body
    );
    for member in ["VideoMetadata", "NextToken", "StatusMessage"] {
        assert!(
            reply.field(member).is_none(),
            "case {case:?}: {member} is not something this job measured, got {:?}",
            reply.field(member)
        );
    }
}

/// RULE: the measured faces are served a page at a time, each element exactly once, and a
/// caller that follows the cursors sees what one unpaged read serves.
#[tokio::test]
async fn the_measured_faces_are_served_one_page_at_a_time() {
    let router = seeded().await;
    let case = "the clip read a page at a time";
    let job_id = start_faces(&router, case, CLIP_KEY, None).await;
    let whole = finished(&router, case, &job_id, json!({})).await.list("Faces");
    assert!(
        !whole.is_empty(),
        "case {case:?}: the clip's frames carry the drawn face"
    );

    for size in [1usize, whole.len()] {
        let mut served: Vec<Value> = Vec::new();
        let mut next: Option<String> = None;
        loop {
            let mut extra = json!({ "MaxResults": size });
            if let Some(token) = next.as_deref() {
                extra
                    .as_object_mut()
                    .expect("the members are an object")
                    .insert("NextToken".to_string(), json!(token));
            }
            let reply = get_faces(&router, &job_id, extra).await;
            let page = reply.list("Faces");
            assert!(
                page.len() <= size,
                "case {case:?}: a page of {size} serves at most that many, got {}",
                page.len()
            );
            served.extend(page);
            next = reply.string("NextToken");
            if next.is_none() {
                break;
            }
            assert!(
                served.len() <= whole.len(),
                "case {case:?}: following the cursors serves each element once, got {} of {}",
                served.len(),
                whole.len()
            );
        }
        assert_eq!(
            served, whole,
            "case {case:?}: pages of {size} serve exactly what one read serves"
        );
    }
}

/// RULE: a `JobId` naming no job of THIS analysis is refused, whether it was never minted or
/// was minted by another analysis of the family.
#[tokio::test]
async fn an_identifier_naming_no_face_detection_job_is_refused() {
    let router = seeded().await;
    let labels = call(
        &router,
        "StartLabelDetection",
        json!({ "Video": { "S3Object": { "Bucket": BUCKET, "Name": CLIP_KEY } } }),
    )
    .await;
    let other = labels
        .string("JobId")
        .expect("the label analysis answers with a JobId");
    for (case, job_id) in [
        ("an identifier this service never minted", "not-a-job-id".to_string()),
        ("an identifier another analysis of the family minted", other),
    ] {
        let reply = get_faces(&router, &job_id, json!({})).await;
        assert_eq!(
            reply.status, 400,
            "case {case:?}: expected HTTP 400, got {} with {:?}",
            reply.status, reply.body
        );
        assert_eq!(
            reply.error_code(),
            "ResourceNotFoundException",
            "case {case:?}: expected __type ResourceNotFoundException, got {:?}",
            reply.body
        );
        assert_eq!(
            reply.string("Message").as_deref(),
            Some(VIDEO_JOB_NOT_FOUND_MESSAGE),
            "case {case:?}: expected the one constant sentence \
             {VIDEO_JOB_NOT_FOUND_MESSAGE:?}, got {:?}",
            reply.body
        );
    }
}
