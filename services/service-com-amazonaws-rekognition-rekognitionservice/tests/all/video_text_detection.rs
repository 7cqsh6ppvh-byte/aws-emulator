// SPDX-License-Identifier: CC0-1.0

//! End-to-end coverage of STARTING and REPORTING a stored-video TEXT analysis over the wire
//! (`awsJson1_1`, `POST /` with `X-Amz-Target: RekognitionService.StartTextDetection` /
//! `.GetTextDetection`), dispatched through the same [`MultiServiceRouter`] the production
//! emulator mounts, with this service and the emulator's own Amazon S3 on ONE engine — the
//! video an analysis runs on is always an object of the object store
//! (`smithy_query(query="shape",shape="Video")` models `S3Object` as its only member).
//!
//! THE RULE UNDER TEST, in two halves, each the stored-video family's one rule applied to this
//! analysis:
//!
//! * a `Start…` operation records a stored-video analysis JOB. It establishes that the object
//!   store serves the video the request names, mints a `JobId`, persists the request — the
//!   video, the tag, the channel and the members that configure ITS analysis, which here are
//!   the word filter and the regions of the frame the analysis is narrowed to — under it, and
//!   answers with that identifier; a `ClientRequestToken` makes the start idempotent, so the
//!   same token with the same request answers with the SAME job and the same token with a
//!   request that differs in any other input member is refused; a video it cannot reach is
//!   refused with the modelled error for the reason.
//! * a `Get…` operation REPORTS the job its own `Start…` recorded under the `JobId` it is
//!   given: the status the clock owes that job, the job's recorded identity, what the start
//!   measured off the media, and the analysis's results one page at a time. It writes NOTHING.
//!   An identifier naming no job of THAT analysis — never minted, or minted by another analysis
//!   of the family — is refused with `ResourceNotFoundException`, and a `NextToken` no page of
//!   that analysis minted with `InvalidPaginationTokenException`.
//!
//! Each test asserts that rule over a TABLE whose rows differ along what the rule generalises
//! over: which object the video names (bucket, key, prefix depth, extension, and whether its
//! bytes are a container this process reads), which filter members the start states and at what
//! values, how many regions of interest it names and whether each is a box or a polygon, which
//! optional members each call carries, how many results a page is cut from, which member a
//! reused token differs in, how an identifier fails to name a job, how a pagination token fails
//! to name a position, and how an unreachable video is unreachable.
//!
//! WHAT A FINISHED JOB REPORTS: which words a frame shows, and which lines they belong to, is
//! the text-detection model's reading of the pictures and no such model runs in this process,
//! so a finished job reports its text array EMPTY rather than a detection nothing measured, and
//! `TextModelVersion` stays absent. What IS measured off the media are its own properties, so a
//! job over a real MP4 reports the clip's own codec, container, geometry, rate and span, and a
//! job over bytes that are not a container at all reports no `VideoMetadata` at all. The tests
//! assert exactly that, so a later change that invents any of them is a failure.
//!
//! The one thing the clock owes a job — its transition to the terminal status — is waited for as
//! a CONDITION: a job is polled until it reports that status, under a deadline generous enough
//! that a loaded host still reaches it, and nothing here asserts on elapsed time.

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_rekognition_rekognitionservice::state;
use service_com_amazonaws_rekognition_rekognitionservice::state::video_report::MAX_RESULTS_PAGE_SIZE;
use smithy_server_runtime::MultiServiceRouter;

// The router harness with the object store mounted, the dispatch helpers and the reduced reply
// come from the suites that already own them rather than being built again here.
use crate::face_collections::{call, Reply};
use crate::face_detection::{harness_with_object_store_on_engine, s3};

/// The bucket the videos of this suite live in, and one the store never holds.
const BUCKET: &str = "rekognition-text-videos";
const ABSENT_BUCKET: &str = "rekognition-text-videos-missing";

/// The key the fixture clip is staged at: a real H.264 MP4, encoded by this suite, which is the
/// media whose properties the analysis measures.
const CLIP_KEY: &str = "readings/2026/03/clip.mp4";

/// The keys the OPAQUE objects are staged at — bytes that are not a container at all — one per
/// remaining container extension `Video` documents as supported ("the supported file formats are
/// .mp4, .mov and .avi", `smithy_query(query="shape",shape="Video")`), because a key is a key
/// whatever it looks like.
const OPAQUE_KEYS: &[&str] = &["not-a-video.mov", "archive/not-a-video.avi"];

/// The fixture clip's own geometry, length and rate — what `VideoMetadata` must report back.
const CLIP_WIDTH: u32 = 64;
const CLIP_HEIGHT: u32 = 64;
const CLIP_FRAMES: u32 = 4;
const CLIP_RATE: u32 = 4;

/// The codec and the container the fixture is: the compression its track declares, and the brand
/// its file declares. `Format` is "MP4, MOV and AVI"
/// (`smithy_query(query="shape",shape="VideoMetadata")`).
const CLIP_CODEC: &str = "h264";
const CLIP_FORMAT: &str = "MP4";

/// The analysis a text-detection job is recorded under, and one of the family's others.
const TEXT_ANALYSIS: &str = "StartTextDetection";
const LABEL_ANALYSIS: &str = "StartLabelDetection";

/// The most regions of interest a start may name: `RegionsOfInterest` is `length 0..10`
/// (`smithy_query(query="shape",shape="StartTextDetectionFilters")`), so an empty list and ten
/// regions are its two published bounds.
const MAX_REGIONS_OF_INTEREST: usize = 10;

/// The wording a `NextToken` this service's pages did not mint is refused with. Fixed text for
/// the class: no part of it comes from the request.
const INVALID_PAGINATION_TOKEN_MESSAGE: &str = "Invalid pagination token";

/// The wording a `JobId` naming no job of the asked analysis is refused with. Fixed text for the
/// class too: no part of it comes from the request, so the sentence is the same for every way an
/// identifier can fail to name a job of the analysis.
const VIDEO_JOB_NOT_FOUND_MESSAGE: &str = "Could not find JobId";

/// The wording AWS answers an object it could not read the metadata of with. Fixed text for the
/// class.
const UNREADABLE_OBJECT_MESSAGE: &str =
    "Unable to get object metadata from S3. Check object key, region and/or access permissions.";

/// The wording each way of naming the video INCOMPLETELY is refused with: one sentence per
/// condition, each naming the half of the reference that is missing.
const MISSING_VIDEO_LOCATION_MESSAGE: &str = "S3 location of input video file not specified.";
const MISSING_BUCKET_MESSAGE: &str =
    "The bucket name parameter must be specified when requesting an object's metadata";
const MISSING_KEY_MESSAGE: &str =
    "The key parameter must be specified when requesting an object's metadata";

/// How long a job is given to reach its terminal status, and how often it is looked at while it
/// has not. The deadline is generous — far beyond the span the store owes the transition at —
/// because what is waited for is the CONDITION and not an elapsed time.
const SETTLE_DEADLINE: Duration = Duration::from_secs(120);
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// The wording a reused `ClientRequestToken` that names a different request is refused with by a
/// `Start…` of this family: fixed text QUOTING the token the request sent.
fn idempotent_mismatch_message(token: &str) -> String {
    format!("The ClientRequestToken: '{token}' you have supplied is already in use.")
}

/// A notification channel whose two required members satisfy the patterns the model puts on them
/// (`smithy_query(query="shape",shape="NotificationChannel")`).
fn channel(topic: &str) -> Value {
    json!({
        "SNSTopicArn": format!("arn:aws:sns:us-east-1:{}:{topic}", engine::emulator_account_id()),
        "RoleArn": format!(
            "arn:aws:iam::{}:role/AmazonRekognitionVideoRole",
            engine::emulator_account_id()
        ),
    })
}

/// One fixture picture: a flat field with a bright bar whose place follows `index`, so two
/// pictures of the clip differ.
fn fixture_picture(index: u32) -> Vec<u8> {
    let mut rgb = vec![30u8; (CLIP_WIDTH * CLIP_HEIGHT * 3) as usize];
    let column = (index * 7) % CLIP_WIDTH;
    for row in 0..CLIP_HEIGHT {
        for offset in 0..5u32 {
            let x = (column + offset) % CLIP_WIDTH;
            let at = ((row * CLIP_WIDTH + x) * 3) as usize;
            if let Some(pixel) = rgb.get_mut(at..at + 3) {
                pixel.copy_from_slice(&[220, 220, 220]);
            }
        }
    }
    rgb
}

/// The fixture clip: [`CLIP_FRAMES`] coded pictures of [`CLIP_WIDTH`] by [`CLIP_HEIGHT`], shown
/// [`CLIP_RATE`] times a second, in an MP4 file — a real H.264 video, encoded with the same codec
/// this emulator reads and framed by the workspace's one H.264/MP4 seam, so every assertion about
/// the media compares the service's answer against the clip this test built.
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

/// The emulator with the fixture clip and the opaque objects staged in [`BUCKET`].
async fn seeded() -> MultiServiceRouter {
    let (router, _) = seeded_on_engine().await;
    router
}

/// The same emulator, with the engine it is mounted on handed back beside it: what a start
/// PERSISTED about its own analysis is read back from the job store itself, because the members
/// that configure the analysis are not what a report answers with.
async fn seeded_on_engine() -> (MultiServiceRouter, std::sync::Arc<engine::InMemoryEngine>) {
    let (router, engine) = harness_with_object_store_on_engine();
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
    for key in OPAQUE_KEYS {
        assert_eq!(
            s3(&router, &format!("/{BUCKET}/{key}"), b"not a container at all").await,
            200,
            "the opaque object {key:?} must be stored"
        );
    }
    (router, engine)
}

/// `Video` naming the staged object `key`.
fn staged_video(key: &str) -> Value {
    json!({ "S3Object": { "Bucket": BUCKET, "Name": key } })
}

async fn start_text(router: &MultiServiceRouter, body: Value) -> Reply {
    call(router, TEXT_ANALYSIS, body).await
}

async fn get_text(router: &MultiServiceRouter, body: Value) -> Reply {
    call(router, "GetTextDetection", body).await
}

/// The `JobId` a start that was carried out answers with.
fn job_id_of(case: &str, reply: &Reply) -> String {
    assert_eq!(
        reply.status, 200,
        "case {case:?}: the start must be carried out, got {} with {:?}",
        reply.status, reply.body
    );
    reply.string("JobId").unwrap_or_else(|| {
        panic!("case {case:?}: a start answers with a JobId, got {:?}", reply.body)
    })
}

/// What every refusal must carry: the status, the envelope's `__type`, the body's own `Code` and
/// the class's wording.
fn assert_refusal(case: &str, reply: &Reply, code: &str, message: &str) {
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
}

/// Read the job `body` names until it reports its terminal status, or until [`SETTLE_DEADLINE`]
/// has passed without it doing so.
async fn poll_until_succeeded(router: &MultiServiceRouter, case: &str, body: &Value) -> Reply {
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let reply = get_text(router, body.clone()).await;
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
            reply.field("TextDetections").is_none(),
            "case {case:?}: an analysis that is still running reports no results, got {:?}",
            reply.body
        );
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the job must reach SUCCEEDED, last answer {:?}",
            reply.body
        );
        // The poll waits for the CONDITION; the interval is only how often it looks again, which
        // is a sleep inside a poll loop and not a wait for an elapsed time.
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// One value as the job RECORDS it: the member's own type is `Float`, so the record holds the
/// value the request stated at that precision.
fn stated(value: f64) -> String {
    (value as f32).to_string()
}

/// `Filters.WordFilter` as a request states it, and the stated members the job records for it:
/// one per leaf the request named, in the order the record holds them. A leaf the request left
/// out is left off the record, so it is not stated here either.
fn word_filter(
    min_confidence: Option<f64>,
    min_bounding_box_height: Option<f64>,
    min_bounding_box_width: Option<f64>,
) -> (Value, Vec<(String, String)>) {
    let mut filter = serde_json::Map::new();
    let mut members = Vec::new();
    for (leaf, value) in [
        ("MinConfidence", min_confidence),
        ("MinBoundingBoxHeight", min_bounding_box_height),
        ("MinBoundingBoxWidth", min_bounding_box_width),
    ] {
        if let Some(value) = value {
            filter.insert(leaf.to_string(), json!(value));
            members.push((format!("Filters.WordFilter.{leaf}"), stated(value)));
        }
    }
    (Value::Object(filter), members)
}

/// One region of interest named by its BOUNDING BOX — `[Width, Height, Left, Top]` — as a request
/// states it, and the stated members the job records for it at `position` in the list.
fn boxed_region(position: usize, geometry: [f64; 4]) -> (Value, Vec<(String, String)>) {
    let [width, height, left, top] = geometry;
    let at = format!("Filters.RegionsOfInterest.{position}");
    (
        json!({ "BoundingBox": { "Width": width, "Height": height, "Left": left, "Top": top } }),
        vec![
            (format!("{at}.BoundingBox.Width"), stated(width)),
            (format!("{at}.BoundingBox.Height"), stated(height)),
            (format!("{at}.BoundingBox.Left"), stated(left)),
            (format!("{at}.BoundingBox.Top"), stated(top)),
        ],
    )
}

/// One region of interest named by its POLYGON, as a request states it, and the stated members the
/// job records for it at `position`. A region that names no box leaves those leaves off the
/// record, so a polygon region records only its own points.
fn polygon_region(position: usize, points: &[(f64, f64)]) -> (Value, Vec<(String, String)>) {
    let at = format!("Filters.RegionsOfInterest.{position}");
    let mut members = Vec::new();
    for (index, (x, y)) in points.iter().enumerate() {
        members.push((format!("{at}.Polygon.{}.X", index + 1), stated(*x)));
        members.push((format!("{at}.Polygon.{}.Y", index + 1), stated(*y)));
    }
    (
        json!({
            "Polygon": points
                .iter()
                .map(|(x, y)| json!({ "X": x, "Y": y }))
                .collect::<Vec<Value>>(),
        }),
        members,
    )
}

/// `Filters` holding `word` and `regions`, and every stated member the job records for it, in the
/// order the record holds them: the word filter's leaves first, then the regions, region by
/// region. A half the caller states nothing for is left out of the request.
fn filters(
    word: (Value, Vec<(String, String)>),
    regions: Vec<(Value, Vec<(String, String)>)>,
) -> (Value, Vec<(String, String)>) {
    let (word_filter, mut members) = word;
    let mut stated_filters = serde_json::Map::new();
    if let Some(filter) = word_filter.as_object().filter(|filter| !filter.is_empty()) {
        stated_filters.insert("WordFilter".to_string(), Value::Object(filter.clone()));
    }
    if !regions.is_empty() {
        let mut stated_regions = Vec::new();
        for (region, region_members) in regions {
            stated_regions.push(region);
            members.extend(region_members);
        }
        stated_filters.insert(
            "RegionsOfInterest".to_string(),
            Value::Array(stated_regions),
        );
    }
    (Value::Object(stated_filters), members)
}

/// One row of the start-and-report table: the video the job runs on, the filters the start states
/// and what it must therefore persist, the other members the start carries, and the page the read
/// asks for.
struct ReportCase {
    case: &'static str,
    key: String,
    filters: Option<Value>,
    expected: Vec<(String, String)>,
    job_tag: Option<&'static str>,
    channel_topic: Option<&'static str>,
    max_results: Option<i64>,
    /// Whether the media is a container this process reads, which is what decides whether the
    /// job measured the media's own properties at all.
    measured_container: bool,
}

/// The table every row of the start-and-report test is one of.
fn report_cases() -> Vec<ReportCase> {
    let ten_regions: Vec<(Value, Vec<(String, String)>)> = (0..MAX_REGIONS_OF_INTEREST)
        .map(|index| {
            let step = index as f64 / 100.0;
            boxed_region(index + 1, [0.5, 0.25, step, step])
        })
        .collect();
    let (ten_filters, ten_expected) = filters(word_filter(None, None, None), ten_regions);
    let (full_word_filter, full_word_expected) =
        filters(word_filter(Some(0.0), Some(0.0), Some(1.0)), Vec::new());
    let (region_filters, region_expected) = filters(
        word_filter(Some(95.5), None, None),
        vec![boxed_region(1, [0.5, 0.25, 0.125, 0.75])],
    );
    let (mixed_filters, mixed_expected) = filters(
        word_filter(Some(80.0), Some(0.0625), None),
        vec![
            boxed_region(1, [1.0, 1.0, 0.0, 0.0]),
            polygon_region(2, &[(0.0, 0.0), (0.5, 0.25), (0.75, 1.0)]),
        ],
    );

    vec![
        ReportCase {
            case: "no Filters member and no optional member on either call",
            key: OPAQUE_KEYS[0].to_string(),
            filters: None,
            expected: Vec::new(),
            job_tag: None,
            channel_topic: None,
            max_results: None,
            measured_container: false,
        },
        ReportCase {
            case: "the empty region list the model admits, which states no region",
            key: OPAQUE_KEYS[1].to_string(),
            filters: Some(json!({ "RegionsOfInterest": [] })),
            expected: Vec::new(),
            job_tag: Some("archive.text:2026+03"),
            channel_topic: None,
            max_results: Some(1),
            measured_container: false,
        },
        ReportCase {
            case: "every word-filter member, each at a bound its own range admits",
            key: CLIP_KEY.to_string(),
            filters: Some(full_word_filter),
            expected: full_word_expected,
            job_tag: None,
            channel_topic: Some("AmazonRekognitionText"),
            max_results: Some(i64::try_from(MAX_RESULTS_PAGE_SIZE).expect("the ceiling is small")),
            measured_container: true,
        },
        ReportCase {
            case: "a fractional confidence floor and one region named by its box",
            key: OPAQUE_KEYS[0].to_string(),
            filters: Some(region_filters),
            expected: region_expected,
            job_tag: Some("nightly-text"),
            channel_topic: Some("AmazonRekognitionArchive"),
            max_results: Some(500),
            measured_container: false,
        },
        ReportCase {
            case: "two regions, the second named by a polygon rather than a box",
            key: CLIP_KEY.to_string(),
            filters: Some(mixed_filters),
            expected: mixed_expected,
            job_tag: Some("mixed-regions"),
            channel_topic: None,
            max_results: None,
            measured_container: true,
        },
        ReportCase {
            case: "the most regions of interest the model admits",
            key: OPAQUE_KEYS[1].to_string(),
            filters: Some(ten_filters),
            expected: ten_expected,
            job_tag: None,
            channel_topic: None,
            max_results: Some(10),
            measured_container: false,
        },
    ]
}

/// A job a `StartTextDetection` call recorded is reported under the identifier that call answered
/// with: its status as the clock owes it, the video and the tag it was started with, what the
/// start measured off the media, and — once it is finished — its results.
#[tokio::test]
async fn a_started_text_detection_job_is_reported_until_it_is_finished() {
    let (router, engine) = seeded_on_engine().await;
    let cases = report_cases();

    // Every job is started first and read afterwards, so the jobs of the whole table run their
    // span together rather than one after another.
    let mut started = Vec::new();
    for case in &cases {
        let mut start = json!({ "Video": staged_video(&case.key) });
        if let Some(filters) = &case.filters {
            start["Filters"] = filters.clone();
        }
        if let Some(tag) = case.job_tag {
            start["JobTag"] = json!(tag);
        }
        if let Some(topic) = case.channel_topic {
            start["NotificationChannel"] = channel(topic);
        }
        let reply = start_text(&router, start).await;
        started.push(job_id_of(case.case, &reply));
    }

    // Two starts are two jobs, whatever they were asked for: an identifier is minted per start.
    let distinct: std::collections::BTreeSet<&String> = started.iter().collect();
    assert_eq!(
        distinct.len(),
        started.len(),
        "each start mints its own job identifier, got {started:?}"
    );

    // What the start PERSISTED about its own analysis: every filter member the request stated, by
    // its modelled member name, and nothing where the request stated none.
    let store = state::service_state(&*engine).expect("the service's own store on this engine");
    for (case, job_id) in cases.iter().zip(&started) {
        let held = store.lock();
        let job = held
            .video_jobs
            .get(job_id)
            .unwrap_or_else(|| panic!("case {:?}: the start must have recorded a job", case.case));
        assert_eq!(
            job.analysis, TEXT_ANALYSIS,
            "case {:?}: expected the job of this analysis, got {:?}",
            case.case, job.analysis
        );
        assert_eq!(
            job.parameters, case.expected,
            "case {:?}: expected the analysis's members as the request stated them, got {:?}",
            case.case, job.parameters
        );
        assert_eq!(
            job.notification_channel.is_some(),
            case.channel_topic.is_some(),
            "case {:?}: expected the channel the start carried, got {:?}",
            case.case,
            job.notification_channel
        );
    }

    for (case, job_id) in cases.iter().zip(&started) {
        let mut read = json!({ "JobId": job_id });
        if let Some(max_results) = case.max_results {
            read["MaxResults"] = json!(max_results);
        }

        let finished = poll_until_succeeded(&router, case.case, &read).await;

        assert_eq!(
            finished.string("JobId").as_deref(),
            Some(job_id.as_str()),
            "case {:?}: a job is reported under the identifier its start answered with, got {:?}",
            case.case,
            finished.body
        );
        assert_eq!(
            finished.field("Video"),
            Some(&staged_video(&case.key)),
            "case {:?}: expected the video the job runs on, got {:?}",
            case.case,
            finished.field("Video")
        );
        assert_eq!(
            finished.string("JobTag").as_deref(),
            case.job_tag,
            "case {:?}: expected the tag the start carried, got {:?}",
            case.case,
            finished.string("JobTag")
        );

        // The results of a finished analysis: an EMPTY array, because no text-detection model
        // runs in this process, and no cursor into results there are none of.
        let detections = finished.list("TextDetections");
        assert!(
            finished.field("TextDetections").is_some() && detections.is_empty(),
            "case {:?}: a finished analysis reports an empty text array, got {:?}",
            case.case,
            finished.field("TextDetections")
        );
        for member in ["NextToken", "TextModelVersion", "StatusMessage"] {
            assert!(
                finished.field(member).is_none(),
                "case {:?}: {member} is not something this analysis measured, got {:?}",
                case.case,
                finished.field(member)
            );
        }

        // What the start measured off the media: the clip's own properties for a container this
        // process reads, and nothing at all for bytes that are not one.
        let metadata = finished.field("VideoMetadata").cloned();
        if case.measured_container {
            let measured = metadata.clone().unwrap_or(Value::Null);
            for (member, expected) in [
                ("Codec", json!(CLIP_CODEC)),
                ("Format", json!(CLIP_FORMAT)),
                ("FrameWidth", json!(CLIP_WIDTH)),
                ("FrameHeight", json!(CLIP_HEIGHT)),
                (
                    "DurationMillis",
                    json!(i64::from(CLIP_FRAMES) * 1000 / i64::from(CLIP_RATE)),
                ),
            ] {
                assert_eq!(
                    measured.get(member),
                    Some(&expected),
                    "case {:?}: expected the clip's own measured {member}, got {measured:?}",
                    case.case
                );
            }
            let rate = measured
                .get("FrameRate")
                .and_then(Value::as_f64)
                .unwrap_or_default();
            assert!(
                (rate - f64::from(CLIP_RATE)).abs() < 0.01,
                "case {:?}: expected the rate the clip shows its pictures at, {CLIP_RATE}, got \
                 {rate}",
                case.case
            );
            assert!(
                measured.get("ColorRange").is_none(),
                "case {:?}: the range of luminance values is not something read off the clip, \
                 got {measured:?}",
                case.case
            );
        } else {
            assert!(
                metadata.is_none(),
                "case {:?}: bytes that are not a container measured no property of a video, got \
                 {metadata:?}",
                case.case
            );
        }

        // Reporting a job is a READ: the same request again answers exactly the same.
        let again = get_text(&router, read.clone()).await;
        assert_eq!(
            again.body, finished.body,
            "case {:?}: reading a job must not change what a later caller sees, got {:?} then \
             {:?}",
            case.case, finished.body, again.body
        );
    }
}

/// An identifier naming no text-detection job is refused: one this service never minted, one it
/// minted for another analysis of the family, and one that is a minted identifier changed.
#[tokio::test]
async fn an_identifier_that_names_no_text_detection_job_is_refused() {
    let router = seeded().await;
    let text_job = job_id_of(
        "the setup",
        &start_text(&router, json!({ "Video": staged_video(CLIP_KEY) })).await,
    );
    let label_job = job_id_of(
        "the setup",
        &call(
            &router,
            LABEL_ANALYSIS,
            json!({ "Video": staged_video(OPAQUE_KEYS[0]) }),
        )
        .await,
    );
    let shortened = text_job[..text_job.len() - 1].to_string();

    let cases = [
        (
            "an identifier this service never minted",
            "0123456789abcdef".to_string(),
        ),
        ("the shortest identifier the model admits", "j".to_string()),
        ("the longest identifier the model admits", "a".repeat(64)),
        ("a job of another analysis of the family", label_job),
        (
            "this analysis's own identifier with its last character dropped",
            shortened.clone(),
        ),
        (
            "this analysis's own identifier with a character changed",
            format!("{shortened}z"),
        ),
    ];

    for (case, job_id) in &cases {
        let reply = get_text(&router, json!({ "JobId": job_id })).await;
        assert_refusal(
            case,
            &reply,
            "ResourceNotFoundException",
            VIDEO_JOB_NOT_FOUND_MESSAGE,
        );
    }

    // The job this analysis DID start is still reported, so the refusals above are about the
    // identifier and not about the store.
    let reply = get_text(&router, json!({ "JobId": &text_job })).await;
    assert_eq!(
        reply.status, 200,
        "the job this analysis started is still reported, got {} with {:?}",
        reply.status, reply.body
    );
}

/// A `NextToken` no page of this analysis minted names no position in its results, whatever it
/// looks like; a request that carries none, or carries the empty token the model admits, asks for
/// the first page.
#[tokio::test]
async fn a_pagination_token_this_analysis_did_not_mint_is_refused() {
    let router = seeded().await;
    let job_id = job_id_of(
        "the setup",
        &start_text(&router, json!({ "Video": staged_video(CLIP_KEY) })).await,
    );

    let refused = [
        (
            "a string that is not a cursor at all",
            "not-a-cursor".to_string(),
        ),
        ("hex that decodes to no scope", ::hex::encode("0")),
        (
            "a cursor of another paginated list of this service",
            state::encode_cursor(state::FACES_CURSOR_SCOPE, "0"),
        ),
        (
            "a cursor of another analysis of the family",
            state::encode_cursor(LABEL_ANALYSIS, "0"),
        ),
        (
            "a cursor of this analysis naming no position",
            state::encode_cursor(TEXT_ANALYSIS, "not-a-position"),
        ),
    ];
    for (case, token) in &refused {
        let reply = get_text(&router, json!({ "JobId": &job_id, "NextToken": token })).await;
        assert_refusal(
            case,
            &reply,
            "InvalidPaginationTokenException",
            INVALID_PAGINATION_TOKEN_MESSAGE,
        );
    }

    for (case, body) in [
        ("no token at all", json!({ "JobId": &job_id })),
        (
            "the empty token the model admits",
            json!({ "JobId": &job_id, "NextToken": "" }),
        ),
    ] {
        let reply = get_text(&router, body).await;
        assert_eq!(
            reply.status, 200,
            "case {case:?}: asking for the first page must answer, got {} with {:?}",
            reply.status, reply.body
        );
    }
}

/// One row of the idempotency table: the request a token is reused with, and whether it is the
/// request that token already committed.
struct TokenCase {
    case: &'static str,
    request: Value,
    same_request: bool,
}

/// The request the idempotency table's token committed: a start carrying every member of this
/// analysis — a word filter with two of its leaves, two regions of interest, the tag and the
/// channel — so a row can differ from it in any one of them.
fn committed_request(token: &str) -> Value {
    let (filters, _) = filters(
        word_filter(Some(80.0), Some(0.25), None),
        vec![
            boxed_region(1, [0.5, 0.5, 0.0, 0.0]),
            boxed_region(2, [0.25, 0.125, 0.5, 0.5]),
        ],
    );
    json!({
        "Video": staged_video(CLIP_KEY),
        "Filters": filters,
        "JobTag": "committed-text",
        "NotificationChannel": channel("AmazonRekognitionText"),
        "ClientRequestToken": token,
    })
}

/// A `ClientRequestToken` makes the start idempotent: "if you use the same token with multiple
/// StartTextDetection requests, the same JobId is returned", and the same token naming a request
/// that differs in any other input member — a filter member among them — is refused.
#[tokio::test]
async fn a_reused_client_request_token_answers_with_the_same_job() {
    let router = seeded().await;
    let token = "text-start-token";
    let committed = committed_request(token);

    let first = start_text(&router, committed.clone()).await;
    let job_id = job_id_of("the first start", &first);

    let differing = |change: fn(&mut Value)| {
        let mut body = committed.clone();
        change(&mut body);
        body
    };
    let cases = [
        TokenCase {
            case: "the very same request again",
            request: committed.clone(),
            same_request: true,
        },
        TokenCase {
            case: "a different video object",
            request: differing(|body| body["Video"] = staged_video(OPAQUE_KEYS[0])),
            same_request: false,
        },
        TokenCase {
            case: "a different confidence floor on the word filter",
            request: differing(|body| body["Filters"]["WordFilter"]["MinConfidence"] = json!(81.0)),
            same_request: false,
        },
        TokenCase {
            case: "a word-filter member dropped",
            request: differing(|body| {
                body["Filters"]["WordFilter"]
                    .as_object_mut()
                    .expect("an object")
                    .remove("MinBoundingBoxHeight");
            }),
            same_request: false,
        },
        TokenCase {
            case: "a word-filter member added",
            request: differing(|body| {
                body["Filters"]["WordFilter"]["MinBoundingBoxWidth"] = json!(0.5)
            }),
            same_request: false,
        },
        TokenCase {
            case: "no word filter at all",
            request: differing(|body| {
                body["Filters"]
                    .as_object_mut()
                    .expect("an object")
                    .remove("WordFilter");
            }),
            same_request: false,
        },
        TokenCase {
            case: "no Filters member at all",
            request: differing(|body| {
                body.as_object_mut().expect("an object").remove("Filters");
            }),
            same_request: false,
        },
        TokenCase {
            case: "one coordinate of one region changed",
            request: differing(|body| {
                body["Filters"]["RegionsOfInterest"][0]["BoundingBox"]["Top"] = json!(0.25)
            }),
            same_request: false,
        },
        TokenCase {
            case: "the same two regions in the other order",
            request: differing(|body| {
                let regions = body["Filters"]["RegionsOfInterest"]
                    .as_array_mut()
                    .expect("a list");
                regions.reverse();
            }),
            same_request: false,
        },
        TokenCase {
            case: "one region dropped",
            request: differing(|body| {
                body["Filters"]["RegionsOfInterest"]
                    .as_array_mut()
                    .expect("a list")
                    .truncate(1);
            }),
            same_request: false,
        },
        TokenCase {
            case: "a region named by a polygon rather than by its box",
            request: differing(|body| {
                body["Filters"]["RegionsOfInterest"][1] =
                    polygon_region(2, &[(0.0, 0.0), (0.5, 0.5)]).0
            }),
            same_request: false,
        },
        TokenCase {
            case: "a different job tag",
            request: differing(|body| body["JobTag"] = json!("other-text")),
            same_request: false,
        },
        TokenCase {
            case: "a different notification channel",
            request: differing(|body| {
                body["NotificationChannel"] = channel("AmazonRekognitionOther")
            }),
            same_request: false,
        },
        TokenCase {
            case: "no notification channel at all",
            request: differing(|body| {
                body.as_object_mut()
                    .expect("an object")
                    .remove("NotificationChannel");
            }),
            same_request: false,
        },
    ];

    for case in &cases {
        let reply = start_text(&router, case.request.clone()).await;
        if case.same_request {
            assert_eq!(
                reply.string("JobId").as_deref(),
                Some(job_id.as_str()),
                "case {:?}: the same token with the same request answers with the same job, got \
                 {:?}",
                case.case,
                reply.body
            );
        } else {
            assert_refusal(
                case.case,
                &reply,
                "IdempotentParameterMismatchException",
                &idempotent_mismatch_message(token),
            );
        }
    }

    // A start under a token of its own is a job of its own: idempotency is about the token, not
    // about the request.
    let other = start_text(&router, committed_request("text-start-token-2")).await;
    assert_ne!(
        other.string("JobId").as_deref(),
        Some(job_id.as_str()),
        "a start under another token is another job, got {:?}",
        other.body
    );
}

/// A video this emulator's object store does not serve starts nothing: a COMPLETE reference to an
/// object it does not hold is an unreadable S3 object, and a reference that names no object — no
/// `S3Object`, no bucket or no key — is the invalid parameter it is, worded for the half that is
/// missing.
#[tokio::test]
async fn a_video_the_object_store_does_not_serve_starts_nothing() {
    let router = seeded().await;
    let cases = [
        (
            "a bucket the store never held",
            "InvalidS3ObjectException",
            UNREADABLE_OBJECT_MESSAGE,
            json!({ "S3Object": { "Bucket": ABSENT_BUCKET, "Name": CLIP_KEY } }),
        ),
        (
            "a key nothing was staged at",
            "InvalidS3ObjectException",
            UNREADABLE_OBJECT_MESSAGE,
            json!({ "S3Object": { "Bucket": BUCKET, "Name": "absent.mp4" } }),
        ),
        (
            "a staged key under a prefix it was not staged under",
            "InvalidS3ObjectException",
            UNREADABLE_OBJECT_MESSAGE,
            json!({ "S3Object": { "Bucket": BUCKET, "Name": format!("other/{CLIP_KEY}") } }),
        ),
        (
            "a version of a staged object nothing pinned",
            "InvalidS3ObjectException",
            UNREADABLE_OBJECT_MESSAGE,
            json!({
                "S3Object": { "Bucket": BUCKET, "Name": CLIP_KEY, "Version": "no-such-version" }
            }),
        ),
        (
            "an object named without its key",
            "InvalidParameterException",
            MISSING_KEY_MESSAGE,
            json!({ "S3Object": { "Bucket": BUCKET } }),
        ),
        (
            "an object named without its bucket",
            "InvalidParameterException",
            MISSING_BUCKET_MESSAGE,
            json!({ "S3Object": { "Name": CLIP_KEY } }),
        ),
        (
            "a video identifying no object at all",
            "InvalidParameterException",
            MISSING_VIDEO_LOCATION_MESSAGE,
            json!({}),
        ),
    ];

    for (case, code, message, video) in &cases {
        let reply = start_text(&router, json!({ "Video": video })).await;
        assert_refusal(case, &reply, code, message);
    }

    // A refused start records nothing, so a video that IS served still starts a job.
    let reply = start_text(&router, json!({ "Video": staged_video(CLIP_KEY) })).await;
    let job_id = job_id_of("a video the store serves", &reply);
    let read = get_text(&router, json!({ "JobId": job_id })).await;
    assert_eq!(
        read.status, 200,
        "the job that start recorded must be reported, got {} with {:?}",
        read.status, read.body
    );
}
