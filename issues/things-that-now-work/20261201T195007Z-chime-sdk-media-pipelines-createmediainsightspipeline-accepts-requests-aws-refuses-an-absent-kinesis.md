Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: chime-sdk-media-pipelines.create-media-insights-pipeline-missing-source-stream-not-found chime-sdk-media-pipelines.create-media-insights-pipeline-voice-analytics-without-transcribe-rejected
Issue-Shape-Id: com.amazonaws.chimesdkmediapipelines#ChimeSDKMediaPipelinesService
Issue-Key: chime-sdk-media-pipelines.create-media-insights-pipeline-missing-source-stream-not-found|_refusal#10|AssertionError|raise AssertionError(f"the call was expected to be refused but returned {result!r}")
Issue-Key: chime-sdk-media-pipelines.create-media-insights-pipeline-voice-analytics-without-transcribe-rejected|_refusal#18|AssertionError|raise AssertionError(f"the call was expected to be refused but returned {result!r}")
Issue-Commit: 5bcfcbb73e9a838f250cd71a8c127d1a8c26c124

# CreateMediaInsightsPipeline accepts requests AWS refuses: an absent Kinesis Video source stream (404 NotFoundException) and a voice-analytics-only configuration (400 BadRequestException)

> _Note: this issue was identified against the code base at commit `5bcfcbb73e9a838f250cd71a8c127d1a8c26c124`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateMediaInsightsPipeline

## Description
CreateMediaInsightsPipeline in services/service-com-amazonaws-chimesdkmediapipelines-chimesdkmediapipelinesservice/src/ops/create_media_insights_pipeline.rs validates exactly one thing before minting a pipeline: that the store holds the configuration named by MediaInsightsPipelineConfigurationArn. Two other refusals AWS performs at start time are missing, so the emulator returns 201 with a live pipeline where AWS returns an error and starts nothing. 2 net-new root causes, both in this one handler.

Cause 1 of 2: a Kinesis Video source stream that does not exist is accepted.
AWS: CreateMediaInsightsPipeline models NotFoundException at HTTP 404, documented "One or more of the resources in the request does not exist in the system" (Smithy: CreateMediaInsightsPipeline errors = BadRequestException 400, ForbiddenException 403, NotFoundException 404, ResourceLimitExceededException 400, ...; input member KinesisVideoStreamSourceRuntimeConfiguration -> Streams[].StreamArn). Recorded behavior: a request whose KinesisVideoStreamSourceRuntimeConfiguration.Streams[].StreamArn is a well-formed kinesisvideo stream ARN in the caller's own account and Region but names a stream that was never created is refused with 404 NotFoundException and the message "Unable to find the requested identifier" — fixed text, no variable part — and no pipeline is left behind (a subsequent ListMediaPipelines/GetMediaPipeline sweep over pipelines backed by that configuration finds none). The source stream is one of the "resources in the request", so its absence is the same 404 the handler already raises for an absent configuration.
Emulator: the call succeeds. The handler copies input.kinesis_video_stream_source_runtime_configuration into the stored record without ever resolving the stream ARNs, mints a MediaPipelineId, and answers 201 with Status "Initializing". The replay got the minted id '79e75fc2-4413-414f-a557-6a60e3e14e06' back where a ClientError was required.
Why: a client that mistypes or races a stream ARN, or whose stream was deleted, is told its analytics pipeline started. There is no 404 to branch on, so error handling and retry/repair paths are never entered, and the client then polls a pipeline that can never ingest media, and is billed-shaped state in the emulator that AWS would never have created.
Fix: the CreateMediaInsightsPipeline handler's pre-mint validation — resolve every KinesisVideoStreamSourceRuntimeConfiguration.Streams[].StreamArn (and the recording-source equivalent) against the kinesisvideo stream store before any state is written, and return the existing NotFoundException path when one does not resolve, so the refusal leaves no pipeline behind.
Traces: chime-sdk-media-pipelines.create-media-insights-pipeline-missing-source-stream-not-found.

Cause 2 of 2: a configuration whose only processor is VoiceAnalyticsProcessor is accepted.
AWS: call analytics requires a voice-analytics processor to be paired with an Amazon Transcribe processor or a recording sink (AWS docs: "call-analytics-processor-and-output-destinations"). Recorded behavior: starting a pipeline from a configuration whose Elements are [VoiceAnalyticsProcessor, KinesisDataStreamSink] with no AmazonTranscribeProcessor and no recording sink is refused with 400 BadRequestException and the message "Voice Analytics without a Transcribe processor or a recording sink are not allowed" — entirely fixed text, no values interpolated from the request — and no pipeline is started from that configuration. The same configuration plus an AmazonTranscribeProcessor element starts a pipeline normally, so the refusal is on element composition, not on the stream or the role. Smithy models BadRequestException at HTTP 400 for this operation ("The input parameters don't match the service's restrictions").
Emulator: the call succeeds with HTTP 201 and a full MediaInsightsPipeline body (MediaPipelineId, MediaPipelineArn, the voice-analytics-only MediaInsightsPipelineConfigurationArn, Status "Initializing"), because the handler never inspects the stored configuration's Elements — it only reads back configuration.arn.
Why: a client building a call-analytics stack gets no feedback that its element set is unusable. It believes voice tone analysis / speaker search is running, waits for insights that will never be delivered, and a misconfiguration AWS rejects synchronously at the API becomes a silent runtime no-op. Negative tests of this rule pass against AWS and fail against the emulator.
Fix: the CreateMediaInsightsPipeline handler's validation — after resolving the stored configuration and before minting, reject when the configuration's Elements contain a VoiceAnalyticsProcessor but neither an AmazonTranscribeProcessor (or AmazonTranscribeCallAnalyticsProcessor) nor a recording sink, with BadRequestException 400 and that message.
Traces: chime-sdk-media-pipelines.create-media-insights-pipeline-voice-analytics-without-transcribe-rejected.

Neither cause is covered by the open issues for this service: 20261128T224726Z-chime-sdk-media-pipelines-2-net-new-root--r2.md covers UpdateMediaInsightsPipelineStatus ConflictException prose and the GuidString pattern message, and 20261127T195730Z-chime-sdk-media-pipelines-pattern-constraint-validation-messages.md covers pattern-constraint message wording. Both of those are message-wording defects on other operations; these two are missing refusals on CreateMediaInsightsPipeline.

## Evidence
Cause 1 — chime-sdk-media-pipelines.create-media-insights-pipeline-missing-source-stream-not-found:
  Expected: ClientError ('NotFoundException', 'Unable to find the requested identifier'), HTTP 404, and zero pipelines backed by the configuration afterwards.
  Actual:   HTTP 201; the call returned MediaInsightsPipeline.MediaPipelineId '79e75fc2-4413-414f-a557-6a60e3e14e06'.
  Harness: `AssertionError: the call was expected to be refused but returned '79e75fc2-4413-414f-a557-6a60e3e14e06'` (_refusal at line 39; call site line 237, start(absent_arn) where absent_arn = arn:aws:kinesisvideo:<region>:<account>:stream/<never-created-name>/<ts>).

Cause 2 — chime-sdk-media-pipelines.create-media-insights-pipeline-voice-analytics-without-transcribe-rejected:
  Expected: ClientError ('BadRequestException', 'Voice Analytics without a Transcribe processor or a recording sink are not allowed'), HTTP 400, and no pipeline started from the voice-analytics-only configuration.
  Actual:   HTTP 201 with body MediaInsightsPipeline{MediaPipelineId, MediaPipelineArn arn:aws:chime:<region>:<account>:media-pipeline/<id>, MediaInsightsPipelineConfigurationArn <the voice-analytics-only config>, Status 'Initializing', KinesisVideoStreamSourceRuntimeConfiguration echoed back, CreatedTimestamp}. (Ids, ARNs, account/region and timestamps in the recorded body are per-run values, not requirements; the 201-instead-of-400 is.)
  Harness: `AssertionError: the call was expected to be refused but returned {'ResponseMetadata': {'HTTPStatusCode': 201, ...}, 'MediaInsightsPipeline': {...'Status': 'Initializing'...}}` (_refusal at line 40; call site line 249, start(voice_only)).

Code: services/service-com-amazonaws-chimesdkmediapipelines-chimesdkmediapipelinesservice/src/ops/create_media_insights_pipeline.rs lines 198-234 — the only pre-mint check is `store.insights_configuration(&input.media_insights_pipeline_configuration_arn)` (lines 202-210); the source runtime configuration is copied straight into the stored record at lines 226-231 and the configuration's Elements are never read.

## Steps to Reproduce
Cause 1:
1. Create a one-shard Kinesis data stream (insights sink), a Kinesis Video stream (audio source), and an IAM role trusted by mediapipelines.chime.amazonaws.com with access to both.
2. chime-sdk-media-pipelines CreateMediaInsightsPipelineConfiguration with an AmazonTranscribeProcessor plus a KinesisDataStreamSink pointing at the sink stream.
3. CreateMediaInsightsPipeline with that configuration ARN and KinesisVideoStreamSourceRuntimeConfiguration.Streams[0].StreamArn set to arn:aws:kinesisvideo:<region>:<account>:stream/<a-name-never-created>/1700000000000, MediaEncoding pcm, MediaSampleRate 8000.
4. AWS: 404 NotFoundException 'Unable to find the requested identifier', no pipeline created. Emulator: 201 with a new MediaPipelineId; the stray pipeline is then visible via ListMediaPipelines/GetMediaPipeline for that configuration.

Cause 2:
1. Same sink stream, audio stream and role as above.
2. CreateMediaInsightsPipelineConfiguration 'voice_only' with Elements = [VoiceAnalyticsProcessor(SpeakerSearchStatus=Enabled, VoiceToneAnalysisStatus=Enabled), KinesisDataStreamSink(InsightsTarget=<sink>)]; and a control configuration with the same elements plus AmazonTranscribeProcessor(LanguageCode=en-US).
3. CreateMediaInsightsPipeline on the control configuration with the real audio stream — succeeds on both AWS and the emulator.
4. CreateMediaInsightsPipeline on 'voice_only' with the same source. AWS: 400 BadRequestException 'Voice Analytics without a Transcribe processor or a recording sink are not allowed' and no pipeline. Emulator: 201 with a pipeline in Initializing, which then shows up among the pipelines backed by 'voice_only'.
