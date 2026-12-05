// SPDX-License-Identifier: CC0-1.0

//! What a media insights pipeline START requires of the ELEMENT SET of the configuration it
//! runs, end to end over HTTP.
//!
//! RULE: voice analytics is computed over the call a transcription processor segments or a
//! recording sink captures, so a start whose stored configuration carries a
//! `VoiceAnalyticsProcessor` element and neither a transcription processor
//! (`AmazonTranscribeProcessor` or `AmazonTranscribeCallAnalyticsProcessor`) nor a recording
//! sink (`S3RecordingSink`) is refused with the modelled `BadRequestException` (HTTP 400) and
//! starts nothing. The CONFIGURATION itself is created and read like any other: the refusal is
//! on the composition the start would run, not on storing it.
//!
//! The rows span what the rule generalises over rather than one recorded configuration: which
//! insight sinks sit beside the voice-analytics processor, which of the two transcription
//! processors pairs with it, a recording sink pairing it instead, the order the elements are
//! declared in, and a configuration that runs no voice analytics at all.
//!
//! The wire harness is the sibling suite's ([`crate::kinesis_video_stream_pool_lifecycle`]):
//! one `MultiServiceRouter` with this service mounted on one shared engine, so every assertion
//! here is about the emulator's HTTP behaviour rather than an internal helper. No start below
//! names a Kinesis Video Streams source, so what each row answers is decided by the element set
//! alone.

use serde_json::{json, Value};
use service_com_amazonaws_chimesdkmediapipelines_chimesdkmediapipelinesservice::state::VOICE_ANALYTICS_UNPAIRED_MESSAGE;

use crate::kinesis_video_stream_pool_lifecycle::{Emulator, Response, ACCOUNT, REGION};

/// The routes this suite drives, from `smithy_query(query="digest")`.
const CONFIGURATIONS: &str = "/media-insights-pipeline-configurations";
const PIPELINES: &str = "/media-insights-pipelines";
const MEDIA_PIPELINES: &str = "/sdk-media-pipelines";

/// The wire error-shape name restJson1 resolves from `x-amzn-errortype`, and the `ErrorCode`
/// that shape carries in its body. Sources:
/// `smithy_query(query="operation",operation="CreateMediaInsightsPipeline")` and
/// `smithy_query(query="shape",shape="ErrorCode")`.
const BAD_REQUEST_EXCEPTION: &str = "BadRequestException";
const ERROR_CODE_BAD_REQUEST: &str = "BadRequest";

/// A `ResourceAccessRoleArn` satisfying the modelled `Arn` shape.
const ROLE_ARN: &str = "arn:aws:iam::000000000000:role/media-insights-access";

/// The `VoiceAnalyticsProcessor` element, with both of its analyses enabled.
fn voice_analytics() -> Value {
    json!({
        "Type": "VoiceAnalyticsProcessor",
        "VoiceAnalyticsProcessorConfiguration": {
            "SpeakerSearchStatus": "Enabled",
            "VoiceToneAnalysisStatus": "Enabled",
        },
    })
}

/// The `KinesisDataStreamSink` element: an INSIGHTS sink, which carries what the processors
/// computed rather than the call's own media.
fn kinesis_data_stream_sink() -> Value {
    json!({
        "Type": "KinesisDataStreamSink",
        "KinesisDataStreamSinkConfiguration": {
            "InsightsTarget": format!("arn:aws:kinesis:{REGION}:{ACCOUNT}:stream/insights"),
        },
    })
}

/// The `SnsTopicSink` element: another insights sink, so a row can show that adding more of
/// them does not pair the voice-analytics processor.
fn sns_topic_sink() -> Value {
    json!({
        "Type": "SnsTopicSink",
        "SnsTopicSinkConfiguration": {
            "InsightsTarget": format!("arn:aws:sns:{REGION}:{ACCOUNT}:insights"),
        },
    })
}

/// The `S3RecordingSink` element: the sink that captures the call's own media.
fn s3_recording_sink() -> Value {
    json!({
        "Type": "S3RecordingSink",
        "S3RecordingSinkConfiguration": {
            "Destination": "arn:aws:s3:::insights-bucket/recordings",
            "RecordingFileFormat": "Wav",
        },
    })
}

/// The `AmazonTranscribeProcessor` element.
fn transcribe_processor() -> Value {
    json!({
        "Type": "AmazonTranscribeProcessor",
        "AmazonTranscribeProcessorConfiguration": { "LanguageCode": "en-US" },
    })
}

/// The `AmazonTranscribeCallAnalyticsProcessor` element, the other transcription processor.
fn transcribe_call_analytics_processor() -> Value {
    json!({
        "Type": "AmazonTranscribeCallAnalyticsProcessor",
        "AmazonTranscribeCallAnalyticsProcessorConfiguration": { "LanguageCode": "en-US" },
    })
}

/// Create the configuration `name` with `elements` and answer its ARN.
async fn configuration_arn(emulator: &Emulator, name: &str, elements: Vec<Value>) -> String {
    let created = emulator
        .call(
            "POST",
            CONFIGURATIONS,
            Some(json!({
                "MediaInsightsPipelineConfigurationName": name,
                "ResourceAccessRoleArn": ROLE_ARN,
                "Elements": elements,
            })),
        )
        .await;
    assert_eq!(
        created.status, 201,
        "case setup {name:?}: a configuration is stored whatever its composition: {:?}",
        created.body
    );
    created.str_at("/MediaInsightsPipelineConfiguration/MediaInsightsPipelineConfigurationArn")
}

/// Start a pipeline on the configuration `arn` names, naming no media source.
async fn start(emulator: &Emulator, arn: &str) -> Response {
    emulator
        .call(
            "POST",
            PIPELINES,
            Some(json!({ "MediaInsightsPipelineConfigurationArn": arn })),
        )
        .await
}

/// RULE: a start whose configuration runs voice analytics without a transcription processor or
/// a recording sink is the modelled 400 and starts nothing; every other composition is served.
#[tokio::test]
async fn voice_analytics_is_started_only_beside_a_transcribe_processor_or_a_recording_sink() {
    // The rows differ along what the rule generalises over: which insight sinks sit beside the
    // voice-analytics processor, which pairing element is present, and the declaration order.
    let rows: Vec<(&str, Vec<Value>, bool)> = vec![
        (
            "voice analytics with one insights sink",
            vec![voice_analytics(), kinesis_data_stream_sink()],
            true,
        ),
        (
            "voice analytics on its own",
            vec![voice_analytics()],
            true,
        ),
        (
            "voice analytics with two insights sinks",
            vec![voice_analytics(), kinesis_data_stream_sink(), sns_topic_sink()],
            true,
        ),
        (
            "voice analytics paired with a transcription processor",
            vec![
                voice_analytics(),
                transcribe_processor(),
                kinesis_data_stream_sink(),
            ],
            false,
        ),
        (
            "the same pairing declared the other way round",
            vec![
                kinesis_data_stream_sink(),
                transcribe_processor(),
                voice_analytics(),
            ],
            false,
        ),
        (
            "voice analytics paired with the call analytics processor",
            vec![
                voice_analytics(),
                transcribe_call_analytics_processor(),
                kinesis_data_stream_sink(),
            ],
            false,
        ),
        (
            "voice analytics paired with a recording sink",
            vec![
                voice_analytics(),
                s3_recording_sink(),
                kinesis_data_stream_sink(),
            ],
            false,
        ),
        (
            "no voice analytics at all",
            vec![transcribe_processor(), kinesis_data_stream_sink()],
            false,
        ),
    ];

    for (index, (case, elements, refused)) in rows.into_iter().enumerate() {
        let emulator = Emulator::new();
        let arn = configuration_arn(&emulator, &format!("voice-conf-{index}"), elements).await;
        let answered = start(&emulator, &arn).await;

        if refused {
            assert_eq!(
                answered.status, 400,
                "case {case:?}: expected the modelled 400, got {} body {:?}",
                answered.status, answered.body
            );
            assert_eq!(
                answered.error_code(),
                BAD_REQUEST_EXCEPTION,
                "case {case:?}: expected the modelled error shape, got {:?}",
                answered.body
            );
            assert_eq!(
                answered.str_at("/Code"),
                ERROR_CODE_BAD_REQUEST,
                "case {case:?}: expected the modelled ErrorCode, got {:?}",
                answered.body
            );
            assert_eq!(
                answered.str_at("/Message"),
                VOICE_ANALYTICS_UNPAIRED_MESSAGE,
                "case {case:?}: expected the pairing refusal's sentence, got {:?}",
                answered.body
            );
            assert!(
                !answered.str_at("/RequestId").is_empty(),
                "case {case:?}: every error of this service carries a RequestId: {:?}",
                answered.body
            );
        } else {
            assert_eq!(
                answered.status, 201,
                "case {case:?}: expected the modelled 201, got {} body {:?}",
                answered.status, answered.body
            );
        }

        // Whatever the composition, the configuration itself is still there to be read.
        let read = emulator
            .call(
                "GET",
                &format!(
                    "{CONFIGURATIONS}/{}",
                    crate::kinesis_video_stream_pool_lifecycle::encode_label(&arn)
                ),
                None,
            )
            .await;
        assert_eq!(
            read.status, 200,
            "case {case:?}: the configuration is readable whatever a start made of it: {:?}",
            read.body
        );

        // A refused start leaves no pipeline behind; a served one leaves exactly its own.
        let listed = emulator.call("GET", MEDIA_PIPELINES, None).await;
        let pipelines = listed
            .body
            .pointer("/MediaPipelines")
            .and_then(Value::as_array)
            .map(Vec::len)
            .unwrap_or_default();
        assert_eq!(
            pipelines,
            usize::from(!refused),
            "case {case:?}: expected {} pipeline(s) after the start, got {:?}",
            usize::from(!refused),
            listed.body
        );
    }
}
