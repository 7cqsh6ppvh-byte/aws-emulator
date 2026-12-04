// SPDX-License-Identifier: CC0-1.0

//! What a REFUSED start of the stored-video family leaves behind, end to end over the wire
//! (`awsJson1_1`, `POST /` with `X-Amz-Target: RekognitionService.Start…`), dispatched through
//! the same [`MultiServiceRouter`] the production emulator mounts, with this service and the
//! emulator's own Amazon S3 on ONE engine — the video an analysis runs on is always an object
//! of the object store.
//!
//! THE RULE UNDER TEST: a `Start…` operation of this API RECORDS A JOB, so a start that is
//! refused records none — whatever refused it. A request refused at the boundary for a value
//! outside a member's published range never reaches the handler, and one the handler refuses
//! because the video it names cannot be reached is refused before anything is written, so in
//! both cases the service holds no job afterwards and the request's `ClientRequestToken` is
//! NOT committed: the same token sent again with another request is a first use, answered by
//! starting the job it asks for rather than with the idempotency refusal a committed token
//! would earn it ("if you use the same token with multiple … requests, the same JobId is
//! returned", `smithy_query(query="operation",operation="StartContentModeration")`).
//!
//! The table spans what the rule generalises over: WHY the start was refused (a value one past
//! the top of its published range, one past the bottom, one fractionally past the top, a
//! narrowing member nested two structures deep, a reference naming no object, a reference whose
//! bucket or key half is missing, a complete reference to an object the store does not hold),
//! and WHICH `Start…` of the family was asked — the content moderation this suite is about plus
//! two of its siblings, because the start sequence is one shared path and the rule is the
//! family's, not one operation's.
//!
//! Nothing here waits on the clock: a refusal is answered at the instant it is asked, and the
//! job the follow-up start records is read back from the store rather than polled.

use std::time::SystemTime;

use serde_json::{json, Value};
use service_com_amazonaws_rekognition_rekognitionservice::state;
use smithy_server_runtime::MultiServiceRouter;

// The router harness with the object store mounted, the dispatch helpers and the reduced reply
// come from the suites that already own them rather than being built again here.
use crate::face_collections::{call, Reply};
use crate::face_detection::{harness_with_object_store_on_engine, s3};

/// The bucket this suite stages its video in, one the store never holds, and the key the video
/// is staged at.
const BUCKET: &str = "rekognition-refused-start-videos";
const ABSENT_BUCKET: &str = "rekognition-refused-start-videos-missing";
const KEY: &str = "clip.mp4";

/// The token every refused request of the table carries, which no refusal may commit. It
/// satisfies the modelled `ClientRequestToken` (`len 1..64`, `pattern ^[a-zA-Z0-9-_]+$`,
/// `smithy_query(query="operation",operation="StartContentModeration")`), so every row below is
/// refused for the member it is about and never for its token.
const TOKEN: &str = "refused-start-token";

/// The published bounds of `Percent`, the shape of the confidence floor a start narrows its
/// analysis by (`smithy_query(query="shape",shape="Percent")`: `float, range 0..100`), and the
/// bottom of `SegmentConfidence`, the floor a segment filter narrows by (same query:
/// `float, range 50..100`).
const PERCENT_MIN: f64 = 0.0;
const PERCENT_MAX: f64 = 100.0;
const SEGMENT_CONFIDENCE_MIN: f64 = 50.0;

/// The wording AWS answers an object it could not read the metadata of with, and the sentence
/// per way of naming the video incompletely. Fixed text for each class: no part of it comes
/// from the request.
const UNREADABLE_OBJECT_MESSAGE: &str =
    "Unable to get object metadata from S3. Check object key, region and/or access permissions.";
const MISSING_VIDEO_LOCATION_MESSAGE: &str = "S3 location of input video file not specified.";
const MISSING_BUCKET_MESSAGE: &str =
    "The bucket name parameter must be specified when requesting an object's metadata";
const MISSING_KEY_MESSAGE: &str =
    "The key parameter must be specified when requesting an object's metadata";

/// The envelope one constraint-violation clause goes in.
fn one_error(clause: &str) -> String {
    format!("1 validation error detected: {clause}")
}

/// A clause about the member at `path` whose value `value` broke `requirement`.
fn clause(value: &str, path: &str, requirement: &str) -> String {
    format!("Value '{value}' at '{path}' failed to satisfy constraint: {requirement}")
}

/// The requirement a value above a `@range` maximum broke, and the one a value below its
/// minimum broke.
fn at_most(bound: &str) -> String {
    format!("Member must have value less than or equal to {bound}")
}

fn at_least(bound: &str) -> String {
    format!("Member must have value greater than or equal to {bound}")
}

/// `Video` naming the object this suite staged.
fn staged_video() -> Value {
    json!({ "S3Object": { "Bucket": BUCKET, "Name": KEY } })
}

/// One row: which `Start…` is asked, the members its own start requires beyond `Video`, the
/// request that must be refused, and the refusal it must be answered with.
struct Row {
    case: &'static str,
    start: &'static str,
    /// The members this analysis requires beyond `Video`, carried by the refused request and by
    /// the follow-up start alike.
    required: Value,
    /// The refused request, without its `ClientRequestToken`.
    refused: Value,
    code: &'static str,
    message: String,
}

/// The emulator with this suite's video staged in [`BUCKET`], and the engine it is mounted on
/// handed back beside it: whether a refused start RECORDED anything is read from the job store
/// itself, because a store holding no job answers nothing to read it by.
async fn seeded() -> (MultiServiceRouter, std::sync::Arc<engine::InMemoryEngine>) {
    let (router, engine) = harness_with_object_store_on_engine();
    assert_eq!(
        s3(&router, &format!("/{BUCKET}"), &[]).await,
        200,
        "the video bucket must be created first"
    );
    assert_eq!(
        s3(&router, &format!("/{BUCKET}/{KEY}"), b"stored-video-object").await,
        200,
        "the video object must be stored"
    );
    (router, engine)
}

/// The message a refusal carries, wherever its class writes it: a modelled exception of this
/// service carries `Message`, and the boundary's constraint refusal carries `message`.
fn refusal_message(reply: &Reply) -> String {
    reply
        .string("Message")
        .or_else(|| reply.string("message"))
        .unwrap_or_default()
}

/// Every way a start of the family is refused, spanning both the boundary's refusals and the
/// handler's, over three of the family's `Start…` operations.
fn rows() -> Vec<Row> {
    let moderation_floor = |value: f64| json!({ "Video": staged_video(), "MinConfidence": value });
    vec![
        Row {
            case: "a moderation floor one past the top of its published range",
            start: "StartContentModeration",
            required: json!({}),
            refused: moderation_floor(PERCENT_MAX + 1.0),
            code: "ValidationException",
            message: one_error(&clause("101.0", "minConfidence", &at_most("100"))),
        },
        Row {
            case: "a moderation floor one past the bottom of the same range",
            start: "StartContentModeration",
            required: json!({}),
            refused: moderation_floor(PERCENT_MIN - 1.0),
            code: "ValidationException",
            message: one_error(&clause("-1.0", "minConfidence", &at_least("0"))),
        },
        Row {
            case: "a moderation floor fractionally past the top of the same range",
            start: "StartContentModeration",
            required: json!({}),
            refused: moderation_floor(PERCENT_MAX + 0.5),
            code: "ValidationException",
            message: one_error(&clause("100.5", "minConfidence", &at_most("100"))),
        },
        Row {
            case: "a moderation start whose video identifies no object at all",
            start: "StartContentModeration",
            required: json!({}),
            refused: json!({ "Video": {} }),
            code: "InvalidParameterException",
            message: MISSING_VIDEO_LOCATION_MESSAGE.to_string(),
        },
        Row {
            case: "a moderation start whose video names no bucket",
            start: "StartContentModeration",
            required: json!({}),
            refused: json!({ "Video": { "S3Object": { "Name": KEY } } }),
            code: "InvalidParameterException",
            message: MISSING_BUCKET_MESSAGE.to_string(),
        },
        Row {
            case: "a moderation start whose video names no key",
            start: "StartContentModeration",
            required: json!({}),
            refused: json!({ "Video": { "S3Object": { "Bucket": BUCKET } } }),
            code: "InvalidParameterException",
            message: MISSING_KEY_MESSAGE.to_string(),
        },
        Row {
            case: "a moderation start naming a bucket the store never held",
            start: "StartContentModeration",
            required: json!({}),
            refused: json!({ "Video": { "S3Object": { "Bucket": ABSENT_BUCKET, "Name": KEY } } }),
            code: "InvalidS3ObjectException",
            message: UNREADABLE_OBJECT_MESSAGE.to_string(),
        },
        Row {
            case: "a moderation start naming a key nothing was staged at",
            start: "StartContentModeration",
            required: json!({}),
            refused: json!({ "Video": { "S3Object": { "Bucket": BUCKET, "Name": "absent.mp4" } } }),
            code: "InvalidS3ObjectException",
            message: UNREADABLE_OBJECT_MESSAGE.to_string(),
        },
        Row {
            case: "the same floor past the same top under a sibling analysis",
            start: "StartLabelDetection",
            required: json!({}),
            refused: json!({ "Video": staged_video(), "MinConfidence": PERCENT_MAX + 1.0 }),
            code: "ValidationException",
            message: one_error(&clause("101.0", "minConfidence", &at_most("100"))),
        },
        Row {
            case: "a sibling analysis's narrowing member two structures deep",
            start: "StartSegmentDetection",
            // "An array of segment types to detect in the video"
            // (`smithy_query(query="operation",operation="StartSegmentDetection")`) is required,
            // so this analysis cannot be started without one.
            required: json!({ "SegmentTypes": ["SHOT"] }),
            refused: json!({
                "Video": staged_video(),
                "SegmentTypes": ["SHOT"],
                "Filters": {
                    "ShotFilter": { "MinSegmentConfidence": SEGMENT_CONFIDENCE_MIN - 1.0 }
                },
            }),
            code: "ValidationException",
            message: one_error(&clause(
                "49.0",
                "filters.shotFilter.minSegmentConfidence",
                &at_least("50"),
            )),
        },
        Row {
            case: "a sibling analysis naming a bucket the store never held",
            start: "StartSegmentDetection",
            required: json!({ "SegmentTypes": ["SHOT"] }),
            refused: json!({
                "Video": { "S3Object": { "Bucket": ABSENT_BUCKET, "Name": KEY } },
                "SegmentTypes": ["SHOT"],
            }),
            code: "InvalidS3ObjectException",
            message: UNREADABLE_OBJECT_MESSAGE.to_string(),
        },
    ]
}

/// RULE: a refused start of the stored-video family carries nothing out — the service records no
/// job for it and commits no `ClientRequestToken` — so the same token sent again with another
/// request starts that request's job.
#[tokio::test]
async fn a_refused_video_start_records_no_job_and_commits_no_token() {
    for Row {
        case,
        start,
        required,
        refused,
        code,
        message,
    } in rows()
    {
        // One emulator per row, so what the row's own refusal left behind is all there is to
        // see in the store.
        let (router, engine) = seeded().await;

        let mut body = refused.clone();
        body["ClientRequestToken"] = json!(TOKEN);
        let reply = call(&router, start, body).await;
        assert_eq!(
            reply.status, 400,
            "case {case:?}: expected HTTP 400, got {} with {:?}",
            reply.status, reply.body
        );
        assert_eq!(
            reply.error_code(),
            code,
            "case {case:?}: expected {code}, got {:?}",
            reply.body
        );
        let stated = refusal_message(&reply);
        assert_eq!(
            stated, message,
            "case {case:?}: expected the message {message:?}, got {stated:?}"
        );
        assert!(
            reply.field("JobId").is_none(),
            "case {case:?}: a refused start answers with no JobId, got {:?}",
            reply.body
        );

        // Nothing was recorded: the service holds no job at all, so there is no identifier the
        // refused request could be read back by.
        let store = state::service_state(&*engine).expect("the service's own store on this engine");
        let recorded = store.lock().video_jobs.running_at(SystemTime::now());
        assert_eq!(
            recorded, 0,
            "case {case:?}: a refused start records no job, got {recorded} running"
        );

        // The token was not committed either: the SAME token with a request the service can
        // carry out starts that request's job rather than earning the refusal a token already
        // in use would.
        let mut accepted = json!({ "Video": staged_video(), "ClientRequestToken": TOKEN });
        for (member, value) in required.as_object().into_iter().flatten() {
            accepted[member.as_str()] = value.clone();
        }
        let reply = call(&router, start, accepted).await;
        assert_eq!(
            reply.status, 200,
            "case {case:?}: the token the refusal did not commit is a first use, got {} with \
             {:?}",
            reply.status, reply.body
        );
        let job_id = reply.string("JobId").unwrap_or_else(|| {
            panic!(
                "case {case:?}: a start that was carried out answers with a JobId, got {:?}",
                reply.body
            )
        });

        // And THAT start did record its job, under the identifier it answered with and the
        // token it carried — so the row's assertion above is about the refusal and not about a
        // store that records nothing at all.
        let held = store.lock();
        let job = held.video_jobs.get(&job_id).unwrap_or_else(|| {
            panic!("case {case:?}: the start recorded the job {job_id:?} it answered with")
        });
        assert_eq!(
            job.analysis, start,
            "case {case:?}: the job is recorded under the analysis that started it, got {:?}",
            job.analysis
        );
        assert_eq!(
            job.client_request_token.as_deref(),
            Some(TOKEN),
            "case {case:?}: the job keeps the token its start carried, got {:?}",
            job.client_request_token
        );
    }
}
