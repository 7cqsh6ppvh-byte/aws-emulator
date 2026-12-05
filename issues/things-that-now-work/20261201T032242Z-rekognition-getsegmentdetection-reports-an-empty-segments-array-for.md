Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: rekognition.start-segment-detection-repeated-segment-type-rejected-invalid-parameter
Issue-Shape-Id: com.amazonaws.rekognition#RekognitionService
Issue-Key: rekognition.start-segment-detection-repeated-segment-type-rejected-invalid-parameter|run#21|AssertionError|assert "SHOT" in pair_kinds and pair_kinds <= {"SHOT", "TECHNICAL_CUE"}, (
Issue-Commit: f6c9a2eb88f8122ee43181bb1ad79e1e77bf2dba

# rekognition GetSegmentDetection reports an empty Segments array for a SUCCEEDED segment-detection job, so no SHOT or TECHNICAL_CUE segment is ever detected

> _Note: this issue was identified against the code base at commit `f6c9a2eb88f8122ee43181bb1ad79e1e77bf2dba`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetSegmentDetection

## Description
One net-new root cause in the rekognition stored-video segment-detection family.

Cause 1 of 1: a finished StartSegmentDetection job reports no segments at all.

AWS: Smithy (services/service-com-amazonaws-rekognition-rekognitionservice/smithy-model/com-amazonaws-rekognition-rekognitionservice.json) models GetSegmentDetection output member `Segments` (SegmentDetections, a list of SegmentDetection) as "An array of segments detected in a video. The array is sorted by the segment types (TECHNICAL_CUE or SHOT) specified in the SegmentTypes input parameter of StartSegmentDetection. Within each segment type the array is sorted by timestamp values." Each SegmentDetection carries `Type` (SegmentType enum, one of TECHNICAL_CUE|SHOT), `StartTimestampMillis`/`EndTimestampMillis` (Timestamp, default 0), `DurationMillis` (ULong @range min 0) which equals EndTimestampMillis minus StartTimestampMillis, the SMPTE members `StartTimecodeSMPTE`/`EndTimecodeSMPTE`/`DurationSMPTE`, `StartFrameNumber`/`EndFrameNumber`/`DurationFrames` (frame index starting at 0), and — per type — `ShotSegment` {Index (ULong), Confidence (SegmentConfidence @range 50..100)} or `TechnicalCueSegment` {Type (TechnicalCueType), Confidence}. `SelectedSegmentTypes` (SegmentTypesInfo) additionally carries each selected type's `ModelVersion`, "the version of the model used to detect segments". For a stored MP4 that is a single continuous camera shot, AWS's SHOT detection reports at least one SHOT segment spanning the clip: the earliest StartTimestampMillis is 0 and the latest EndTimestampMillis does not exceed the clip's VideoMetadata DurationMillis. The HTTP status is 200 and no error is involved — the divergence is in the 200 response body.

Emulator: for a job that has reached JobStatus SUCCEEDED and whose SelectedSegmentTypes correctly echoes the requested ["SHOT", "TECHNICAL_CUE"], `Segments` comes back as the empty list, so the set of segment types present in the response is the empty set. The replayed check reports `AssertionError: the two-type request returned segments of types []`. The handler constructs the results unconditionally empty (`let detected: Vec<SegmentDetection> = Vec::new();` in the GetSegmentDetection handle body) and then pages that empty vector, with a module-level comment stating that no detection model runs in-process; `SegmentTypeInfo.model_version` is likewise always left absent for the same reason, so no selected type reports a model version either.

Why: a client that drives Rekognition stored-video segment detection — shot-list extraction, ad-break/technical-cue placement, clip splitting, or any pipeline that iterates `Segments` and cuts on StartTimestampMillis/EndTimestampMillis — reads a SUCCEEDED job as "this video contains no shots". That is indistinguishable from a legitimately empty result, so the pipeline silently produces no output rather than failing, and pagination of segments (MaxResults/NextToken over a non-empty Segments list) and the per-segment confidence/timecode/frame-number arithmetic are never exercised at all. Code that reads `SelectedSegmentTypes[].ModelVersion` to pin a model version gets nothing.

Fix: the GetSegmentDetection handler's results derivation (services/service-com-amazonaws-rekognition-rekognitionservice/src/ops/get_segment_detection.rs) together with the measured-media state it should read. Segments must be derived from what the job's own start measured off the media (crate::state::video_media's measured frames/metadata, the same source GetFaceDetection already uses to derive `Faces`), at minimum one SHOT segment covering the measured duration from timestamp 0 with a ShotSegment Index and a Confidence inside the modeled 50..100 range, with DurationMillis consistent with End minus Start and the SMPTE/frame members derived from the measured frame rate; the derived list must then flow through crate::state::video_report::results_page so MaxResults/NextToken page it. The same derivation should supply a ModelVersion for each entry of SelectedSegmentTypes.

Traces: rekognition.start-segment-detection-repeated-segment-type-rejected-invalid-parameter (the repeated-SegmentTypes refusals and the SelectedSegmentTypes echo in that same check pass; only the segments themselves are missing).

## Evidence
Check rekognition.start-segment-detection-repeated-segment-type-rejected-invalid-parameter, verdict mismatch.

Expected (AWS): StartSegmentDetection(Video=<2 s single-shot 320x240 H.264 MP4 in S3>, SegmentTypes=["SHOT","TECHNICAL_CUE"]) -> poll GetSegmentDetection to JobStatus=SUCCEEDED -> 200 with Segments containing at least one entry whose Type is "SHOT" and every entry's Type in {SHOT, TECHNICAL_CUE}; each entry carrying StartTimestampMillis/EndTimestampMillis/DurationMillis (DurationMillis == End - Start) and a ShotSegment/TechnicalCueSegment with Confidence in 50..100.

Actual (emulator): JobStatus=SUCCEEDED, SelectedSegmentTypes = [{"Type":"SHOT"},{"Type":"TECHNICAL_CUE"}] (no ModelVersion), Segments = []. The check's assertion fails with:

  File "check_rekognition_start_segment_detection_repeated_segment_type_rejected_invalid_parameter.py", line 129, in run
    assert "SHOT" in pair_kinds and pair_kinds <= {"SHOT", "TECHNICAL_CUE"}
  AssertionError: the two-type request returned segments of types []

Source confirming the cause: services/service-com-amazonaws-rekognition-rekognitionservice/src/ops/get_segment_detection.rs line 253 — `let detected: Vec<SegmentDetection> = Vec::new();` — and lines 297-307, which build SegmentTypeInfo with `model_version: None`.

Status and error code: none diverge; this is a 200 response whose body omits the modeled results.

## Steps to Reproduce
1. Create an S3 bucket and PutObject a short (about 2 s) single-shot H.264 MP4, e.g. key "input/segments.mp4".
2. rekognition StartSegmentDetection with Video={S3Object:{Bucket:<bucket>,Name:"input/segments.mp4"}} and SegmentTypes=["SHOT","TECHNICAL_CUE"]; keep the returned JobId.
3. Poll rekognition GetSegmentDetection(JobId=<job>) until JobStatus is no longer IN_PROGRESS (the emulator finishes a video job 3 s after the start).
4. Observe JobStatus="SUCCEEDED" and SelectedSegmentTypes naming SHOT and TECHNICAL_CUE, but Segments == [] — no SHOT segment for a clip that is one continuous shot, and no ModelVersion on any selected type.
5. Repeat with SegmentTypes=["SHOT"] only: Segments is again empty, so the follow-on expectations (a SHOT segment starting at timestamp 0, ending no later than VideoMetadata[0].DurationMillis, with DurationMillis == End - Start) cannot be checked either.
