Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: rekognition.get-face-detection-one-per-page-walk-matches-the-time-sorted-full-result
Issue-Shape-Id: com.amazonaws.rekognition#RekognitionService
Issue-Key: rekognition.get-face-detection-one-per-page-walk-matches-the-time-sorted-full-result|_finished#13|AssertionError|raise AssertionError(f"face detection job unfinished after {budget_s:.0f}s")
Issue-Commit: a4d9b480c2fd86536a6f9a2aec3429cfbee960e7

# Rekognition stored-video face-detection job never reaches SUCCEEDED inside a GetFaceDetection poll budget, so the one-result-per-page walk of GetFaceDetection is never reachable

> _Note: this issue was identified against the code base at commit `a4d9b480c2fd86536a6f9a2aec3429cfbee960e7`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetFaceDetection

## Description
Cause 1 of 1: a face-detection job started with StartFaceDetection and polled with GetFaceDetection is still reported IN_PROGRESS when the check's whole polling budget is gone, so GetFaceDetection never serves the SUCCEEDED answer whose Faces array and NextToken walk the check exists to verify. Failing check id: rekognition.get-face-detection-one-per-page-walk-matches-the-time-sorted-full-result.

AWS: StartFaceDetection "starts asynchronous detection of faces in a stored video" and "returns a job identifier (JobId) that you use to get the results of the operation"; GetFaceDetection then reports JobStatus one of FAILED | IN_PROGRESS | SUCCEEDED and, once SUCCEEDED, "returns an array of detected faces (Faces) sorted by the time the faces were detected", with VideoMetadata on every page and a NextToken only when "there are more results than specified in MaxResults" (Smithy: GetFaceDetection output members JobStatus/VideoJobStatus, Faces/FaceDetections, NextToken/PaginationToken len 0..255; MaxResults range 1.., default 1000). For a clip of a few seconds AWS settles the job within seconds of the start, so a caller that polls GetFaceDetection in a loop observes SUCCEEDED and can then page the same result set one detection at a time with MaxResults=1 and get exactly the same detections, in the same Timestamp order, with no duplicate and nothing lost.

Emulator: the poll loop's first GetFaceDetection answered JobStatus=IN_PROGRESS and the check had no polling time left at all — its budget, computed as the time remaining minus a reserve, was already negative (-31s) at the moment the job was started, so nearly the whole per-check budget had been consumed by the calls that precede the poll (S3 bucket create/tag, PutObject of the clip, StartFaceDetection). The SUCCEEDED page, the Timestamp ordering of Faces, the absence of NextToken on the default page and the MaxResults=1 walk were therefore never exercised. Hypothesis (neither model nor recording states the cause): the start path measures the media synchronously inside the StartFaceDetection request — services/service-com-amazonaws-rekognition-rekognitionservice/src/state/video_media.rs bounds one measurement at MAX_ANALYSIS_TIME = 20s on top of per-frame/per-pixel decode ceilings — and the job's own clock then withholds SUCCEEDED for COMPLETION_SPAN = 3s after that already-long start (src/state/video_jobs.rs), so the time a client budgets for polling is spent inside the start instead.

Why: a client that follows the documented sequence — start, poll GetFaceDetection until the status leaves IN_PROGRESS, then read Faces and follow NextToken — never leaves IN_PROGRESS within a normal client timeout, and its video-analysis workflow stalls or times out against the emulator where it completes in seconds against AWS. Any pagination logic a client has over GetFaceDetection is dead code here, since it is only reachable after SUCCEEDED.

Fix: the stored-video start path's synchronous media measurement and the job clock it feeds — StartFaceDetection's handler must answer promptly (measurement off the request path or bounded far below a client's poll budget) and the job must become SUCCEEDED on a span a poller can observe, so GetFaceDetection's handler serves the SUCCEEDED page with Faces sorted by Timestamp, VideoMetadata, and NextToken only when the page is truncated. Note: the open issue 20261127T144756Z-rekognition-getfacedetection-stub.md names GetFaceDetection as an unimplemented scaffold stub; the handler is implemented now (it reports the job, its page and its token), and this is a distinct defect in how long the start/clock path takes to deliver a SUCCEEDED job, not that stub.

Traces: rekognition.get-face-detection-one-per-page-walk-matches-the-time-sorted-full-result — "AssertionError: face detection job unfinished after -31s" raised from the GetFaceDetection poll loop after the first answer carried JobStatus=IN_PROGRESS.

## Evidence
Expected (AWS): GetFaceDetection(JobId=<job of a 3 s face clip>) reports JobStatus="SUCCEEDED" within seconds of StartFaceDetection, carrying VideoMetadata and Faces sorted ascending by Timestamp, no NextToken on the default 1000-result page, and a MaxResults=1 walk through the returned NextToken values that yields exactly those same detections once each.

Actual (emulator): the first GetFaceDetection poll after StartFaceDetection returned JobStatus="IN_PROGRESS", and the check's polling budget was already exhausted when the job was started (budget = time remaining - 90 s reserve = -31 s), so the loop raised immediately: "AssertionError: face detection job unfinished after -31s" (check_rekognition_get_face_detection_one_per_page_walk_matches_the_time_sorted_full_result.py line 30, called from line 78). No SUCCEEDED answer, no Faces array, no NextToken walk was ever observed. Handler sources involved: src/ops/start_face_detection.rs (calls state::video_analysis::start, which measures the media), src/state/video_media.rs (MAX_ANALYSIS_TIME = 20 s per start), src/state/video_jobs.rs (COMPLETION_SPAN = 3 s, status_at).

## Steps to Reproduce
1. Boot the emulator and point a boto3 client at it (rekognition + s3).
2. Create a bucket and PutObject a short (~3 s) H.264/MP4 clip containing a face.
3. job_id = rekognition.start_face_detection(Video={'S3Object': {'Bucket': b, 'Name': k}})['JobId'] — time this call; it blocks while the media is measured.
4. Poll rekognition.get_face_detection(JobId=job_id) every 2 s and measure how long the status stays 'IN_PROGRESS' relative to the time already consumed by step 3.
5. Once SUCCEEDED, assert Faces is non-empty and sorted by Timestamp, that no NextToken is present on the default page, and that walking with MaxResults=1 through every NextToken reproduces exactly the full result.
Observed: step 3 consumes the client's budget and step 4 still answers 'IN_PROGRESS', so step 5 is never reached (replay: rekognition.get-face-detection-one-per-page-walk-matches-the-time-sorted-full-result).
