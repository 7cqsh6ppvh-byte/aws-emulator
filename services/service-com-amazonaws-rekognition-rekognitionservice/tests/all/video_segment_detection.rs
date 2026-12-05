// SPDX-License-Identifier: CC0-1.0

//! End-to-end coverage of STARTING and REPORTING a stored-video segment analysis over the wire
//! (`awsJson1_1`, `POST /` with `X-Amz-Target: RekognitionService.StartSegmentDetection` /
//! `.GetSegmentDetection`), dispatched through the same [`MultiServiceRouter`] the production
//! emulator mounts, with this service and the emulator's own Amazon S3 on ONE engine — the
//! video an analysis runs on is always an object of the object store
//! (`smithy_query(query="shape",shape="Video")` models `S3Object` as its only member).
//!
//! THE RULES UNDER TEST:
//!
//! * `SegmentTypes` is the SET of segment kinds the analysis is to detect
//!   (`smithy_query(query="shape",shape="SegmentTypes")` targets the two-valued `SegmentType`
//!   enum), so a request that names one of those kinds more than once is refused with
//!   `InvalidParameterException` carrying that class's fixed wording, and it records no job and
//!   commits no `ClientRequestToken`; a request naming each kind at most once is carried out,
//!   whichever kinds it names and in whichever order.
//! * a `Start…` operation records a stored-video analysis JOB: it establishes that the object
//!   store serves the video the request names, mints a `JobId`, persists the request — the
//!   video, the tag, the channel and the members that configure ITS analysis — under it and
//!   answers with that identifier; a `ClientRequestToken` makes the start idempotent, so the
//!   same token with the same request answers with the SAME job and the same token with a
//!   different request is refused; a video it cannot reach is refused with the modelled error
//!   for the reason.
//! * a `Get…` operation REPORTS the job its own `Start…` recorded under the `JobId` it is
//!   given: the status the clock owes that job, the job's recorded identity, the kinds of
//!   segment that start was asked for, and the analysis's results one page at a time. It writes
//!   NOTHING. An identifier naming no job of THAT analysis — never minted, or minted by another
//!   analysis of the family — is refused with `ResourceNotFoundException`, and a `NextToken` no
//!   page of that analysis minted with `InvalidPaginationTokenException`.
//!
//! Each test asserts its rule over a TABLE whose rows differ along what the rule generalises
//! over: which kinds the request names, how many times and in which order, which object the
//! video names (bucket, key, prefix depth, extension), which optional members each call carries
//! and at what values (`Filters` and each of its members at the bounds the model admits,
//! `JobTag`, `NotificationChannel`, `MaxResults`), which member a reused token differs in, how
//! an identifier fails to name a job, how a pagination token fails to name a position, and how
//! an unreachable video is unreachable.
//!
//! WHAT A FINISHED JOB REPORTS: the segments its own start MEASURED off the media — the runs of
//! frames that go on looking the same, and the stretches whose own pixels are black. The media
//! every row here stages is not a container this process reads, so nothing was measured off it:
//! such a job reports its segment array EMPTY rather than a segment nothing measured, no
//! `ModelVersion` for a selected type and no `VideoMetadata`, and no audio stream is measured
//! either, so `AudioMetadata` stays absent. The tests assert exactly that, so a later change
//! that invents any of them is a failure; what a job over media this process DOES decode
//! measures is the business of the `video_measured_segment_detection` suite.
//!
//! The wire tests wait for the CONDITION and never for an elapsed time: a job is polled until
//! it reports its terminal status, under a deadline generous enough that a loaded host still
//! reaches it.

use std::collections::{BTreeMap, BTreeSet};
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
const BUCKET: &str = "rekognition-segment-videos";
const ABSENT_BUCKET: &str = "rekognition-segment-videos-missing";

/// The keys this suite stages a video at, one per container format `Video` documents as
/// supported ("the supported file formats are .mp4, .mov and .avi",
/// `smithy_query(query="shape",shape="Video")`), with one under a key prefix because a key is a
/// key whatever it looks like. The bytes are opaque: they are not a container this process
/// reads, so nothing is measured off them.
const KEYS: &[&str] = &["feature.mp4", "dailies/2026/03/feature.mov", "feature.avi"];

/// The analysis a segment-detection job is recorded under, and one of the family's others.
const SEGMENT_ANALYSIS: &str = "StartSegmentDetection";
const MODERATION_ANALYSIS: &str = "StartContentModeration";

/// The two kinds of segment the model admits: "valid values are TECHNICAL_CUE and SHOT"
/// (`smithy_query(query="shape",shape="SegmentType")`).
const SHOT: &str = "SHOT";
const TECHNICAL_CUE: &str = "TECHNICAL_CUE";

/// The wording AWS answers a request whose parameters it rejects with. Fixed text for the
/// class: no part of it comes from the request.
const INVALID_PARAMETERS_MESSAGE: &str = "Request has invalid parameters";

/// The wording a `NextToken` this service's pages did not mint is refused with. Fixed text for
/// the class.
const INVALID_PAGINATION_TOKEN_MESSAGE: &str = "Invalid pagination token";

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

/// The confidence bounds `SegmentConfidence` admits, which both of this operation's filters
/// take: "range 50..100" (`smithy_query(query="shape",shape="SegmentConfidence")`).
const SEGMENT_CONFIDENCE_MIN: f64 = 50.0;
const SEGMENT_CONFIDENCE_MAX: f64 = 100.0;

/// How long a job is given to reach its terminal status, and how often it is looked at while it
/// has not. The deadline is generous — far beyond the span the store owes the transition at —
/// because what is waited for is the CONDITION and not an elapsed time.
const SETTLE_DEADLINE: Duration = Duration::from_secs(120);
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// The wording a reused `ClientRequestToken` that names a different request is refused with by
/// a `Start…` of this family: fixed text QUOTING the token the request sent.
fn idempotent_mismatch_message(token: &str) -> String {
    format!("The ClientRequestToken: '{token}' you have supplied is already in use.")
}

/// A notification channel whose two required members satisfy the patterns the model puts on
/// them (`smithy_query(query="shape",shape="NotificationChannel")`).
fn channel(topic: &str) -> Value {
    json!({
        "SNSTopicArn": format!("arn:aws:sns:us-east-1:{}:{topic}", engine::emulator_account_id()),
        "RoleArn": format!(
            "arn:aws:iam::{}:role/AmazonRekognitionVideoRole",
            engine::emulator_account_id()
        ),
    })
}

/// The emulator with the videos of [`KEYS`] staged in [`BUCKET`].
async fn seeded() -> MultiServiceRouter {
    let (router, _) = seeded_on_engine().await;
    router
}

/// The same emulator, with the engine it is mounted on handed back beside it: what a start
/// PERSISTED about its own analysis is read back from the job store itself.
async fn seeded_on_engine() -> (MultiServiceRouter, std::sync::Arc<engine::InMemoryEngine>) {
    let (router, engine) = harness_with_object_store_on_engine();
    assert_eq!(
        s3(&router, &format!("/{BUCKET}"), &[]).await,
        200,
        "the video bucket must be created first"
    );
    for key in KEYS {
        assert_eq!(
            s3(&router, &format!("/{BUCKET}/{key}"), b"stored-video-object").await,
            200,
            "the video object {key:?} must be stored"
        );
    }
    (router, engine)
}

/// `Video` naming the staged object `key`.
fn staged_video(key: &str) -> Value {
    json!({ "S3Object": { "Bucket": BUCKET, "Name": key } })
}

async fn start_segments(router: &MultiServiceRouter, body: Value) -> Reply {
    call(router, SEGMENT_ANALYSIS, body).await
}

async fn get_segments(router: &MultiServiceRouter, body: Value) -> Reply {
    call(router, "GetSegmentDetection", body).await
}

/// The `JobId` a start that was carried out answers with.
fn job_id_of(case: &str, reply: &Reply) -> String {
    assert_eq!(
        reply.status, 200,
        "case {case:?}: the start must be carried out, got {} with {:?}",
        reply.status, reply.body
    );
    reply.string("JobId").unwrap_or_else(|| {
        panic!(
            "case {case:?}: a start answers with a JobId, got {:?}",
            reply.body
        )
    })
}

/// What every refusal must carry: the status, the envelope's `__type`, the body's own `Code`
/// and the class's wording.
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

/// Read the job `body` names until it reports its terminal status, or until
/// [`SETTLE_DEADLINE`] has passed without it doing so.
async fn poll_until_succeeded(router: &MultiServiceRouter, case: &str, body: &Value) -> Reply {
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let reply = get_segments(router, body.clone()).await;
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
            reply.field("Segments").is_none(),
            "case {case:?}: an analysis that is still running reports no results, got {:?}",
            reply.body
        );
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the job must reach SUCCEEDED, last answer {:?}",
            reply.body
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// One row of the start-and-report table: the video the job runs on, the kinds of segment the
/// start asks for, the filters and optional members it carries, and the page the read asks for.
struct ReportCase {
    case: &'static str,
    key: &'static str,
    segment_types: &'static [&'static str],
    filters: Option<Value>,
    /// The filter members the row states, by their modelled names, as the job must record them.
    stated_filters: &'static [(&'static str, &'static str)],
    job_tag: Option<&'static str>,
    channel_topic: Option<&'static str>,
    max_results: Option<i64>,
}

/// A job a `StartSegmentDetection` call recorded is reported under the identifier that call
/// answered with: its status as the clock owes it, the video and the tag it was started with,
/// the kinds of segment it was asked for, and — once it is finished — its results.
#[tokio::test]
async fn a_started_segment_detection_job_is_reported_until_it_is_finished() {
    let (router, engine) = seeded_on_engine().await;
    let cases = [
        ReportCase {
            case: "one kind, no optional member on either call",
            key: KEYS[0],
            segment_types: &[SHOT],
            filters: None,
            stated_filters: &[],
            job_tag: None,
            channel_topic: None,
            max_results: None,
        },
        ReportCase {
            case: "the other kind, filtered at the lowest confidence the model admits",
            key: KEYS[1],
            segment_types: &[TECHNICAL_CUE],
            filters: Some(json!({
                "TechnicalCueFilter": {
                    "MinSegmentConfidence": SEGMENT_CONFIDENCE_MIN,
                    "BlackFrame": { "MaxPixelThreshold": 0.1, "MinCoveragePercentage": 95.0 },
                }
            })),
            stated_filters: &[
                ("Filters.TechnicalCueFilter.MinSegmentConfidence", "50"),
                (
                    "Filters.TechnicalCueFilter.BlackFrame.MaxPixelThreshold",
                    "0.1",
                ),
                (
                    "Filters.TechnicalCueFilter.BlackFrame.MinCoveragePercentage",
                    "95",
                ),
            ],
            job_tag: Some("nightly-segments"),
            channel_topic: Some("AmazonRekognitionSegments"),
            max_results: Some(1),
        },
        ReportCase {
            case: "both kinds, both filters, one at the highest confidence the model admits",
            key: KEYS[2],
            segment_types: &[TECHNICAL_CUE, SHOT],
            filters: Some(json!({
                "ShotFilter": { "MinSegmentConfidence": SEGMENT_CONFIDENCE_MAX },
                "TechnicalCueFilter": { "MinSegmentConfidence": 75.5 },
            })),
            stated_filters: &[
                ("Filters.ShotFilter.MinSegmentConfidence", "100"),
                ("Filters.TechnicalCueFilter.MinSegmentConfidence", "75.5"),
            ],
            job_tag: Some("archive.segments:2026+03"),
            channel_topic: None,
            max_results: Some(i64::try_from(MAX_RESULTS_PAGE_SIZE).expect("the ceiling is small")),
        },
        ReportCase {
            case: "both kinds in the other order, the shot filter only",
            key: KEYS[0],
            segment_types: &[SHOT, TECHNICAL_CUE],
            filters: Some(json!({
                "ShotFilter": { "MinSegmentConfidence": 62.5 },
            })),
            stated_filters: &[("Filters.ShotFilter.MinSegmentConfidence", "62.5")],
            job_tag: None,
            channel_topic: Some("AmazonRekognitionArchive"),
            max_results: Some(500),
        },
    ];

    // Every job is started first and read afterwards, so the jobs of the whole table run their
    // span together rather than one after another.
    let mut started = Vec::new();
    for case in &cases {
        let mut start = json!({
            "Video": staged_video(case.key),
            "SegmentTypes": case.segment_types,
        });
        if let Some(filters) = &case.filters {
            start["Filters"] = filters.clone();
        }
        if let Some(tag) = case.job_tag {
            start["JobTag"] = json!(tag);
        }
        if let Some(topic) = case.channel_topic {
            start["NotificationChannel"] = channel(topic);
        }
        let reply = start_segments(&router, start).await;
        started.push(job_id_of(case.case, &reply));
    }

    // Two starts are two jobs, whatever they were asked for: an identifier is minted per start.
    let distinct: BTreeSet<&String> = started.iter().collect();
    assert_eq!(
        distinct.len(),
        started.len(),
        "each start mints its own job identifier, got {started:?}"
    );

    // What the start PERSISTED about its own analysis: the kinds of segment it was asked for and
    // the filter members the request stated, and nothing where the request stated none.
    let store = state::service_state(&*engine).expect("the service's own store on this engine");
    for (case, job_id) in cases.iter().zip(&started) {
        let held = store.lock();
        let job = held
            .video_jobs
            .get(job_id)
            .unwrap_or_else(|| panic!("case {:?}: the start must have recorded a job", case.case));
        assert_eq!(
            job.analysis, SEGMENT_ANALYSIS,
            "case {:?}: expected the job of this analysis, got {:?}",
            case.case, job.analysis
        );
        let mut expected: BTreeMap<String, String> = case
            .stated_filters
            .iter()
            .map(|(member, value)| ((*member).to_string(), (*value).to_string()))
            .collect();
        for (position, segment_type) in case.segment_types.iter().enumerate() {
            expected.insert(
                format!("SegmentTypes.{}", position + 1),
                (*segment_type).to_string(),
            );
        }
        let recorded: BTreeMap<String, String> = job.parameters.iter().cloned().collect();
        assert_eq!(
            recorded, expected,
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
            Some(&staged_video(case.key)),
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

        // "An array containing the segment types requested in the call to
        // StartSegmentDetection": the kinds that start named, in the order it named them, and no
        // version of a detector that measured nothing.
        let selected: Vec<Value> = case
            .segment_types
            .iter()
            .map(|segment_type| json!({ "Type": segment_type }))
            .collect();
        assert_eq!(
            finished.field("SelectedSegmentTypes"),
            Some(&Value::Array(selected.clone())),
            "case {:?}: expected the kinds the start asked for, got {:?}",
            case.case,
            finished.field("SelectedSegmentTypes")
        );

        // The results of a finished analysis over media nothing was measured off: an EMPTY
        // array, and no cursor into results there are none of.
        let segments = finished.list("Segments");
        assert!(
            finished.field("Segments").is_some() && segments.is_empty(),
            "case {:?}: a finished analysis reports an empty segment array, got {:?}",
            case.case,
            finished.field("Segments")
        );
        for member in ["NextToken", "VideoMetadata", "AudioMetadata", "StatusMessage"] {
            assert!(
                finished.field(member).is_none(),
                "case {:?}: {member} is not something this analysis measured, got {:?}",
                case.case,
                finished.field(member)
            );
        }

        // Reporting a job is a READ: the same request again answers exactly the same.
        let again = get_segments(&router, read.clone()).await;
        assert_eq!(
            again.body, finished.body,
            "case {:?}: reading a job must not change what a later caller sees, got {:?} then \
             {:?}",
            case.case, finished.body, again.body
        );
    }
}

/// A request naming one kind of segment more than once is refused, however many kinds it names
/// and wherever the repeat falls; one naming each kind at most once is carried out, whichever
/// kinds it names and in whichever order.
#[tokio::test]
async fn a_segment_type_named_more_than_once_is_refused() {
    let router = seeded().await;

    let repeated: &[(&str, &[&str])] = &[
        ("one kind named twice", &[SHOT, SHOT]),
        ("the other kind named twice", &[TECHNICAL_CUE, TECHNICAL_CUE]),
        (
            "a repeat with the other kind between the two mentions",
            &[SHOT, TECHNICAL_CUE, SHOT],
        ),
        ("one kind named three times", &[TECHNICAL_CUE; 3]),
        (
            "both kinds, each named twice",
            &[TECHNICAL_CUE, SHOT, SHOT, TECHNICAL_CUE],
        ),
    ];
    for (case, segment_types) in repeated {
        let reply = start_segments(
            &router,
            json!({ "Video": staged_video(KEYS[0]), "SegmentTypes": segment_types }),
        )
        .await;
        assert_refusal(
            case,
            &reply,
            "InvalidParameterException",
            INVALID_PARAMETERS_MESSAGE,
        );
    }

    // A request naming each kind at most once IS carried out, whichever kinds it names and in
    // whichever order, and the job it records is the one its own `Get…` reports — so the
    // refusals above are about the repeat and not about the member.
    let accepted: &[(&str, &[&str])] = &[
        ("one kind", &[SHOT]),
        ("the other kind", &[TECHNICAL_CUE]),
        ("both kinds", &[SHOT, TECHNICAL_CUE]),
        ("both kinds in the other order", &[TECHNICAL_CUE, SHOT]),
    ];
    for (case, segment_types) in accepted {
        let reply = start_segments(
            &router,
            json!({ "Video": staged_video(KEYS[1]), "SegmentTypes": segment_types }),
        )
        .await;
        let job_id = job_id_of(case, &reply);
        let read = get_segments(&router, json!({ "JobId": &job_id })).await;
        assert_eq!(
            read.status, 200,
            "case {case:?}: the job the start recorded must be reported, got {} with {:?}",
            read.status, read.body
        );
        let selected: Vec<Value> = segment_types
            .iter()
            .map(|segment_type| json!({ "Type": segment_type }))
            .collect();
        assert_eq!(
            read.field("SelectedSegmentTypes"),
            Some(&Value::Array(selected)),
            "case {case:?}: expected the kinds the start asked for, got {:?}",
            read.field("SelectedSegmentTypes")
        );
    }

    // A refused start commits no `ClientRequestToken` either: the same token sent again with a
    // request this API does carry out starts a job rather than being refused as a reuse.
    let token = "segment-start-token-after-a-refusal";
    let refused = start_segments(
        &router,
        json!({
            "Video": staged_video(KEYS[2]),
            "SegmentTypes": [SHOT, SHOT],
            "ClientRequestToken": token,
        }),
    )
    .await;
    assert_refusal(
        "a repeat under a token",
        &refused,
        "InvalidParameterException",
        INVALID_PARAMETERS_MESSAGE,
    );
    let reused = start_segments(
        &router,
        json!({
            "Video": staged_video(KEYS[2]),
            "SegmentTypes": [SHOT],
            "ClientRequestToken": token,
        }),
    )
    .await;
    job_id_of("the token of a refused start", &reused);
}

/// An identifier naming no segment-detection job is refused: one this service never minted, one
/// it minted for another analysis of the family, and one that is a minted identifier changed.
#[tokio::test]
async fn an_identifier_that_names_no_segment_detection_job_is_refused() {
    let router = seeded().await;
    let segment_job = job_id_of(
        "the setup",
        &start_segments(
            &router,
            json!({ "Video": staged_video(KEYS[0]), "SegmentTypes": [SHOT] }),
        )
        .await,
    );
    let moderation_job = job_id_of(
        "the setup",
        &call(
            &router,
            MODERATION_ANALYSIS,
            json!({ "Video": staged_video(KEYS[1]) }),
        )
        .await,
    );
    let shortened = segment_job[..segment_job.len() - 1].to_string();

    let cases = [
        (
            "an identifier this service never minted",
            "0123456789abcdef".to_string(),
        ),
        ("the shortest identifier the model admits", "j".to_string()),
        ("the longest identifier the model admits", "a".repeat(64)),
        ("a job of another analysis of the family", moderation_job),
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
        let reply = get_segments(&router, json!({ "JobId": job_id })).await;
        assert_eq!(
            reply.status, 400,
            "case {case:?}: expected HTTP 400, got {} with {:?}",
            reply.status, reply.body
        );
        assert_eq!(
            reply.error_code(),
            "ResourceNotFoundException",
            "case {case:?}: expected the modelled not-found class, got {:?}",
            reply.body
        );
    }

    // The job this analysis DID start is still reported, so the refusals above are about the
    // identifier and not about the store.
    let reply = get_segments(&router, json!({ "JobId": &segment_job })).await;
    assert_eq!(
        reply.status, 200,
        "the job this analysis started is still reported, got {} with {:?}",
        reply.status, reply.body
    );
}

/// A `NextToken` no page of this analysis minted names no position in its results, whatever it
/// looks like; a request that carries none, or carries the empty token the model admits, asks
/// for the first page.
#[tokio::test]
async fn a_pagination_token_this_analysis_did_not_mint_is_refused() {
    let router = seeded().await;
    let job_id = job_id_of(
        "the setup",
        &start_segments(
            &router,
            json!({ "Video": staged_video(KEYS[0]), "SegmentTypes": [TECHNICAL_CUE] }),
        )
        .await,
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
            state::encode_cursor(MODERATION_ANALYSIS, "0"),
        ),
        (
            "a cursor of this analysis naming no position",
            state::encode_cursor(SEGMENT_ANALYSIS, "not-a-position"),
        ),
    ];
    for (case, token) in &refused {
        let reply = get_segments(&router, json!({ "JobId": &job_id, "NextToken": token })).await;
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
        let reply = get_segments(&router, body).await;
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

/// A `ClientRequestToken` makes the start idempotent: "if you use the same token with multiple
/// StartSegmentDetection requests, the same JobId is returned", and the same token naming a
/// request that differs in any other input member — the kinds of segment among them — is
/// refused.
#[tokio::test]
async fn a_reused_client_request_token_answers_with_the_same_job() {
    let router = seeded().await;
    let token = "segment-start-token";
    let committed = json!({
        "Video": staged_video(KEYS[0]),
        "SegmentTypes": [TECHNICAL_CUE, SHOT],
        "Filters": {
            "ShotFilter": { "MinSegmentConfidence": 80.0 },
            "TechnicalCueFilter": { "MinSegmentConfidence": 90.0 },
        },
        "JobTag": "committed-segments",
        "NotificationChannel": channel("AmazonRekognitionSegments"),
        "ClientRequestToken": token,
    });

    let first = start_segments(&router, committed.clone()).await;
    let job_id = job_id_of("the first start", &first);

    let cases = [
        TokenCase {
            case: "the very same request again",
            request: committed.clone(),
            same_request: true,
        },
        TokenCase {
            case: "the same kinds in the other order",
            request: {
                let mut body = committed.clone();
                body["SegmentTypes"] = json!([SHOT, TECHNICAL_CUE]);
                body
            },
            same_request: false,
        },
        TokenCase {
            case: "one kind fewer",
            request: {
                let mut body = committed.clone();
                body["SegmentTypes"] = json!([TECHNICAL_CUE]);
                body
            },
            same_request: false,
        },
        TokenCase {
            case: "a different shot-filter confidence",
            request: {
                let mut body = committed.clone();
                body["Filters"]["ShotFilter"]["MinSegmentConfidence"] = json!(81.0);
                body
            },
            same_request: false,
        },
        TokenCase {
            case: "no filters at all",
            request: {
                let mut body = committed.clone();
                body.as_object_mut().expect("an object").remove("Filters");
                body
            },
            same_request: false,
        },
        TokenCase {
            case: "a different video object",
            request: {
                let mut body = committed.clone();
                body["Video"] = staged_video(KEYS[1]);
                body
            },
            same_request: false,
        },
        TokenCase {
            case: "a different job tag",
            request: {
                let mut body = committed.clone();
                body["JobTag"] = json!("other-segments");
                body
            },
            same_request: false,
        },
        TokenCase {
            case: "no notification channel at all",
            request: {
                let mut body = committed.clone();
                body.as_object_mut()
                    .expect("an object")
                    .remove("NotificationChannel");
                body
            },
            same_request: false,
        },
    ];

    for case in &cases {
        let reply = start_segments(&router, case.request.clone()).await;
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
    let other = {
        let mut body = committed.clone();
        body["ClientRequestToken"] = json!("segment-start-token-2");
        start_segments(&router, body).await
    };
    assert_ne!(
        other.string("JobId").as_deref(),
        Some(job_id.as_str()),
        "a start under another token is another job, got {:?}",
        other.body
    );
}

/// A video this emulator's object store does not serve starts nothing: a COMPLETE reference to
/// an object it does not hold is an unreadable S3 object, and a reference that names no object
/// — no `S3Object`, no bucket or no key — is the invalid parameter it is, worded for the half
/// that is missing.
#[tokio::test]
async fn a_video_the_object_store_does_not_serve_starts_nothing() {
    let router = seeded().await;
    let cases = [
        (
            "a bucket the store never held",
            "InvalidS3ObjectException",
            UNREADABLE_OBJECT_MESSAGE,
            json!({ "S3Object": { "Bucket": ABSENT_BUCKET, "Name": KEYS[0] } }),
        ),
        (
            "a key nothing was staged at",
            "InvalidS3ObjectException",
            UNREADABLE_OBJECT_MESSAGE,
            json!({ "S3Object": { "Bucket": BUCKET, "Name": "absent.mp4" } }),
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
            json!({ "S3Object": { "Name": KEYS[0] } }),
        ),
        (
            "a video identifying no object at all",
            "InvalidParameterException",
            MISSING_VIDEO_LOCATION_MESSAGE,
            json!({}),
        ),
    ];

    for (case, code, message, video) in &cases {
        let reply = start_segments(
            &router,
            json!({ "Video": video, "SegmentTypes": [SHOT, TECHNICAL_CUE] }),
        )
        .await;
        assert_refusal(case, &reply, code, message);
    }

    // A refused start records nothing, so a video that IS served still starts a job.
    let reply = start_segments(
        &router,
        json!({ "Video": staged_video(KEYS[0]), "SegmentTypes": [SHOT] }),
    )
    .await;
    let job_id = job_id_of("a video the store serves", &reply);
    let read = get_segments(&router, json!({ "JobId": job_id })).await;
    assert_eq!(
        read.status, 200,
        "the job that start recorded must be reported, got {} with {:?}",
        read.status, read.body
    );
}
