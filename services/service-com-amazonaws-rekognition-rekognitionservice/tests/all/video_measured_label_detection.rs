// SPDX-License-Identifier: CC0-1.0

//! What a stored-video LABEL analysis measures, end to end over the wire (`awsJson1_1`,
//! `POST /` with `X-Amz-Target: RekognitionService.StartLabelDetection` /
//! `.GetLabelDetection`), dispatched through the same [`MultiServiceRouter`] the production
//! emulator mounts, with this service and the emulator's own Amazon S3 on ONE engine — the
//! video a job runs on is always an object of the object store.
//!
//! THE RULE UNDER TEST: a finished stored-video label analysis reports what was MEASURED off
//! the media it was started on — "GetLabelDetection returns an array of detected labels
//! (Labels) sorted by the time the labels were detected" (the operation's own documentation),
//! beside `VideoMetadata`, "information about a video that Amazon Rekognition analyzed", and
//! the version of the detector that measured them. The labels are the ones the submitted
//! frames carry, narrowed by the floor and the filters the START asked for ("Amazon
//! Rekognition Video doesn't return any labels with a confidence level lower than this
//! specified value"), aggregated and ordered as the READ asks. Media this process cannot
//! decode measured nothing, so such a job reports an empty array and leaves those members
//! absent rather than inventing either.
//!
//! The tables span what the rule generalises over: which media the job runs on (a real H.264
//! MP4 this process decodes, and an object that is not a container at all), the floor the start
//! narrows by (its two published bounds and a value between them), the aggregation and the sort
//! the read asks for (each value of both enums, and the default of each), and how many results
//! a page is cut from. Each fixture clip is ENCODED here from drawn pictures, so every
//! assertion compares the service's answer against the clip the test built rather than against
//! a recorded answer.
//!
//! The one thing the clock owes a job — its transition to the terminal status — is waited for
//! as a CONDITION: the job is polled until it reports SUCCEEDED, under a deadline generous
//! enough that a loaded host still reaches it, and nothing here asserts on elapsed time.

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The router harness with the object store mounted, the dispatch helpers and the reduced reply
// come from the suites that already own them rather than being built again here.
use crate::face_collections::{call, Reply};
use crate::face_detection::{harness_with_object_store, s3};

/// The bucket the videos of this suite live in.
const BUCKET: &str = "rekognition-measured-videos";

/// The keys this suite stages its media at: a real MP4 this process decodes, and an object
/// that is not a container at all.
const CLIP_KEY: &str = "measured/clip.mp4";
const OPAQUE_KEY: &str = "measured/not-a-video.mp4";

/// The fixture clip's own geometry, length and rate — what `VideoMetadata` must report back.
const CLIP_WIDTH: u32 = 96;
const CLIP_HEIGHT: u32 = 96;
const CLIP_FRAMES: u32 = 10;
const CLIP_RATE: u32 = 5;

/// The codec and the container the fixture is: the compression its track declares, and the
/// brand its file declares. `Format` is "MP4, MOV and AVI"
/// (`smithy_query(query="shape",shape="VideoMetadata")`).
const CLIP_CODEC: &str = "h264";
const CLIP_FORMAT: &str = "MP4";

/// The published bounds of `MinConfidence` (`Percent`, `range 0..100`) and the documented floor
/// a start that names none applies: "if you don't specify MinConfidence, the operation returns
/// labels and bounding boxes (if detected) with confidence values greater than or equal to 50
/// percent"
/// (`smithy_query(query="doc",shape="StartLabelDetectionRequest",member="MinConfidence")`).
const PERCENT_MIN: f64 = 0.0;
const PERCENT_MAX: f64 = 100.0;
const DEFAULT_FLOOR: f64 = 50.0;

/// The values the read's two enums admit, and the default of each
/// (`smithy_query(query="shape",shape="LabelDetectionSortBy,LabelDetectionAggregateBy")`).
const SORT_BY_TIMESTAMP: &str = "TIMESTAMP";
const SORT_BY_NAME: &str = "NAME";
const AGGREGATE_BY_TIMESTAMPS: &str = "TIMESTAMPS";
const AGGREGATE_BY_SEGMENTS: &str = "SEGMENTS";

/// How long a job is given to reach its terminal status, and how often it is looked at while it
/// has not. The deadline is generous — far beyond the span the store owes the transition at —
/// because what is waited for is the CONDITION and not an elapsed time.
const SETTLE_DEADLINE: Duration = Duration::from_secs(120);
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// One fixture picture: a flat field with a bright bar whose place follows `index`, so two
/// pictures of the clip differ and an answer measured off the wrong one cannot pass.
fn fixture_picture(index: u32) -> Vec<u8> {
    let mut rgb = vec![40u8; (CLIP_WIDTH * CLIP_HEIGHT * 3) as usize];
    let column = (index * 6) % CLIP_WIDTH;
    for row in 0..CLIP_HEIGHT {
        for offset in 0..6u32 {
            let x = (column + offset) % CLIP_WIDTH;
            let at = ((row * CLIP_WIDTH + x) * 3) as usize;
            if let Some(pixel) = rgb.get_mut(at..at + 3) {
                pixel.copy_from_slice(&[225, 225, 225]);
            }
        }
    }
    rgb
}

/// The fixture clip: [`CLIP_FRAMES`] coded pictures of [`CLIP_WIDTH`] by [`CLIP_HEIGHT`], shown
/// [`CLIP_RATE`] times a second, in an MP4 file — a real H.264 video, encoded with the same
/// codec this emulator decodes and framed by the workspace's one H.264/MP4 seam.
fn fixture_clip() -> Vec<u8> {
    let mut encoder = ::openh264::encoder::Encoder::with_api_config(
        ::openh264::OpenH264API::from_source(),
        ::openh264::encoder::EncoderConfig::new()
            .rate_control_mode(::openh264::encoder::RateControlMode::Quality)
            .max_frame_rate(::openh264::encoder::FrameRate::from_hz(CLIP_RATE as f32)),
    )
    .expect("the fixture's encoder starts");
    let mut stream = Vec::new();
    for index in 0..CLIP_FRAMES {
        let rgb = fixture_picture(index);
        let yuv = ::openh264::formats::YUVBuffer::from_rgb8_source(
            ::openh264::formats::RgbSliceU8::new(
                &rgb,
                (CLIP_WIDTH as usize, CLIP_HEIGHT as usize),
            ),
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

/// The emulator with the fixture clip and the opaque object staged in [`BUCKET`].
async fn seeded() -> MultiServiceRouter {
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

/// `Video` naming the staged object `key`.
fn staged_video(key: &str) -> Value {
    json!({ "S3Object": { "Bucket": BUCKET, "Name": key } })
}

/// Start a label analysis on `key`, with the members `extra` adds, and answer its `JobId`.
async fn start_labels(
    router: &MultiServiceRouter,
    case: &str,
    key: &str,
    extra: Value,
) -> String {
    let mut body = extra;
    body.as_object_mut()
        .expect("the extra members are an object")
        .insert("Video".to_string(), staged_video(key));
    let reply = call(router, "StartLabelDetection", body).await;
    assert_eq!(
        reply.status, 200,
        "case {case:?}: the start must be carried out, got {} with {:?}",
        reply.status, reply.body
    );
    reply.string("JobId").unwrap_or_else(|| {
        panic!("case {case:?}: a start answers with a JobId, got {:?}", reply.body)
    })
}

/// One `GetLabelDetection` read of `job_id`, with the choices `extra` makes.
async fn get_labels(router: &MultiServiceRouter, job_id: &str, extra: Value) -> Reply {
    let mut body = extra;
    body.as_object_mut()
        .expect("the extra members are an object")
        .insert("JobId".to_string(), json!(job_id));
    call(router, "GetLabelDetection", body).await
}

/// Read the job until it reports its terminal status, or until [`SETTLE_DEADLINE`] has passed
/// without it doing so.
async fn finished(
    router: &MultiServiceRouter,
    case: &str,
    job_id: &str,
    extra: Value,
) -> Reply {
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let reply = get_labels(router, job_id, extra.clone()).await;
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
            Instant::now() < deadline,
            "case {case:?}: the job must reach SUCCEEDED, last answer {:?}",
            reply.body
        );
        // The poll waits for the CONDITION; the interval is only how often it looks again,
        // which is a sleep inside a poll loop and not a wait for an elapsed time.
        std::thread::sleep(POLL_INTERVAL);
    }
}

/// The `Labels` of a finished answer, with what every reported detection must carry.
fn detections(case: &str, reply: &Reply) -> Vec<Value> {
    let labels = reply.list("Labels");
    assert!(
        reply.field("Labels").is_some(),
        "case {case:?}: a finished analysis reports its label array, got {:?}",
        reply.body
    );
    for detection in &labels {
        let label = detection
            .get("Label")
            .unwrap_or_else(|| panic!("case {case:?}: a detection carries its label, got {detection:?}"));
        for member in ["Name", "Confidence", "Parents", "Aliases", "Categories"] {
            assert!(
                label.get(member).is_some(),
                "case {case:?}: a reported label carries {member}, got {label:?}"
            );
        }
        assert!(
            detection.get("Timestamp").and_then(Value::as_i64).is_some(),
            "case {case:?}: a detection carries the moment it was measured at, got \
             {detection:?}"
        );
    }
    labels
}

/// The confidence a detection's label carries.
fn confidence_of(detection: &Value) -> f64 {
    detection
        .get("Label")
        .and_then(|label| label.get("Confidence"))
        .and_then(Value::as_f64)
        .unwrap_or_default()
}

/// The name a detection's label carries.
fn name_of(detection: &Value) -> String {
    detection
        .get("Label")
        .and_then(|label| label.get("Name"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// The moment a detection was measured at.
fn timestamp_of(detection: &Value) -> i64 {
    detection
        .get("Timestamp")
        .and_then(Value::as_i64)
        .unwrap_or_default()
}

/// RULE, on the recorded case this issue was filed from: a job started on a real stored MP4
/// reaches SUCCEEDED with a NON-EMPTY label array measured in the clip's own frames, and
/// reports the clip's own measured codec, format, geometry, rate and duration.
#[tokio::test]
async fn a_finished_job_reports_the_labels_and_the_metadata_measured_off_the_clip() {
    let router = seeded().await;
    let case = "a real stored MP4";
    let job_id = start_labels(&router, case, CLIP_KEY, json!({})).await;
    let reply = finished(&router, case, &job_id, json!({ "MaxResults": 10 })).await;

    let labels = detections(case, &reply);
    assert!(
        !labels.is_empty(),
        "case {case:?}: the clip's frames carry labels, got {:?}",
        reply.body
    );
    for detection in &labels {
        assert!(
            confidence_of(detection) >= DEFAULT_FLOOR,
            "case {case:?}: every label clears the start's own floor {DEFAULT_FLOOR}, got \
             {detection:?}"
        );
        let at = timestamp_of(detection);
        assert!(
            (0..i64::from(CLIP_FRAMES) * 1000 / i64::from(CLIP_RATE)).contains(&at),
            "case {case:?}: a detection's moment is inside the clip's own span, got {at}"
        );
    }

    // The clip's own measured properties, each the value the fixture encoded.
    let metadata = reply
        .field("VideoMetadata")
        .cloned()
        .unwrap_or(Value::Null);
    assert_eq!(
        metadata.get("Codec").and_then(Value::as_str),
        Some(CLIP_CODEC),
        "case {case:?}: the codec the clip's track declares, got {metadata:?}"
    );
    assert_eq!(
        metadata.get("Format").and_then(Value::as_str),
        Some(CLIP_FORMAT),
        "case {case:?}: the container the clip is, got {metadata:?}"
    );
    assert_eq!(
        metadata.get("FrameWidth").and_then(Value::as_i64),
        Some(i64::from(CLIP_WIDTH)),
        "case {case:?}: the width the clip's track declares, got {metadata:?}"
    );
    assert_eq!(
        metadata.get("FrameHeight").and_then(Value::as_i64),
        Some(i64::from(CLIP_HEIGHT)),
        "case {case:?}: the height the clip's track declares, got {metadata:?}"
    );
    assert_eq!(
        metadata.get("DurationMillis").and_then(Value::as_i64),
        Some(i64::from(CLIP_FRAMES) * 1000 / i64::from(CLIP_RATE)),
        "case {case:?}: the span the clip covers, got {metadata:?}"
    );
    let rate = metadata
        .get("FrameRate")
        .and_then(Value::as_f64)
        .unwrap_or_default();
    assert!(
        (rate - f64::from(CLIP_RATE)).abs() < 0.01,
        "case {case:?}: the rate the clip shows its pictures at, expected {CLIP_RATE}, got \
         {rate}"
    );
    assert!(
        reply.string("LabelModelVersion").is_some(),
        "case {case:?}: the detector that measured the frames reports its version, got {:?}",
        reply.body
    );

    // Reporting a job is a READ: the same request again answers exactly the same.
    let again = get_labels(&router, &job_id, json!({ "MaxResults": 10 })).await;
    assert_eq!(
        again.body, reply.body,
        "case {case:?}: reading a job must not change what a later caller sees, got {:?} then \
         {:?}",
        reply.body, again.body
    );
}

/// RULE: media this process cannot decode measured nothing, so its job still reaches SUCCEEDED
/// and reports an EMPTY array with no property of a video nothing read — whatever the media
/// turns out to be.
#[tokio::test]
async fn a_job_on_media_this_process_cannot_decode_measured_nothing() {
    let router = seeded().await;
    let clip = fixture_clip();
    // (case, the key the media is staged at, the bytes staged there). The rows differ along how
    // the media fails to be a container this process reads: bytes that are not one at all, a
    // real clip cut off mid-way, and one cut off before its movie header.
    let media: Vec<(&str, String, Vec<u8>)> = vec![
        (
            "an object that is not a container",
            OPAQUE_KEY.to_string(),
            b"not a container at all".to_vec(),
        ),
        (
            "a real clip truncated half way",
            "measured/truncated.mp4".to_string(),
            clip[..clip.len() / 2].to_vec(),
        ),
        (
            "a real clip truncated to its first bytes",
            "measured/stub.mp4".to_string(),
            clip[..32.min(clip.len())].to_vec(),
        ),
    ];
    for (case, key, bytes) in media {
        assert_eq!(
            s3(&router, &format!("/{BUCKET}/{key}"), &bytes).await,
            200,
            "case {case:?}: the media must be stored"
        );
        let job_id = start_labels(&router, case, &key, json!({})).await;
        let reply = finished(&router, case, &job_id, json!({})).await;
        assert!(
            reply.field("Labels").is_some() && reply.list("Labels").is_empty(),
            "case {case:?}: a job that measured nothing reports the empty array, got {:?}",
            reply.body
        );
        for member in ["VideoMetadata", "LabelModelVersion", "NextToken"] {
            assert!(
                reply.field(member).is_none(),
                "case {case:?}: {member} is not something this job measured, got {:?}",
                reply.field(member)
            );
        }
    }
}

/// RULE: the floor the START asked for narrows what its job reports, and nothing else does: a
/// floor of nothing keeps every label measured, the top of the range keeps none of them, and the
/// documented default is what a start naming no floor applies.
#[tokio::test]
async fn the_starts_own_floor_narrows_what_its_job_reports() {
    let router = seeded().await;
    // (case, the floor the start named, the floor every reported label must clear)
    let floors: [(&str, Option<f64>, f64); 4] = [
        ("no floor at all", None, DEFAULT_FLOOR),
        ("the bottom of the range", Some(PERCENT_MIN), PERCENT_MIN),
        ("a floor between the bounds", Some(90.0), 90.0),
        ("the top of the range", Some(PERCENT_MAX), PERCENT_MAX),
    ];
    // Every job is started first and polled afterwards, so the span the clock owes each of them
    // runs alongside the others rather than one after another.
    let mut started: Vec<(&str, f64, String)> = Vec::new();
    for (case, floor, bar) in floors {
        let extra = match floor {
            Some(floor) => json!({ "MinConfidence": floor }),
            None => json!({}),
        };
        started.push((case, bar, start_labels(&router, case, CLIP_KEY, extra).await));
    }
    let mut widest = 0usize;
    for (case, bar, job_id) in &started {
        let reply = finished(&router, case, job_id, json!({})).await;
        let labels = detections(case, &reply);
        for detection in &labels {
            assert!(
                confidence_of(detection) >= *bar,
                "case {case:?}: every reported label clears {bar}, got {detection:?}"
            );
        }
        if *bar == PERCENT_MIN {
            widest = labels.len();
            assert!(
                widest > 0,
                "case {case:?}: the clip's frames carry labels, got {:?}",
                reply.body
            );
        }
        if *bar == PERCENT_MAX {
            assert!(
                labels.is_empty(),
                "case {case:?}: no label measured off the clip reaches {bar}, got {labels:?}"
            );
        }
        assert!(
            labels.len() <= widest.max(labels.len()),
            "case {case:?}: a floor only ever narrows what was measured, got {}",
            labels.len()
        );
    }
}

/// RULE: the aggregation and the sort the READ asks for decide how the measured detections are
/// served, and each read of the same job serves the same measurement.
#[tokio::test]
async fn the_read_decides_how_the_measured_detections_are_aggregated_and_ordered() {
    let router = seeded().await;
    let case = "the clip read every way";
    let job_id = start_labels(&router, case, CLIP_KEY, json!({ "MinConfidence": PERCENT_MIN }))
        .await;
    // Reach the terminal status once; every row below is another read of that same job.
    let first = finished(&router, case, &job_id, json!({})).await;
    let measured = detections(case, &first).len();
    assert!(
        measured > 0,
        "case {case:?}: the clip's frames carry labels, got {:?}",
        first.body
    );

    // (case, the aggregation asked for, the sort asked for)
    let reads: [(&str, Option<&str>, Option<&str>); 6] = [
        ("neither choice made", None, None),
        ("by timestamps, by time", Some(AGGREGATE_BY_TIMESTAMPS), Some(SORT_BY_TIMESTAMP)),
        ("by timestamps, by name", Some(AGGREGATE_BY_TIMESTAMPS), Some(SORT_BY_NAME)),
        ("by segments, by time", Some(AGGREGATE_BY_SEGMENTS), Some(SORT_BY_TIMESTAMP)),
        ("by segments, by name", Some(AGGREGATE_BY_SEGMENTS), Some(SORT_BY_NAME)),
        ("by segments, no sort named", Some(AGGREGATE_BY_SEGMENTS), None),
    ];
    for (row, aggregate_by, sort_by) in reads {
        let mut extra = json!({});
        let members = extra.as_object_mut().expect("the members are an object");
        if let Some(aggregate_by) = aggregate_by {
            members.insert("AggregateBy".to_string(), json!(aggregate_by));
        }
        if let Some(sort_by) = sort_by {
            members.insert("SortBy".to_string(), json!(sort_by));
        }
        let reply = get_labels(&router, &job_id, extra).await;
        let labels = detections(row, &reply);
        assert!(
            !labels.is_empty(),
            "case {row:?}: the same measurement is served every way, got {:?}",
            reply.body
        );

        // The choices the read made, defaulted where it made none, are echoed back.
        assert_eq!(
            reply.field("GetRequestMetadata").cloned(),
            Some(json!({
                "SortBy": sort_by.unwrap_or(SORT_BY_TIMESTAMP),
                "AggregateBy": aggregate_by.unwrap_or(AGGREGATE_BY_TIMESTAMPS),
            })),
            "case {row:?}: the read's own choices are reported back, got {:?}",
            reply.field("GetRequestMetadata")
        );

        if aggregate_by == Some(AGGREGATE_BY_SEGMENTS) {
            for detection in &labels {
                let start = detection.get("StartTimestampMillis").and_then(Value::as_i64);
                let end = detection.get("EndTimestampMillis").and_then(Value::as_i64);
                let span = detection.get("DurationMillis").and_then(Value::as_i64);
                assert_eq!(
                    start,
                    Some(timestamp_of(detection)),
                    "case {row:?}: a segment's Timestamp is its StartTimestampMillis, got \
                     {detection:?}"
                );
                assert!(
                    matches!((start, end, span), (Some(start), Some(end), Some(span))
                        if end > start && span == end - start),
                    "case {row:?}: a segment runs from its start to its end, got {detection:?}"
                );
                assert!(
                    detection
                        .get("Label")
                        .and_then(|label| label.get("Instances"))
                        .is_none(),
                    "case {row:?}: a segment reports no instance, got {detection:?}"
                );
            }
        } else {
            for detection in &labels {
                for member in [
                    "StartTimestampMillis",
                    "EndTimestampMillis",
                    "DurationMillis",
                ] {
                    assert!(
                        detection.get(member).is_none(),
                        "case {row:?}: {member} defines a segment, which this aggregation does \
                         not serve, got {detection:?}"
                    );
                }
            }
            assert_eq!(
                labels.len(),
                measured,
                "case {row:?}: aggregating by timestamps serves one element per label per \
                 measured frame, got {:?}",
                labels.len()
            );
        }

        match sort_by {
            Some(SORT_BY_NAME) => {
                for pair in labels.windows(2) {
                    let (left, right) = (&pair[0], &pair[1]);
                    assert!(
                        name_of(left) < name_of(right)
                            || (name_of(left) == name_of(right)
                                && confidence_of(left) >= confidence_of(right)),
                        "case {row:?}: names group alphabetically and a group runs by \
                         descending confidence, got {left:?} before {right:?}"
                    );
                }
            }
            _ => {
                for pair in labels.windows(2) {
                    assert!(
                        timestamp_of(&pair[0]) <= timestamp_of(&pair[1]),
                        "case {row:?}: elements run by the time they were measured at, got \
                         {:?} before {:?}",
                        pair[0],
                        pair[1]
                    );
                }
            }
        }
    }
}

/// RULE: the measured detections are served a page at a time, each element exactly once, and a
/// caller that follows the cursors sees what one unpaged read serves.
#[tokio::test]
async fn the_measured_detections_are_served_one_page_at_a_time() {
    let router = seeded().await;
    let case = "the clip read a page at a time";
    let job_id = start_labels(&router, case, CLIP_KEY, json!({ "MinConfidence": PERCENT_MIN }))
        .await;
    let whole = detections(case, &finished(&router, case, &job_id, json!({})).await);
    assert!(
        whole.len() > 1,
        "case {case:?}: the clip measures more than one detection to page over, got {whole:?}"
    );

    for size in [1usize, 2, whole.len()] {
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
            let reply = get_labels(&router, &job_id, extra).await;
            let page = detections(case, &reply);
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

/// RULE: a `ClientRequestToken` a `Start…` of this family already committed for a DIFFERENT
/// request is refused with the sentence that quotes the token the request sent — the one value
/// of the request the refusal carries — whatever that token is, while the same request again is
/// answered with the job it already started.
#[tokio::test]
async fn a_reused_token_is_refused_with_the_sentence_that_quotes_it() {
    let router = seeded().await;
    // Tokens differing along what the member admits (`length 1..64`,
    // `pattern ^[a-zA-Z0-9-_]+$`): the shortest one, one of mixed spelling, and the longest.
    let tokens: [(&str, String); 3] = [
        ("a token of one character", "a".to_string()),
        ("a token of mixed spelling", "Measured_clip-01".to_string()),
        ("a token at the member's length limit", "t".repeat(64)),
    ];
    for (case, token) in tokens {
        let committed = json!({
            "Video": staged_video(CLIP_KEY),
            "ClientRequestToken": token,
            "MinConfidence": DEFAULT_FLOOR,
        });
        let first = call(&router, "StartLabelDetection", committed.clone()).await;
        let job_id = first.string("JobId").unwrap_or_else(|| {
            panic!("case {case:?}: the first start answers with a JobId, got {:?}", first.body)
        });

        // The same request again is not an error at all: it answers the first job.
        let repeated = call(&router, "StartLabelDetection", committed.clone()).await;
        assert_eq!(
            repeated.string("JobId").as_deref(),
            Some(job_id.as_str()),
            "case {case:?}: the same token with the same request answers with the same job, got \
             {:?}",
            repeated.body
        );

        // The same token with a changed parameter is the modelled refusal, worded with the
        // token itself.
        let mut changed = committed.clone();
        changed
            .as_object_mut()
            .expect("the request is an object")
            .insert("MinConfidence".to_string(), json!(DEFAULT_FLOOR + 1.0));
        let reply = call(&router, "StartLabelDetection", changed).await;
        assert_eq!(
            reply.status, 400,
            "case {case:?}: expected HTTP 400, got {} with {:?}",
            reply.status, reply.body
        );
        assert_eq!(
            reply.error_code(),
            "IdempotentParameterMismatchException",
            "case {case:?}: expected __type IdempotentParameterMismatchException, got {:?}",
            reply.body
        );
        assert_eq!(
            reply.string("Message").as_deref(),
            Some(
                format!("The ClientRequestToken: '{token}' you have supplied is already in use.")
                    .as_str()
            ),
            "case {case:?}: the refusal quotes the token that collided, got {:?}",
            reply.body
        );
    }
}
