// SPDX-License-Identifier: CC0-1.0

//! The media concatenation pipeline lifecycle, end to end over HTTP.
//!
//! Every assertion here goes through the wire: the suite builds the real
//! `MultiServiceRouter`, mounts this service on one shared engine, and dispatches
//! `http::Request`s, so what it pins is the emulator's HTTP behaviour and not an internal
//! helper.
//!
//! The rules under test, each asserted over a TABLE of inputs rather than one row:
//!
//! * a create MINTS and PERSISTS a concatenation pipeline, keeping the sources and sinks the
//!   caller submitted, and every later read of that id renders from the stored record;
//! * the SOURCE has to name a media capture pipeline this account holds: an ARN naming one
//!   never created, one since deleted, another resource type of this service or no media
//!   pipeline at all is refused with the modelled `BadRequestException`, and nothing is
//!   persisted for it;
//! * a repeated `ClientRequestToken` answers with the pipeline the first create minted;
//! * the tags a create carried are the resource's own, through the family's tagging route.
//!
//! The OTHER half of what a create resolves — the policy on the bucket its sink names, which
//! the object store owns — needs that service mounted beside this one, so it lives in the
//! cross-service suite `core/router/tests/all/chime_media_concatenation_sink_bucket_policy.rs`.
//! With no object store mounted here, nothing is established about that policy and the create
//! is not refused for it, which is the rule every cross-service pre-condition of this tree
//! follows: a refusal has to be grounded in what the owning service answered.

use std::collections::BTreeSet;
use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_chimesdkmediapipelines_chimesdkmediapipelinesservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The region the suite signs for. The ARN a create derives must carry it, so it is
/// deliberately NOT the emulator's `us-east-1` default.
const REGION: &str = "us-west-2";

/// The canonical placeholder account every emulated ARN carries
/// (`engine::EMULATOR_ACCOUNT_ID`).
const ACCOUNT: &str = "000000000000";

/// A well-formed `MediaPipelineId` (a 36-character GUID) that no create in this suite mints.
const UNKNOWN_ID: &str = "8f14e45f-ceea-467a-9ba1-3d1e2b3c4d5e";

/// The bucket a sink in this suite writes into. Nothing resolves it here — no object store is
/// mounted beside this service — so it is only the value the record keeps.
const SINK_BUCKET: &str = "chime-concat-artifacts";

/// One request/response round trip through the router.
struct Emulator {
    router: MultiServiceRouter,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        router.register_service(EmulatedService::new(engine));
        Self { router }
    }

    /// Dispatch one request and return its status and parsed body (`Value::Null` for an empty
    /// body, which is what a 204 carries).
    async fn call(&self, method: &str, path_and_query: &str, body: Option<Value>) -> Response {
        let payload = body.map_or_else(Vec::new, |b| {
            serde_json::to_vec(&b).expect("a JSON value serializes")
        });
        let request = http::Request::builder()
            .method(method)
            .uri(format!(
                "https://media-pipelines-chime.{REGION}.amazonaws.com{path_and_query}"
            ))
            .header("content-type", "application/json")
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 Credential=AKIDTESTSUITE/20261128/{REGION}/chime/\
                     aws4_request, SignedHeaders=host;x-amz-date, Signature=deadbeef"
                ),
            )
            .body(Bytes::from(payload))
            .expect("a well-formed request");

        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let raw = response.into_body();
        let body = if raw.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&raw).unwrap_or_else(|e| {
                panic!(
                    "{method} {path_and_query} answered {status} with a non-JSON body: {e}: {}",
                    String::from_utf8_lossy(&raw)
                )
            })
        };
        Response { status, body }
    }

    /// `POST /sdk-media-concatenation-pipelines`.
    async fn create_concatenation(&self, input: Value) -> Response {
        self.call("POST", "/sdk-media-concatenation-pipelines", Some(input))
            .await
    }

    /// A media capture pipeline, created through its own operation: its ARN is what a
    /// concatenation source names, because a concatenation reads a capture pipeline's output.
    async fn capture_pipeline_arn(&self) -> String {
        let created = self
            .call(
                "POST",
                "/sdk-media-capture-pipelines",
                Some(json!({
                    "SourceType": "ChimeSdkMeeting",
                    "SourceArn": format!(
                        "arn:aws:chime:{REGION}:{ACCOUNT}:meeting/\
                         f8c3de3d-1fea-4d7c-a8b0-29f63c4c3454"
                    ),
                    "SinkType": "S3Bucket",
                    "SinkArn": format!("arn:aws:s3:::{SINK_BUCKET}/captures"),
                })),
            )
            .await;
        assert_eq!(
            created.status, 201,
            "case setup: expected a capture pipeline to be created, got {} with {}",
            created.status, created.body
        );
        created.body["MediaCapturePipeline"]["MediaPipelineArn"]
            .as_str()
            .unwrap_or_else(|| {
                panic!(
                    "case setup: a created capture pipeline carries an ARN: {}",
                    created.body
                )
            })
            .to_string()
    }
}

#[derive(Debug)]
struct Response {
    status: u16,
    body: Value,
}

/// The `Message` of a failure body.
fn message_of(body: &Value) -> String {
    body.get("Message")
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

/// The `CreateMediaConcatenationPipeline` body concatenating `source_arn` into `destination`.
///
/// Every `ArtifactsConcatenationConfiguration` member is required by the model, and each
/// carries the state the caller asked for, so the states below are deliberately mixed: what
/// the create stores is the configuration as submitted.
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

#[tokio::test]
async fn a_created_concatenation_pipeline_is_persisted_and_read_back() {
    let emulator = Emulator::new();
    let source_arn = emulator.capture_pipeline_arn().await;
    // (case, the destination the sink names) — the destination forms a sink is written with.
    let rows = [
        ("the bucket itself", format!("arn:aws:s3:::{SINK_BUCKET}")),
        (
            "a prefix under the bucket",
            format!("arn:aws:s3:::{SINK_BUCKET}/meetings/2026/01"),
        ),
    ];

    let mut minted: BTreeSet<String> = BTreeSet::new();
    for (case, destination) in rows {
        let request = concatenation_request(&source_arn, &destination);
        let created = emulator.create_concatenation(request.clone()).await;
        assert_eq!(
            created.status, 201,
            "case {case:?}: expected HTTP 201, got {} with {}",
            created.status, created.body
        );
        let pipeline = &created.body["MediaConcatenationPipeline"];
        let id = pipeline["MediaPipelineId"].as_str().unwrap_or_else(|| {
            panic!(
                "case {case:?}: a created pipeline carries an id: {}",
                created.body
            )
        });
        assert_eq!(
            pipeline.get("MediaPipelineArn"),
            Some(&json!(format!(
                "arn:aws:chime:{REGION}:{ACCOUNT}:media-pipeline/{id}"
            ))),
            "case {case:?}: expected the minted id in the pipeline's own ARN, got {}",
            created.body
        );
        assert_eq!(
            pipeline.get("Status"),
            Some(&json!("Initializing")),
            "case {case:?}: expected a pipeline that is still initializing, got {}",
            created.body
        );
        assert_eq!(
            pipeline.get("Sources"),
            request.get("Sources"),
            "case {case:?}: expected the submitted sources, got {}",
            created.body
        );
        assert_eq!(
            pipeline.get("Sinks"),
            request.get("Sinks"),
            "case {case:?}: expected the submitted sinks, got {}",
            created.body
        );
        assert!(
            minted.insert(id.to_string()),
            "case {case:?}: expected a freshly minted id, got {id:?} twice"
        );

        // Round trip: the stored record is what every later read renders from, and only the
        // member for the kind the id names is populated.
        let read = emulator
            .call("GET", &format!("/sdk-media-pipelines/{id}"), None)
            .await;
        assert_eq!(
            read.status, 200,
            "case {case:?}: expected the stored pipeline to be readable, got {} with {}",
            read.status, read.body
        );
        let concatenation = &read.body["MediaPipeline"]["MediaConcatenationPipeline"];
        assert_eq!(
            concatenation.get("MediaPipelineId"),
            Some(&json!(id)),
            "case {case:?}: expected the created id, got {}",
            read.body
        );
        assert_eq!(
            concatenation.get("Sinks"),
            request.get("Sinks"),
            "case {case:?}: expected the stored sinks, got {}",
            read.body
        );
        assert_eq!(
            concatenation.get("Sources"),
            request.get("Sources"),
            "case {case:?}: expected the stored sources, got {}",
            read.body
        );
        for other in [
            "MediaCapturePipeline",
            "MediaLiveConnectorPipeline",
            "MediaInsightsPipeline",
            "MediaStreamPipeline",
        ] {
            assert!(
                read.body["MediaPipeline"].get(other).is_none(),
                "case {case:?}: expected only the concatenation member, got {other} in {}",
                read.body
            );
        }
        // The status a later read reports is the stored one or the transition the clock owed;
        // no other value is this pipeline's.
        let status_read = concatenation["Status"].as_str().unwrap_or("<no Status>");
        assert!(
            status_read == "Initializing" || status_read == "InProgress",
            "case {case:?}: expected an initializing or running pipeline, got {status_read:?} \
             in {}",
            read.body
        );
    }

    // The listing reads over every kind the store holds: the capture pipeline the sources name
    // is there beside the concatenation pipelines, each exactly once.
    let listed = emulator.call("GET", "/sdk-media-pipelines", None).await;
    assert_eq!(
        listed.status, 200,
        "case listing: expected ListMediaPipelines to answer, got {} with {}",
        listed.status, listed.body
    );
    let ids: BTreeSet<String> = listed.body["MediaPipelines"]
        .as_array()
        .unwrap_or_else(|| panic!("a MediaPipelines array: {}", listed.body))
        .iter()
        .filter_map(|summary| summary["MediaPipelineId"].as_str().map(str::to_string))
        .collect();
    let mut expected = minted.clone();
    expected.insert(id_of(&source_arn));
    assert_eq!(
        ids, expected,
        "case listing: expected every created pipeline exactly once, got {}",
        listed.body
    );
}

/// The `MediaPipelineId` an ARN this service minted carries.
fn id_of(media_pipeline_arn: &str) -> String {
    media_pipeline_arn
        .rsplit('/')
        .next()
        .expect("a media pipeline ARN carries its id")
        .to_string()
}

#[tokio::test]
async fn the_source_must_name_a_capture_pipeline_this_account_holds() {
    let emulator = Emulator::new();
    let held = emulator.capture_pipeline_arn().await;
    let destination = format!("arn:aws:s3:::{SINK_BUCKET}");

    // A second capture pipeline, deleted again: its ARN is one this service minted, and the
    // account holds nothing under it any more.
    let deleted = emulator.capture_pipeline_arn().await;
    let removed = emulator
        .call(
            "DELETE",
            &format!("/sdk-media-capture-pipelines/{}", id_of(&deleted)),
            None,
        )
        .await;
    assert_eq!(
        removed.status, 204,
        "case setup: expected the capture pipeline to be deleted, got {} with {}",
        removed.status, removed.body
    );

    // (case, the source ARN, whether the create is minted)
    let rows: Vec<(&str, String, bool)> = vec![
        ("the capture pipeline this account holds", held.clone(), true),
        ("a capture pipeline since deleted", deleted, false),
        (
            "a well-formed media pipeline ARN nothing was created under",
            format!("arn:aws:chime:{REGION}:{ACCOUNT}:media-pipeline/{UNKNOWN_ID}"),
            false,
        ),
        (
            "another resource type of this service",
            format!(
                "arn:aws:chime:{REGION}:{ACCOUNT}:media-insights-pipeline-configuration/analytics"
            ),
            false,
        ),
        (
            "a value that names no media pipeline at all",
            format!("arn:aws:s3:::{SINK_BUCKET}"),
            false,
        ),
    ];

    let mut minted: BTreeSet<String> = BTreeSet::new();
    for (case, source, is_minted) in rows {
        let answered = emulator
            .create_concatenation(concatenation_request(&source, &destination))
            .await;
        if is_minted {
            assert_eq!(
                answered.status, 201,
                "case {case:?}: expected HTTP 201, got {} with {}",
                answered.status, answered.body
            );
            let id = answered.body["MediaConcatenationPipeline"]["MediaPipelineId"]
                .as_str()
                .unwrap_or_else(|| {
                    panic!(
                        "case {case:?}: a created pipeline carries an id: {}",
                        answered.body
                    )
                });
            minted.insert(id.to_string());
            continue;
        }
        assert_eq!(
            answered.status, 400,
            "case {case:?}: expected HTTP 400, got {} with {}",
            answered.status, answered.body
        );
        assert_eq!(
            answered.body.get("Code"),
            Some(&json!("BadRequest")),
            "case {case:?}: expected the BadRequest error code, got {}",
            answered.body
        );
        // Fixed text around the identifier the request carried, which is the only variable
        // part of this refusal.
        let expected = format!("Media capture pipeline {source} does not exist");
        assert_eq!(
            message_of(&answered.body),
            expected,
            "case {case:?}: expected {expected:?}, got {}",
            answered.body
        );
    }

    // A refused create persists nothing: the store holds only the pipeline that resolved,
    // beside the capture pipeline its source names.
    let listed = emulator.call("GET", "/sdk-media-pipelines", None).await;
    assert_eq!(
        listed.status, 200,
        "case refused-creates-store-nothing: expected ListMediaPipelines to answer, got {} with \
         {}",
        listed.status, listed.body
    );
    let ids: BTreeSet<String> = listed.body["MediaPipelines"]
        .as_array()
        .unwrap_or_else(|| panic!("a MediaPipelines array: {}", listed.body))
        .iter()
        .filter_map(|summary| summary["MediaPipelineId"].as_str().map(str::to_string))
        .collect();
    let mut expected = minted;
    expected.insert(id_of(&held));
    assert_eq!(
        ids, expected,
        "case refused-creates-store-nothing: expected only the minted pipelines, got {}",
        listed.body
    );
}

#[tokio::test]
async fn a_replayed_request_token_answers_with_the_pipeline_the_first_create_minted() {
    let emulator = Emulator::new();
    let source_arn = emulator.capture_pipeline_arn().await;
    let request = {
        let mut body = concatenation_request(&source_arn, &format!("arn:aws:s3:::{SINK_BUCKET}"));
        body["ClientRequestToken"] = json!("concat-token-1");
        body["Tags"] = json!([
            { "Key": "meeting", "Value": "weekly" },
            { "Key": "retention", "Value": "" },
        ]);
        body
    };

    let first = emulator.create_concatenation(request.clone()).await;
    assert_eq!(
        first.status, 201,
        "case first-create: expected HTTP 201, got {} with {}",
        first.status, first.body
    );
    let replay = emulator.create_concatenation(request).await;
    assert_eq!(
        replay.status, 201,
        "case replayed-token: expected HTTP 201, got {} with {}",
        replay.status, replay.body
    );
    assert_eq!(
        replay.body["MediaConcatenationPipeline"]["MediaPipelineId"],
        first.body["MediaConcatenationPipeline"]["MediaPipelineId"],
        "case replayed-token: expected the pipeline the first create minted, got {}",
        replay.body
    );

    // One pipeline was minted, not two: the listing holds it beside the capture pipeline.
    let listed = emulator.call("GET", "/sdk-media-pipelines", None).await;
    assert_eq!(
        listed.body["MediaPipelines"].as_array().map(Vec::len),
        Some(2),
        "case replayed-token: expected the capture pipeline and one concatenation pipeline, got \
         {}",
        listed.body
    );

    // The tags the create carried are the resource's own, read through the tagging route that
    // serves every resource of the family.
    let arn = first.body["MediaConcatenationPipeline"]["MediaPipelineArn"]
        .as_str()
        .unwrap_or_else(|| {
            panic!(
                "case create-time-tags: a created pipeline carries an ARN: {}",
                first.body
            )
        });
    let tags = emulator
        .call("GET", &format!("/tags?arn={}", encode(arn)), None)
        .await;
    assert_eq!(
        tags.status, 200,
        "case create-time-tags: expected ListTagsForResource to answer, got {} with {}",
        tags.status, tags.body
    );
    assert_eq!(
        tags.body.get("Tags"),
        Some(&json!([
            { "Key": "meeting", "Value": "weekly" },
            { "Key": "retention", "Value": "" },
        ])),
        "case create-time-tags: expected the tags the create carried, got {}",
        tags.body
    );
}
