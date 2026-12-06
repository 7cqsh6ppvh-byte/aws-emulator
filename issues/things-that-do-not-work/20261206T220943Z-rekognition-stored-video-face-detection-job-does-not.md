Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: rekognition.get-face-detection-one-per-page-walk-matches-the-time-sorted-full-result
Issue-Shape-Id: com.amazonaws.rekognition#RekognitionService
Issue-Key: rekognition.get-face-detection-one-per-page-walk-matches-the-time-sorted-full-result|_finished#13|AssertionError|raise AssertionError(f"face detection job unfinished after {budget_s:.0f}s")
Issue-Commit: 70e99a9e99605403b538e75cb320f2da0ce76f8e

# Rekognition stored-video face-detection job does not reach a terminal JobStatus: GetFaceDetection stays IN_PROGRESS for the whole poll window of the one-result-per-page walk

> _Note: this issue was identified against the code base at commit `70e99a9e99605403b538e75cb320f2da0ce76f8e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetFaceDetection

## Description
Cause 1 of 1: a face-detection job started on a stored video that this emulator serves never reports a terminal JobStatus to the caller that polls it, so no caller of GetFaceDetection ever reaches the results or the pagination cursor over them.

Failing check ids for this cause: rekognition.get-face-detection-one-per-page-walk-matches-the-time-sorted-full-result

AWS: Smithy (services/service-com-amazonaws-rekognition-rekognitionservice/smithy-model/com-amazonaws-rekognition-rekognitionservice.json) models StartFaceDetection -> {JobId} and GetFaceDetection with output members JobStatus (VideoJobStatus, one of FAILED | IN_PROGRESS | SUCCEEDED), Faces (FaceDetections), VideoMetadata, NextToken (PaginationToken, length 0..255) and JobId, and marks the operation @paginated with inputToken=NextToken / outputToken=NextToken / pageSize=MaxResults. The modelled docs for GetFaceDetection state the contract the check exercises: "GetFaceDetection returns an array of detected faces (Faces) sorted by the time the faces were detected", "Use MaxResults parameter to limit the number of labels returned. If there are more results than specified in MaxResults, the value of NextToken in the operation response contains a pagination token for getting the next set of results." So on AWS a job started over a readable stored .mp4 leaves IN_PROGRESS and reports SUCCEEDED with 200 OK, after which the full default page and a MaxResults=1 walk over the same job must agree element for element.

Emulator: the replayed check created the bucket, tagged it, put the shipped 3 s H.264 clip (deployments/face.mp4) and called StartFaceDetection, which answered with a JobId. Every subsequent poll of GetFaceDetection returned JobStatus="IN_PROGRESS" for the entire window the check had, and the check aborted at its poll helper with `AssertionError: face detection job unfinished after -30s` — i.e. the status never left IN_PROGRESS while the check was able to ask, and the poll budget it computed from the time remaining to it had already been consumed by the preceding calls of the same check (bucket create / tag / put_object / StartFaceDetection). Because the job never reported SUCCEEDED, nothing downstream of the status was ever observable: Faces, VideoMetadata, and the MaxResults=1 NextToken walk were never answered. Note what is and is not established here: the emulator's observable answer is JobStatus="IN_PROGRESS" on every GetFaceDetection of that job; which of the preceding calls consumed the wall-clock is NOT established by the replay. Hypothesis: the latency StartFaceDetection spends fetching and measuring the named S3 object before (and after) it answers, added to the fixed completion span the job's status waits on, exceeds what a caller polling the job can absorb — i.e. the job's completion is gated on work whose cost is not bounded to the "asynchronous" answer the start promises.

Why: a client that follows the documented stored-video flow — start the analysis, poll the matching Get operation until JobStatus leaves IN_PROGRESS, then read Faces and page with NextToken — never terminates against this emulator. Every such client either loops to its own timeout or treats the emulator as a permanently stuck job, and no face-detection result and no pagination behaviour of this family (sorted-by-Timestamp ordering, one-result-per-page walk equalling the full page, the final page carrying no NextToken) can be exercised at all. That silently masks the rest of the GetFaceDetection contract.

Fix: the job lifecycle and the start path of the stored-video analysis family — crate services/service-com-amazonaws-rekognition-rekognitionservice: the status clock and landing of the measurement in src/state/video_jobs.rs and src/state/video_analysis.rs, the object fetch in src/state/video_source.rs and the measurement bound in src/state/video_media.rs, with GetFaceDetection's reporting in src/ops/get_face_detection.rs. A job must reach SUCCEEDED promptly enough that a client polling it observes the transition, and the completion must not be gated on work done inside (or paid for by) the StartFaceDetection request. Once the job terminates, the MaxResults/NextToken paging over Faces this check then walks must be re-verified.

No open issue covers this: the open rekognition issues name DetectModerationLabels and DetectText stubs, DetectLabels label quality, celebrity-catalogue identity, StartTextDetection Polygon handling, and the CloudFormation collection name-conflict event — none of them touch the stored-video job status lifecycle.

## Evidence
Check: rekognition.get-face-detection-one-per-page-walk-matches-the-time-sorted-full-result (verdict: mismatch).

Expected (AWS): StartFaceDetection returns a JobId; GetFaceDetection(JobId=...) answers 200 with JobStatus="SUCCEEDED", VideoMetadata for the analyzed clip, Faces sorted ascending by Timestamp, and no NextToken on the default 1000-result page; GetFaceDetection(JobId=..., MaxResults=1) then yields one result per page with a NextToken until the last page, and the concatenation equals the full page exactly.

Actual (emulator): GetFaceDetection(JobId=...) answered 200 with JobStatus="IN_PROGRESS" on every poll the check made, and never any other value. Faces / VideoMetadata / NextToken were therefore absent throughout. The check aborted in its poll helper:

  File "check_rekognition_get_face_detection_one_per_page_walk_matches_the_time_sorted_full_result.py", line 78, in run
    full = _finished(rek, job_id, min(600.0, (ctx.time_left() or 600.0) - 90.0))
  File "check_rekognition_get_face_detection_one_per_page_walk_matches_the_time_sorted_full_result.py", line 30, in _finished
    raise AssertionError(f"face detection job unfinished after {budget_s:.0f}s")
  AssertionError: face detection job unfinished after -30s

Message parts: the fixed text of the assertion is the harness's own; the requirement being violated is the modelled VideoJobStatus value — "SUCCEEDED" must eventually be reported for a job over a readable stored video, instead of "IN_PROGRESS" indefinitely. The negative budget in the message is a per-run clock value and is not itself the requirement; the requirement is that the status transition is observable to a polling client. No error code or non-2xx status was returned by the emulator for this cause.

## Steps to Reproduce
1. Point a botocore client at the emulator (rekognition + s3) in any region.
2. s3.create_bucket(Bucket=<unique>) (with CreateBucketConfiguration.LocationConstraint=<region> outside us-east-1); s3.put_bucket_tagging(...); s3.put_object(Bucket=<unique>, Key="input/face-clip.mp4", Body=<the shipped 3 s H.264 face.mp4>).
3. job = rekognition.start_face_detection(Video={"S3Object": {"Bucket": <unique>, "Name": "input/face-clip.mp4"}})["JobId"].
4. Poll rekognition.get_face_detection(JobId=job) every 2 s and record both the elapsed wall time of step 2-3 and the first poll at which JobStatus != "IN_PROGRESS".
5. Observed: JobStatus stays "IN_PROGRESS" for the whole window the check has, so step 6 is never reached. Expected: JobStatus becomes "SUCCEEDED" within a few seconds of step 3.
6. Then: assert the default page carries no NextToken, that Faces timestamps are ascending, and that walking get_face_detection(JobId=job, MaxResults=1) through each NextToken concatenates to exactly the default page.

Replay to confirm: rekognition.get-face-detection-one-per-page-walk-matches-the-time-sorted-full-result
