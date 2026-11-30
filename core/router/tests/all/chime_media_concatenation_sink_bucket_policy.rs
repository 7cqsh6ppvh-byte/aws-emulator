// SPDX-License-Identifier: CC0-1.0

//! What `CreateMediaConcatenationPipeline` RESOLVES before it mints a pipeline: the policy on
//! the bucket the pipeline would concatenate its artifacts into, and the media capture
//! pipeline its source names.
//!
//! RULE: a media concatenation pipeline is minted only for a sink whose bucket the object
//! store serves a policy for and a source that names a media capture pipeline this account
//! holds; the sink is resolved first, and a create that fails either is refused with the
//! modelled `BadRequestException` (HTTP 400) — relaying what the object store answered about
//! the policy, and naming the unresolved source otherwise — with nothing persisted. Only a
//! create that passes both is stored, and every later read renders from that record.
//!
//! The rows below span the dimensions the rule generalises over rather than one recorded
//! bucket or source: what the object store holds at the address the sink named (a bucket
//! carrying a policy, the same bucket named with a prefix after it, a bucket carrying none, a
//! bucket whose policy was deleted again, a name nothing ever created) and what the source ARN
//! names (a held capture pipeline, one since deleted, a well-formed id nothing was created
//! under, another resource type of this service, and a value that is no media pipeline ARN at
//! all). The policy refusal's sentence is the OWNER's — the text S3 itself answers for each of
//! those conditions — so this suite imports S3's own constants rather than restating them, and
//! a drift in either fails here.
//!
//! Two services over ONE engine, dispatched through the real `MultiServiceRouter`, so what is
//! pinned is the emulator's HTTP behaviour across the hop and not an internal helper.

use std::collections::BTreeSet;
use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_s3_amazons3::state::{
    NO_SUCH_BUCKET_MESSAGE, NO_SUCH_BUCKET_POLICY_MESSAGE,
};
use smithy_server_runtime::MultiServiceRouter;

/// The region every request below is signed for, and the region the buckets land in.
/// Deliberately not the emulator's `us-east-1` default, so the ARNs a create derives are
/// shown to carry the region the caller signed for.
const REGION: &str = "us-west-2";

/// A bucket the account holds that carries a policy opening it to the pipeline.
const BUCKET_WITH_POLICY: &str = "chime-concat-artifacts";

/// A bucket the account holds that carries no policy at all.
const BUCKET_WITHOUT_POLICY: &str = "chime-concat-unopened";

/// A bucket the account holds whose policy was attached and then deleted again.
const BUCKET_POLICY_REMOVED: &str = "chime-concat-reclosed";

/// A bucket name nothing ever created.
const BUCKET_ABSENT: &str = "chime-concat-never-created";

/// The error shape a refused create carries.
const BAD_REQUEST: &str = "BadRequestException";

/// The `ErrorCode` that shape carries beside its message.
const BAD_REQUEST_CODE: &str = "BadRequest";

/// One emulator carrying Amazon S3 beside the Chime SDK media pipelines service over ONE
/// shared engine, exactly as the production router builds them.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_chimesdkmediapipelines_chimesdkmediapipelinesservice::EmulatedService::new(
            engine,
        ),
    );
    router
}

/// One call to the emulator's S3 front door, path-style, answered with the HTTP status.
async fn s3(
    router: &MultiServiceRouter,
    method: &str,
    path_and_query: &str,
    content_type: &str,
    body: &str,
) -> u16 {
    let request = http::Request::builder()
        .method(method)
        .uri(format!(
            "https://s3.{REGION}.amazonaws.com{path_and_query}"
        ))
        .header("host", format!("s3.{REGION}.amazonaws.com"))
        .header("content-type", content_type)
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20261128/{REGION}/s3/aws4_request, \
                 SignedHeaders=host, Signature=abc"
            ),
        )
        .body(bytes::Bytes::from(body.to_string()))
        .expect("a well-formed request");
    router.dispatch(request).await.status().as_u16()
}

/// `PUT /<bucket>` — `CreateBucket`, placing the bucket in the Region these calls are signed
/// for: a regional endpoint serves a create only for its own Region, so the request states
/// that Region as its `LocationConstraint`.
async fn create_bucket(router: &MultiServiceRouter, bucket: &str) {
    let configuration = format!(
        "<CreateBucketConfiguration \
         xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\">\
         <LocationConstraint>{REGION}</LocationConstraint>\
         </CreateBucketConfiguration>"
    );
    let status = s3(
        router,
        "PUT",
        &format!("/{bucket}"),
        "application/xml",
        &configuration,
    )
    .await;
    assert!(
        (200..300).contains(&status),
        "case setup {bucket:?}: expected the bucket to be created, got {status}"
    );
}

/// `PUT /<bucket>?policy` — `PutBucketPolicy`, carrying a document that opens the bucket to
/// the media pipelines service the way AWS documents for a concatenation sink.
async fn put_bucket_policy(router: &MultiServiceRouter, bucket: &str) {
    let document = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": "mediapipelines.chime.amazonaws.com" },
            "Action": ["s3:PutObject", "s3:PutObjectAcl"],
            "Resource": format!("arn:aws:s3:::{bucket}/*"),
        }],
    })
    .to_string();
    let status = s3(
        router,
        "PUT",
        &format!("/{bucket}?policy"),
        "application/json",
        &document,
    )
    .await;
    assert!(
        (200..300).contains(&status),
        "case setup {bucket:?}: expected the policy to be attached, got {status}"
    );
}

/// `DELETE /<bucket>?policy` — `DeleteBucketPolicy`, which leaves the bucket carrying none
/// again.
async fn delete_bucket_policy(router: &MultiServiceRouter, bucket: &str) {
    let status = s3(
        router,
        "DELETE",
        &format!("/{bucket}?policy"),
        "application/json",
        "",
    )
    .await;
    assert!(
        (200..300).contains(&status),
        "case setup {bucket:?}: expected the policy to be removed, got {status}"
    );
}

/// One restJson1 call to the media pipelines service, answered with the status and the parsed
/// body (`Value::Null` for an empty one).
async fn chime(
    router: &MultiServiceRouter,
    method: &str,
    path_and_query: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let mut builder = http::Request::builder()
        .method(method)
        .uri(format!(
            "https://media-pipelines-chime.{REGION}.amazonaws.com{path_and_query}"
        ))
        .header("host", format!("media-pipelines-chime.{REGION}.amazonaws.com"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20261128/{REGION}/chime/aws4_request, \
                 SignedHeaders=host, Signature=abc"
            ),
        );
    let payload = match &body {
        Some(value) => {
            builder = builder.header("content-type", "application/json");
            bytes::Bytes::from(serde_json::to_vec(value).expect("the test body serializes"))
        }
        None => bytes::Bytes::new(),
    };
    let response = router
        .dispatch(builder.body(payload).expect("a well-formed request"))
        .await;
    let status = response.status().as_u16();
    let raw = response.into_body();
    let parsed = if raw.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&raw).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// The error shape a refusal names, out of the restJson1 envelope's `__type`, which may carry
/// the shape's namespace.
fn error_code_of(payload: &Value) -> String {
    payload
        .get("__type")
        .and_then(Value::as_str)
        .unwrap_or("<no __type>")
        .rsplit('#')
        .next()
        .unwrap_or_default()
        .to_string()
}

/// The `Message` of a media pipelines failure body.
fn message_of(payload: &Value) -> String {
    payload
        .get("Message")
        .and_then(Value::as_str)
        .unwrap_or("<no Message>")
        .to_string()
}

/// Percent-encode a value for the `arn` query parameter of the tagging routes.
fn encode(value: &str) -> String {
    value
        .bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                char::from(byte).to_string()
            }
            other => format!("%{other:02X}"),
        })
        .collect()
}

/// A media capture pipeline, created through its own operation, whose ARN is what a
/// concatenation source names: the source of a concatenation is a capture pipeline's output.
async fn capture_pipeline_arn(router: &MultiServiceRouter) -> String {
    let (status, created) = chime(
        router,
        "POST",
        "/sdk-media-capture-pipelines",
        Some(json!({
            "SourceType": "ChimeSdkMeeting",
            "SourceArn": format!(
                "arn:aws:chime:{REGION}:{}:meeting/f8c3de3d-1fea-4d7c-a8b0-29f63c4c3454",
                engine::EMULATOR_ACCOUNT_ID
            ),
            "SinkType": "S3Bucket",
            "SinkArn": format!("arn:aws:s3:::{BUCKET_WITH_POLICY}/captures"),
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case setup: expected a capture pipeline to be created, got {status} with {created}"
    );
    created["MediaCapturePipeline"]["MediaPipelineArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case setup: a created capture pipeline carries an ARN: {created}"))
        .to_string()
}

/// The `CreateMediaConcatenationPipeline` body concatenating `source_arn` into `destination`.
fn concatenation_request(source_arn: &str, destination: &str) -> Value {
    json!({
        "Sources": [{
            "Type": "MediaCapturePipeline",
            "MediaCapturePipelineSourceConfiguration": {
                "MediaPipelineArn": source_arn,
                "ChimeSdkMeetingConfiguration": {
                    "ArtifactsConfiguration": {
                        "Audio": { "State": "Enabled" },
                        "Video": { "State": "Enabled" },
                        "Content": { "State": "Disabled" },
                        "DataChannel": { "State": "Enabled" },
                        "TranscriptionMessages": { "State": "Disabled" },
                        "MeetingEvents": { "State": "Enabled" },
                        "CompositedVideo": { "State": "Disabled" },
                    },
                },
            },
        }],
        "Sinks": [{
            "Type": "S3Bucket",
            "S3BucketSinkConfiguration": { "Destination": destination },
        }],
    })
}

/// One emulator holding every bucket state the rows name, and the capture pipeline whose ARN
/// each create concatenates.
async fn harness() -> (MultiServiceRouter, String) {
    let router = emulator();
    create_bucket(&router, BUCKET_WITH_POLICY).await;
    put_bucket_policy(&router, BUCKET_WITH_POLICY).await;
    create_bucket(&router, BUCKET_WITHOUT_POLICY).await;
    create_bucket(&router, BUCKET_POLICY_REMOVED).await;
    put_bucket_policy(&router, BUCKET_POLICY_REMOVED).await;
    delete_bucket_policy(&router, BUCKET_POLICY_REMOVED).await;
    let source_arn = capture_pipeline_arn(&router).await;
    (router, source_arn)
}

/// One row: the destination the sink names and the sentence the create is refused with
/// (`None` for a create that is minted).
struct Row {
    case: &'static str,
    destination: String,
    refusal: Option<&'static str>,
}

/// Every row, spanning what the object store holds at the address the sink named.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a bucket carrying a policy",
            destination: format!("arn:aws:s3:::{BUCKET_WITH_POLICY}"),
            refusal: None,
        },
        Row {
            case: "a prefix under a bucket carrying a policy",
            destination: format!("arn:aws:s3:::{BUCKET_WITH_POLICY}/meetings/2026/01"),
            refusal: None,
        },
        Row {
            case: "a bucket carrying no policy",
            destination: format!("arn:aws:s3:::{BUCKET_WITHOUT_POLICY}"),
            refusal: Some(NO_SUCH_BUCKET_POLICY_MESSAGE),
        },
        Row {
            case: "a prefix under a bucket carrying no policy",
            destination: format!("arn:aws:s3:::{BUCKET_WITHOUT_POLICY}/meetings"),
            refusal: Some(NO_SUCH_BUCKET_POLICY_MESSAGE),
        },
        Row {
            case: "a bucket whose policy was deleted again",
            destination: format!("arn:aws:s3:::{BUCKET_POLICY_REMOVED}"),
            refusal: Some(NO_SUCH_BUCKET_POLICY_MESSAGE),
        },
        Row {
            case: "a bucket the object store does not hold",
            destination: format!("arn:aws:s3:::{BUCKET_ABSENT}"),
            refusal: Some(NO_SUCH_BUCKET_MESSAGE),
        },
    ]
}

#[tokio::test]
async fn the_sink_buckets_policy_decides_whether_a_concatenation_pipeline_is_minted() {
    let (router, source_arn) = harness().await;
    let mut minted: BTreeSet<String> = BTreeSet::new();

    for row in rows() {
        let case = row.case;
        let request = concatenation_request(&source_arn, &row.destination);
        let (status, payload) = chime(
            &router,
            "POST",
            "/sdk-media-concatenation-pipelines",
            Some(request.clone()),
        )
        .await;

        match row.refusal {
            Some(expected) => {
                assert_eq!(
                    status, 400,
                    "case {case:?}: expected HTTP 400, got {status} with {payload}"
                );
                assert_eq!(
                    error_code_of(&payload),
                    BAD_REQUEST,
                    "case {case:?}: expected {BAD_REQUEST}, got {payload}"
                );
                assert_eq!(
                    message_of(&payload),
                    expected,
                    "case {case:?}: expected {expected:?}, got {payload}"
                );
                assert_eq!(
                    payload.get("Code"),
                    Some(&json!(BAD_REQUEST_CODE)),
                    "case {case:?}: expected the {BAD_REQUEST_CODE} error code, got {payload}"
                );
            }
            None => {
                assert_eq!(
                    status, 201,
                    "case {case:?}: expected HTTP 201, got {status} with {payload}"
                );
                let pipeline = &payload["MediaConcatenationPipeline"];
                let id = pipeline["MediaPipelineId"].as_str().unwrap_or_else(|| {
                    panic!("case {case:?}: a created pipeline carries an id: {payload}")
                });
                let arn = pipeline["MediaPipelineArn"].as_str().unwrap_or_else(|| {
                    panic!("case {case:?}: a created pipeline carries an ARN: {payload}")
                });
                assert_eq!(
                    arn,
                    format!(
                        "arn:aws:chime:{REGION}:{}:media-pipeline/{id}",
                        engine::EMULATOR_ACCOUNT_ID
                    ),
                    "case {case:?}: expected the minted id in the pipeline's own ARN, got \
                     {payload}"
                );
                assert_eq!(
                    pipeline.get("Status"),
                    Some(&json!("Initializing")),
                    "case {case:?}: expected a pipeline that is still initializing, got {payload}"
                );
                assert_eq!(
                    pipeline.get("Sinks"),
                    request.get("Sinks"),
                    "case {case:?}: expected the submitted sinks, got {payload}"
                );
                assert_eq!(
                    pipeline.get("Sources"),
                    request.get("Sources"),
                    "case {case:?}: expected the submitted sources, got {payload}"
                );

                // Round trip: the stored record is what every later read renders from.
                let (read_status, read_back) =
                    chime(&router, "GET", &format!("/sdk-media-pipelines/{id}"), None).await;
                assert_eq!(
                    read_status, 200,
                    "case {case:?}: expected the stored pipeline to be readable, got \
                     {read_status} with {read_back}"
                );
                let read = &read_back["MediaPipeline"]["MediaConcatenationPipeline"];
                assert_eq!(
                    read.get("MediaPipelineArn"),
                    Some(&json!(arn)),
                    "case {case:?}: expected the concatenation member of the read to carry the \
                     created ARN, got {read_back}"
                );
                assert_eq!(
                    read.get("Sinks"),
                    request.get("Sinks"),
                    "case {case:?}: expected the stored sinks, got {read_back}"
                );
                // The status the read reports is the stored one or the transition the clock
                // owed; no other value is this pipeline's.
                let status_read = read["Status"].as_str().unwrap_or("<no Status>");
                assert!(
                    status_read == "Initializing" || status_read == "InProgress",
                    "case {case:?}: expected an initializing or running pipeline, got \
                     {status_read:?} in {read_back}"
                );
                // The read populates the member for the kind the id names and no other.
                for other in [
                    "MediaCapturePipeline",
                    "MediaLiveConnectorPipeline",
                    "MediaInsightsPipeline",
                    "MediaStreamPipeline",
                ] {
                    assert!(
                        read_back["MediaPipeline"].get(other).is_none(),
                        "case {case:?}: expected only the concatenation member, got {other} in \
                         {read_back}"
                    );
                }
                minted.insert(id.to_string());
            }
        }
    }

    // The listing is the store: exactly the pipelines whose sink resolved are there beside the
    // capture pipeline the sources name, so no refused create wrote anything.
    let (status, listed) = chime(&router, "GET", "/sdk-media-pipelines", None).await;
    assert_eq!(
        status, 200,
        "case refused-creates-store-nothing: expected ListMediaPipelines to answer, got \
         {status} with {listed}"
    );
    let ids: BTreeSet<String> = listed["MediaPipelines"]
        .as_array()
        .unwrap_or_else(|| panic!("a MediaPipelines array: {listed}"))
        .iter()
        .filter_map(|summary| summary["MediaPipelineId"].as_str().map(str::to_string))
        .collect();
    let capture_id = source_arn
        .rsplit('/')
        .next()
        .expect("the capture pipeline's ARN carries its id")
        .to_string();
    let mut expected = minted.clone();
    expected.insert(capture_id);
    assert_eq!(
        ids, expected,
        "case refused-creates-store-nothing: expected only the minted pipelines, got {listed}"
    );
}

/// A well-formed `MediaPipelineId` (a 36-character GUID) that no create in this suite mints,
/// for the "well-formed but unknown source" row.
const UNKNOWN_PIPELINE_ID: &str = "8f14e45f-ceea-467a-9ba1-3d1e2b3c4d5e";

/// `DELETE /sdk-media-capture-pipelines/<id>` — what leaves the account holding no capture
/// pipeline under that id again.
async fn delete_capture_pipeline(router: &MultiServiceRouter, id: &str) {
    let (status, body) = chime(
        router,
        "DELETE",
        &format!("/sdk-media-capture-pipelines/{id}"),
        None,
    )
    .await;
    assert_eq!(
        status, 204,
        "case setup {id:?}: expected the capture pipeline to be deleted, got {status} with \
         {body}"
    );
}

#[tokio::test]
async fn the_source_must_name_a_capture_pipeline_this_account_holds() {
    let (router, held_source) = harness().await;
    let granted_sink = format!("arn:aws:s3:::{BUCKET_WITH_POLICY}");

    // A second capture pipeline, deleted again: its ARN is well formed and was minted by this
    // service, and the account holds nothing under it any more.
    let deleted_source = capture_pipeline_arn(&router).await;
    let deleted_id = deleted_source
        .rsplit('/')
        .next()
        .expect("the capture pipeline's ARN carries its id")
        .to_string();
    delete_capture_pipeline(&router, &deleted_id).await;

    let unknown_source = format!(
        "arn:aws:chime:{REGION}:{}:media-pipeline/{UNKNOWN_PIPELINE_ID}",
        engine::EMULATOR_ACCOUNT_ID
    );
    let other_resource_type = format!(
        "arn:aws:chime:{REGION}:{}:media-insights-pipeline-configuration/analytics",
        engine::EMULATOR_ACCOUNT_ID
    );
    // (case, the source ARN, whether the create is minted)
    let rows: Vec<(&str, String, bool)> = vec![
        (
            "the capture pipeline this account holds",
            held_source.clone(),
            true,
        ),
        ("a capture pipeline since deleted", deleted_source, false),
        (
            "a well-formed media pipeline ARN nothing was created under",
            unknown_source,
            false,
        ),
        (
            "another resource type of this service",
            other_resource_type,
            false,
        ),
        (
            "a value that names no media pipeline at all",
            format!("arn:aws:s3:::{BUCKET_WITH_POLICY}"),
            false,
        ),
    ];

    let mut minted: BTreeSet<String> = BTreeSet::new();
    for (case, source, is_minted) in rows {
        let (status, payload) = chime(
            &router,
            "POST",
            "/sdk-media-concatenation-pipelines",
            Some(concatenation_request(&source, &granted_sink)),
        )
        .await;
        if is_minted {
            assert_eq!(
                status, 201,
                "case {case:?}: expected HTTP 201, got {status} with {payload}"
            );
            let id = payload["MediaConcatenationPipeline"]["MediaPipelineId"]
                .as_str()
                .unwrap_or_else(|| {
                    panic!("case {case:?}: a created pipeline carries an id: {payload}")
                });
            minted.insert(id.to_string());
            continue;
        }
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} with {payload}"
        );
        assert_eq!(
            error_code_of(&payload),
            BAD_REQUEST,
            "case {case:?}: expected {BAD_REQUEST}, got {payload}"
        );
        // Fixed text around the identifier the request carried, which is the only variable
        // part of this refusal.
        let expected = format!("Media capture pipeline {source} does not exist");
        assert_eq!(
            message_of(&payload),
            expected,
            "case {case:?}: expected {expected:?}, got {payload}"
        );
    }

    // The sink is resolved FIRST: a create that fails both is refused for its sink, so the
    // source refusal never masks what the object store answered.
    let (status, payload) = chime(
        &router,
        "POST",
        "/sdk-media-concatenation-pipelines",
        Some(concatenation_request(
            &format!(
                "arn:aws:chime:{REGION}:{}:media-pipeline/{UNKNOWN_PIPELINE_ID}",
                engine::EMULATOR_ACCOUNT_ID
            ),
            &format!("arn:aws:s3:::{BUCKET_WITHOUT_POLICY}"),
        )),
    )
    .await;
    assert_eq!(
        status, 400,
        "case both-unresolved: expected HTTP 400, got {status} with {payload}"
    );
    assert_eq!(
        message_of(&payload),
        NO_SUCH_BUCKET_POLICY_MESSAGE,
        "case both-unresolved: expected the sink to be resolved first, got {payload}"
    );

    // Nothing a refused create names is in the store: the only concatenation pipeline listed
    // is the one that resolved, beside the capture pipeline the sources name.
    let (status, listed) = chime(&router, "GET", "/sdk-media-pipelines", None).await;
    assert_eq!(
        status, 200,
        "case refused-creates-store-nothing: expected ListMediaPipelines to answer, got \
         {status} with {listed}"
    );
    let ids: BTreeSet<String> = listed["MediaPipelines"]
        .as_array()
        .unwrap_or_else(|| panic!("a MediaPipelines array: {listed}"))
        .iter()
        .filter_map(|summary| summary["MediaPipelineId"].as_str().map(str::to_string))
        .collect();
    let mut expected = minted;
    expected.insert(
        held_source
            .rsplit('/')
            .next()
            .expect("the capture pipeline's ARN carries its id")
            .to_string(),
    );
    assert_eq!(
        ids, expected,
        "case refused-creates-store-nothing: expected only the minted pipelines, got {listed}"
    );
}

#[tokio::test]
async fn a_replayed_request_token_answers_with_the_pipeline_the_first_create_minted() {
    let (router, source_arn) = harness().await;
    let request = {
        let mut body = concatenation_request(&source_arn, &format!("arn:aws:s3:::{BUCKET_WITH_POLICY}"));
        body["ClientRequestToken"] = json!("concat-token-1");
        body["Tags"] = json!([{ "Key": "meeting", "Value": "weekly" }]);
        body
    };

    let (status, first) = chime(
        &router,
        "POST",
        "/sdk-media-concatenation-pipelines",
        Some(request.clone()),
    )
    .await;
    assert_eq!(
        status, 201,
        "case first-create: expected HTTP 201, got {status} with {first}"
    );
    let (status, replay) = chime(
        &router,
        "POST",
        "/sdk-media-concatenation-pipelines",
        Some(request),
    )
    .await;
    assert_eq!(
        status, 201,
        "case replayed-token: expected HTTP 201, got {status} with {replay}"
    );
    assert_eq!(
        replay["MediaConcatenationPipeline"]["MediaPipelineId"],
        first["MediaConcatenationPipeline"]["MediaPipelineId"],
        "case replayed-token: expected the pipeline the first create minted, got {replay}"
    );

    // One pipeline was minted, not two: the concatenation pipelines in the listing are
    // exactly one beside the capture pipeline the source names.
    let (status, listed) = chime(&router, "GET", "/sdk-media-pipelines", None).await;
    assert_eq!(
        status, 200,
        "case replayed-token: expected ListMediaPipelines to answer, got {status} with {listed}"
    );
    assert_eq!(
        listed["MediaPipelines"].as_array().map(Vec::len),
        Some(2),
        "case replayed-token: expected the capture pipeline and one concatenation pipeline, \
         got {listed}"
    );

    // The tags the create carried are the resource's own, read through the tagging route that
    // serves every resource of the family.
    let arn = first["MediaConcatenationPipeline"]["MediaPipelineArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case replayed-token: a created pipeline carries an ARN: {first}"));
    let (status, tags) = chime(&router, "GET", &format!("/tags?arn={}", encode(arn)), None).await;
    assert_eq!(
        status, 200,
        "case create-time-tags: expected ListTagsForResource to answer, got {status} with {tags}"
    );
    assert_eq!(
        tags.get("Tags"),
        Some(&json!([{ "Key": "meeting", "Value": "weekly" }])),
        "case create-time-tags: expected the tags the create carried, got {tags}"
    );
}
