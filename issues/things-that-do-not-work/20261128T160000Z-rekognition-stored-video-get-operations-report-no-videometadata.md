Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: rekognition.get-content-moderation-finished-job-echoes-request-metadata rekognition.get-content-moderation-forged-next-token-rejected rekognition.get-content-moderation-label-job-id-rejected
Issue-Shape-Id: com.amazonaws.rekognition#RekognitionService

# rekognition stored-video `Get…` operations report no `VideoMetadata`

## Operation
GetContentModeration (and every other `Get…` of the stored-video family: GetLabelDetection,
GetFaceDetection, GetPersonTracking, GetSegmentDetection, GetTextDetection,
GetCelebrityRecognition, GetFaceSearch)

## Description
`VideoMetadata` is documented as returned in EVERY page of a paginated stored-video analysis
answer ("Videometadata is returned in every page of paginated responses from
GetContentModeration",
`smithy_query(query="doc",shape="GetContentModerationResponse",member="VideoMetadata")`), and it
carries measurements OF the media: `Codec`, `DurationMillis`, `Format`, `FrameRate`,
`FrameHeight`, `FrameWidth` and `ColorRange`
(`smithy_query(query="shape",shape="VideoMetadata")`).

This emulator measures none of them. Nothing in the process decodes or even parses a video
container: a `Start…` operation establishes only that the emulator's own Amazon S3 serves the
object the request names
(`services/service-com-amazonaws-rekognition-rekognitionservice/src/state/video_source.rs`),
and the `Get…` operations therefore leave `VideoMetadata` absent rather than reporting a
property nothing measured
(`src/ops/get_content_moderation.rs`, `src/ops/get_label_detection.rs`). A client that reads
`VideoMetadata` off a finished job — which the model says is always there — finds nothing.

Closing this needs ONE capability for the whole family rather than a member patched per
operation: parse the stored object's container header with a maintained crate (the formats
`Video` documents as supported are .mp4, .mov and .avi) and record what that parse MEASURED on
the job, so every `Get…` of the family reports the same measurements for the same object and an
object whose bytes carry no readable container is answered the way the real service answers
media it cannot analyse. Values no parse produced must stay absent; nothing here may be
synthesised to look measured.

## Evidence
`VideoMetadata` is `None` on every answer of
`services/service-com-amazonaws-rekognition-rekognitionservice/src/ops/get_content_moderation.rs`
and `.../src/ops/get_label_detection.rs`, and the job record in `.../src/state/video_jobs.rs`
holds no measurement of the media to report. The three recorded units named above get past
`StartContentModeration` and `GetContentModeration` and then fail reading `VideoMetadata` off
the finished job's answer.

## Steps to Reproduce
Boot the rekognition emulator with its Amazon S3, stage a video object, call
`StartContentModeration` on it, poll `GetContentModeration` until it reports `SUCCEEDED`, and
observe that the answer carries no `VideoMetadata`.
