Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: rekognition.get-content-moderation-label-job-id-rejected
Issue-Shape-Id: com.amazonaws.rekognition#RekognitionService
Issue-Key: rekognition.get-content-moderation-label-job-id-rejected|run#25|AssertionError|assert got == ("ResourceNotFoundException", "Could not find JobId"), (
Issue-Commit: 3ed6e73ad0f66bad827d2809553532a68891edfa

# rekognition: the stored-video Get… family refuses a JobId of another analysis with an emulator-authored ResourceNotFoundException message instead of AWS's "Could not find JobId"

> _Note: this issue was identified against the code base at commit `3ed6e73ad0f66bad827d2809553532a68891edfa`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetContentModeration

## Description
One net-new root cause in the emulated Rekognition stored-video analysis surface, grounded in behavioral check rekognition.get-content-moderation-label-job-id-rejected. Related open issue, which does NOT cover this check: 20261129T011036Z-rekognition-getcontentmoderation-unknown-jobid-refusal-carries-the-wrong.md describes the same wording defect for GetContentModeration from a WIRE fixture (rekognition-get-content-moderation-request-validation#task#1) and is scoped to that one operation's handler; this behavioral check shows the defect is in the SHARED family helper and is reached both by an id that was never minted and by an id belonging to a SIBLING analysis of the family, and it is reached from GetLabelDetection as well. If that issue is fixed only inside GetContentModeration's own not-found branch, this check still fails.

=== Cause 1 of 1: a JobId that names no job of the asked analysis is refused with "The job id: <JobId> does not exist" instead of AWS's constant "Could not find JobId" ===
AWS: GetContentModeration and GetLabelDetection each take a required JobId (Smithy: GetContentModeration.JobId / GetLabelDetection.JobId required, @length min 1 max 64, @pattern ^[a-zA-Z0-9-_]+$) and each models ResourceNotFoundException (errorKind client, httpError 400; shape doc: "The resource specified in the request cannot be found."). A well-formed JobId that names no job of THAT analysis — one never minted, or one minted by a sibling stored-video analysis (a label-detection job id handed to GetContentModeration, a content-moderation job id handed to GetLabelDetection) — passes member validation and is refused by the resource lookup. Recorded behavior: HTTP 400, __type/Code "ResourceNotFoundException", Message "Could not find JobId". That Message is entirely FIXED text: it interpolates nothing — no job id, no analysis name, no account, no region — and the model states no other wording, so the recording is the requirement (recorded behavior only for the sentence itself; the 400 status and the error code are the recorded response's).
Emulator: status and error class are right (HTTP 400, ResourceNotFoundException) and the cross-analysis isolation is right (a sibling analysis's id does not resolve), but the Message is the emulator's own sentence: the fixed fragments "The job id: " + the JobId taken verbatim from the request + " does not exist". Replay of the check observed ('ResourceNotFoundException', 'The job id: <the 64-char id StartLabelDetection minted in that run> does not exist') where the check asserts ('ResourceNotFoundException', 'Could not find JobId'); the echoed id is a per-run value filling the emulator's template, not part of any requirement — the requirement is that AWS's sentence has NO variable part and is different fixed text. The same helper backs every Get… of the family, so GetLabelDetection, GetFaceDetection, GetCelebrityRecognition, GetTextDetection and GetSegmentDetection all answer the same non-AWS sentence.
Why: a client that distinguishes "this job id is not one of mine / not of this analysis" from the other 400-class refusals of the stored-video family by message text — polling loops, job reconciliation, log scrapers, test assertions matching AWS's sentence — never matches, so the not-found condition is misclassified even though the code is correct. Interpolating the id also makes the message non-constant, so an equality assertion against it can never be written. Code-only clients are unaffected, hence MEDIUM.
Fix: the family's modeled-error text, not one handler — the single helper that words a JobId naming no job of the asked analysis (the "video job not found" message used by the stored-video Get… resolution path), so every Get… of the family refuses an unknown or foreign job id with AWS's one constant sentence.
Traces: rekognition.get-content-moderation-label-job-id-rejected (the GetContentModeration(JobId=<label-detection job>) assertion; the check's next assertion, GetLabelDetection(JobId=<content-moderation job>), is the mirror of the same helper).

## Evidence
Behavioral check rekognition.get-content-moderation-label-job-id-rejected, verdict mismatch.

Expected (recorded AWS), for GetContentModeration given a JobId minted by StartLabelDetection: HTTP 400, Error.Code = "ResourceNotFoundException", Error.Message = "Could not find JobId" (fixed text, no variable part).
Actual (emulator): HTTP 400, Error.Code = "ResourceNotFoundException", Error.Message = "The job id: 36856c34282a571d8861403e28620770dc883a9d2c0b043411c9df2d2bd4a631 does not exist".

Fixed vs variable in the emulator's message: "The job id: " and " does not exist" are the emulator's fixed fragments; the 64-character hex id between them is the JobId that run's StartLabelDetection minted and the request carried — a per-run value, cited only to show the interpolation. AWS's message has no variable part at all.

The check fails on the first of two mirrored assertions; the second (GetLabelDetection given a content-moderation JobId, same expected pair) is answered by the same shared helper and diverges identically.

## Steps to Reproduce
1. Point a botocore/AWS SDK Rekognition client at the emulator's endpoint, and an S3 client at the emulator's S3 endpoint.
2. Create a bucket and put a small valid H.264 .mp4 object in it.
3. Call StartContentModeration(Video={S3Object:{Bucket,Name}}) and StartLabelDetection on the same object; keep both JobIds. Wait until each job leaves IN_PROGRESS.
4. Call GetContentModeration(JobId=<the StartLabelDetection job id>). It is refused, as AWS refuses it, with HTTP 400 ResourceNotFoundException — but read Message: the emulator answers "The job id: <the id you sent> does not exist" where AWS answers the constant "Could not find JobId".
5. Mirror it: GetLabelDetection(JobId=<the StartContentModeration job id>) diverges the same way. The same sentence appears for a JobId no Start… ever minted, and for every other Get… of the stored-video family.
6. Or replay behavioral check rekognition.get-content-moderation-label-job-id-rejected.
