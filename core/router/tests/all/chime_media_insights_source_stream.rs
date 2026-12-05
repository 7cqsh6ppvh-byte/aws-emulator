// SPDX-License-Identifier: CC0-1.0

//! What `CreateMediaInsightsPipeline` RESOLVES before it starts a pipeline: the Kinesis Video
//! Streams the runtime configuration names as the pipeline's media source.
//!
//! RULE: a media insights pipeline is started only for source streams Kinesis Video Streams
//! itself holds — every `StreamArn` of `KinesisVideoStreamSourceRuntimeConfiguration$Streams`
//! and of `KinesisVideoStreamRecordingSourceRuntimeConfiguration$Streams` is resolved there
//! before anything is minted — and a start naming one that service holds no stream under is
//! refused with the modelled `NotFoundException` (HTTP 404), with no pipeline left behind.
//!
//! The rows below span what the owning control plane holds at the ARN the source named rather
//! than one recorded stream: a stream created a moment ago, that same stream named as the
//! recording source, a name nothing was ever created under, the ARN of a stream whose delete
//! has completed, an ARN of the same stream name under a different creation stamp, Region and
//! account, an ARN naming another resource type of that service, a pair of streams of which
//! only the second is absent, and a start naming no stream at all. The 404's sentence is this
//! service's own, so the suite imports its constant rather than restating it.
//!
//! Two services over ONE engine, dispatched through the real `MultiServiceRouter`, so what is
//! pinned is the emulator's HTTP behaviour across the hop and not an internal helper.

use std::time::Duration;

use serde_json::{json, Value};
use service_com_amazonaws_chimesdkmediapipelines_chimesdkmediapipelinesservice::state::NOT_FOUND_MESSAGE;
use smithy_server_runtime::MultiServiceRouter;

/// The Region every request below is signed for, and the Region the streams are created in.
/// Deliberately not the emulator's `us-east-1` default, so the ARNs the creates derive are
/// shown to carry the Region the caller signed for.
const REGION: &str = "us-west-2";

/// The error shape a start naming an unheld stream carries, and the `ErrorCode` that shape
/// carries beside its message. Source:
/// `smithy_query(query="operation",operation="CreateMediaInsightsPipeline")` and
/// `smithy_query(query="shape",shape="ErrorCode")`.
const NOT_FOUND: &str = "NotFoundException";
const NOT_FOUND_CODE: &str = "NotFound";

/// One emulator carrying Kinesis Video Streams beside the Chime SDK media pipelines service
/// over ONE shared engine, exactly as the production router builds them.
fn emulator() -> MultiServiceRouter {
    let engine: std::sync::Arc<engine::InMemoryEngine> =
        std::sync::Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_kinesisvideo_kinesisvideo_20170930::EmulatedService::new(
            std::sync::Arc::clone(&engine),
        ),
    );
    router.register_service(
        service_com_amazonaws_chimesdkmediapipelines_chimesdkmediapipelinesservice::EmulatedService::new(
            engine,
        ),
    );
    router
}

/// One restJson1 call to a service of this emulator, answered with the status and the parsed
/// body (`Value::Null` for an empty one). `signing_name` and `host` are what route it.
async fn call(
    router: &MultiServiceRouter,
    method: &str,
    host: &str,
    signing_name: &str,
    path: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let mut builder = http::Request::builder()
        .method(method)
        .uri(format!("https://{host}{path}"))
        .header("host", host)
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20261201/{REGION}/{signing_name}/aws4_request, \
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

/// One call to this emulator's Kinesis Video Streams control plane.
async fn kinesis_video(
    router: &MultiServiceRouter,
    path: &str,
    body: Value,
) -> (u16, Value) {
    call(
        router,
        "POST",
        &format!("kinesisvideo.{REGION}.amazonaws.com"),
        "kinesisvideo",
        path,
        Some(body),
    )
    .await
}

/// One call to this emulator's Chime SDK media pipelines service.
async fn chime(
    router: &MultiServiceRouter,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> (u16, Value) {
    call(
        router,
        method,
        &format!("media-pipelines-chime.{REGION}.amazonaws.com"),
        "chime",
        path,
        body,
    )
    .await
}

/// `CreateStream` in the owning control plane, answered with the `StreamARN` that service
/// minted — the value a source runtime configuration then names.
async fn create_stream(router: &MultiServiceRouter, name: &str) -> String {
    let (status, created) = kinesis_video(
        router,
        "/createStream",
        json!({ "StreamName": name, "MediaType": "audio/pcm", "DataRetentionInHours": 1 }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case setup {name:?}: expected the stream to be created, got {status} with {created}"
    );
    created["StreamARN"]
        .as_str()
        .unwrap_or_else(|| panic!("case setup {name:?}: a created stream carries an ARN: {created}"))
        .to_string()
}

/// A media insights pipeline configuration a start can run: one transcription processor and one
/// insights sink, which is the pairing the element rules require.
async fn configuration_arn(router: &MultiServiceRouter, name: &str) -> String {
    let (status, created) = chime(
        router,
        "POST",
        "/media-insights-pipeline-configurations",
        Some(json!({
            "MediaInsightsPipelineConfigurationName": name,
            "ResourceAccessRoleArn": format!(
                "arn:aws:iam::{}:role/media-insights-access",
                engine::EMULATOR_ACCOUNT_ID
            ),
            "Elements": [
                {
                    "Type": "AmazonTranscribeProcessor",
                    "AmazonTranscribeProcessorConfiguration": { "LanguageCode": "en-US" },
                },
                {
                    "Type": "KinesisDataStreamSink",
                    "KinesisDataStreamSinkConfiguration": {
                        "InsightsTarget": format!(
                            "arn:aws:kinesis:{REGION}:{}:stream/insights",
                            engine::EMULATOR_ACCOUNT_ID
                        ),
                    },
                },
            ],
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case setup {name:?}: expected the configuration to be created, got {status} with {created}"
    );
    created["MediaInsightsPipelineConfiguration"]["MediaInsightsPipelineConfigurationArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case setup {name:?}: a configuration carries an ARN: {created}"))
        .to_string()
}

/// A source runtime configuration naming `arns`, with the encoding and sample rate the model
/// requires beside them.
fn source_configuration(arns: &[&str]) -> Value {
    json!({
        "Streams": arns
            .iter()
            .map(|arn| json!({
                "StreamArn": arn,
                "StreamChannelDefinition": { "NumberOfChannels": 1 },
            }))
            .collect::<Vec<Value>>(),
        "MediaEncoding": "pcm",
        "MediaSampleRate": 8000,
    })
}

/// A recording source runtime configuration naming `arn`, with the fragment selector the model
/// requires beside it.
fn recording_configuration(arn: &str) -> Value {
    json!({
        "Streams": [{ "StreamArn": arn }],
        "FragmentSelector": {
            "FragmentSelectorType": "ProducerTimestamp",
            "TimestampRange": { "StartTimestamp": 0, "EndTimestamp": 1 },
        },
    })
}

/// Delete the stream `stream_arn` names and wait until the owning control plane reports it
/// gone, which is when its own clock has taken the marked record out of the store.
///
/// Polled for the CONDITION — `DescribeStream` answering 404 — rather than for a span, under a
/// deadline generous enough that a loaded host does not decide the outcome.
async fn delete_stream_and_wait(router: &MultiServiceRouter, stream_arn: &str) {
    let (status, deleted) = kinesis_video(
        router,
        "/deleteStream",
        json!({ "StreamARN": stream_arn }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case setup: expected the stream to be deleted, got {status} with {deleted}"
    );
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        let (status, described) = kinesis_video(
            router,
            "/describeStream",
            json!({ "StreamARN": stream_arn }),
        )
        .await;
        if status == 404 {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "case setup: the deleted stream is still reported by its own control plane: \
             {status} with {described}"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

/// One row: what the pipeline's runtime configuration names, and whether the start is refused.
struct Row {
    case: &'static str,
    /// The `KinesisVideoStreamSourceRuntimeConfiguration` the start carries, if any.
    source: Option<Value>,
    /// The `KinesisVideoStreamRecordingSourceRuntimeConfiguration` the start carries, if any.
    recording: Option<Value>,
    /// `true` for a row the control plane holds no stream for, which is refused.
    refused: bool,
}

/// RULE: every source stream a start names is resolved where Kinesis Video Streams holds it;
/// one it holds none under is the modelled 404 and leaves no pipeline behind, while a start
/// whose streams all resolve — and one naming no stream at all — is served.
#[tokio::test]
async fn a_start_resolves_every_source_stream_in_kinesis_video_streams() {
    let router = emulator();
    let configuration = configuration_arn(&router, "insights-source-conf").await;
    let held = create_stream(&router, "insights-audio").await;
    let second = create_stream(&router, "insights-audio-second").await;
    let removed = create_stream(&router, "insights-audio-removed").await;
    delete_stream_and_wait(&router, &removed).await;

    // The ARN forms the rows name beside the held one, each well-formed under the member's
    // modelled pattern `^arn:[a-z\d-]+:kinesisvideo:[a-z0-9-]+:[0-9]+:[a-z]+/[a-zA-Z0-9_.-]+/[0-9]+$`.
    let account = engine::EMULATOR_ACCOUNT_ID;
    let never_created =
        format!("arn:aws:kinesisvideo:{REGION}:{account}:stream/insights-never-created/1700000000000");
    let other_stamp = format!("arn:aws:kinesisvideo:{REGION}:{account}:stream/insights-audio/1700000000001");
    let other_region = format!("arn:aws:kinesisvideo:eu-west-1:{account}:stream/insights-audio/1700000000000");
    let other_account = format!("arn:aws:kinesisvideo:{REGION}:210987654321:stream/insights-audio/1700000000000");
    let other_type = format!("arn:aws:kinesisvideo:{REGION}:{account}:channel/insights-audio/1700000000000");

    let rows = vec![
        Row {
            case: "no runtime configuration at all, so nothing to resolve",
            source: None,
            recording: None,
            refused: false,
        },
        Row {
            case: "a stream the control plane holds",
            source: Some(source_configuration(&[&held])),
            recording: None,
            refused: false,
        },
        Row {
            case: "the two streams the model's list allows, both held",
            source: Some(source_configuration(&[&held, &second])),
            recording: None,
            refused: false,
        },
        Row {
            case: "a held stream named as the recording source",
            source: Some(source_configuration(&[&held])),
            recording: Some(recording_configuration(&second)),
            refused: false,
        },
        Row {
            case: "a name nothing was ever created under",
            source: Some(source_configuration(&[&never_created])),
            recording: None,
            refused: true,
        },
        Row {
            case: "the ARN of a stream whose delete has completed",
            source: Some(source_configuration(&[&removed])),
            recording: None,
            refused: true,
        },
        Row {
            case: "the held stream's name under another creation stamp",
            source: Some(source_configuration(&[&other_stamp])),
            recording: None,
            refused: true,
        },
        Row {
            case: "the held stream's name in another Region",
            source: Some(source_configuration(&[&other_region])),
            recording: None,
            refused: true,
        },
        Row {
            case: "the held stream's name in another account",
            source: Some(source_configuration(&[&other_account])),
            recording: None,
            refused: true,
        },
        Row {
            case: "another resource type of the same service",
            source: Some(source_configuration(&[&other_type])),
            recording: None,
            refused: true,
        },
        Row {
            case: "two streams of which only the second is absent",
            source: Some(source_configuration(&[&held, &never_created])),
            recording: None,
            refused: true,
        },
        Row {
            case: "a held source stream and an absent recording source",
            source: Some(source_configuration(&[&held])),
            recording: Some(recording_configuration(&never_created)),
            refused: true,
        },
    ];

    let mut minted = Vec::new();
    for row in &rows {
        let mut body = json!({ "MediaInsightsPipelineConfigurationArn": configuration });
        if let Some(source) = &row.source {
            body["KinesisVideoStreamSourceRuntimeConfiguration"] = source.clone();
        }
        if let Some(recording) = &row.recording {
            body["KinesisVideoStreamRecordingSourceRuntimeConfiguration"] = recording.clone();
        }
        let (status, answered) =
            chime(&router, "POST", "/media-insights-pipelines", Some(body)).await;
        let case = row.case;
        if row.refused {
            assert_eq!(
                status, 404,
                "case {case:?}: expected the modelled 404, got {status} with {answered}"
            );
            assert_eq!(
                error_code_of(&answered),
                NOT_FOUND,
                "case {case:?}: expected the modelled error shape, got {answered}"
            );
            assert_eq!(
                answered["Code"].as_str().unwrap_or_default(),
                NOT_FOUND_CODE,
                "case {case:?}: expected the modelled ErrorCode, got {answered}"
            );
            assert_eq!(
                answered["Message"].as_str().unwrap_or_default(),
                NOT_FOUND_MESSAGE,
                "case {case:?}: expected this service's not-found sentence, got {answered}"
            );
        } else {
            assert_eq!(
                status, 201,
                "case {case:?}: expected the modelled 201, got {status} with {answered}"
            );
            minted.push(
                answered["MediaInsightsPipeline"]["MediaPipelineId"]
                    .as_str()
                    .unwrap_or_else(|| panic!("case {case:?}: a started pipeline carries an id: {answered}"))
                    .to_string(),
            );
        }
    }

    // A refused start leaves nothing behind: the pipelines the emulator holds are exactly the
    // ones the served rows minted.
    let (status, listed) = chime(&router, "GET", "/sdk-media-pipelines", None).await;
    assert_eq!(status, 200, "ListMediaPipelines must serve: {listed}");
    let mut held_ids: Vec<String> = listed["MediaPipelines"]
        .as_array()
        .map(|pipelines| {
            pipelines
                .iter()
                .map(|pipeline| {
                    pipeline["MediaPipelineId"]
                        .as_str()
                        .unwrap_or_default()
                        .to_string()
                })
                .collect()
        })
        .unwrap_or_default();
    held_ids.sort();
    minted.sort();
    assert_eq!(
        held_ids, minted,
        "only the served starts may have left a pipeline behind: {listed}"
    );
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
