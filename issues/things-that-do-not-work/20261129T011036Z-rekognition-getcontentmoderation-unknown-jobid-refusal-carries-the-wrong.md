Issue-Source: trace-sweep-divergence
Issue-Trace: rekognition-get-content-moderation-request-validation
Issue-Step: task#1
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: rekognition-get-content-moderation-request-validation
Issue-Shape-Id: com.amazonaws.rekognition#RekognitionService
Issue-Key: rekognition|GetContentModeration|4xx->4xx|$.Message
Issue-Commit: 583150fcb9509d99b7550ab76dc1b87e5ae288ef

# Rekognition GetContentModeration unknown-JobId refusal carries the wrong ResourceNotFoundException message text

> _Note: this issue was identified against the code base at commit `583150fcb9509d99b7550ab76dc1b87e5ae288ef`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetContentModeration

## Description
One net-new root cause in the emulated Rekognition stored-video analysis surface. No open issue covers it: 20261128T160000Z-rekognition-stored-video-get-operations-report-no-videometadata.md is about the absent VideoMetadata member on finished jobs (and names a `get-content-moderation-...-job-id-rejected` behavioral check only incidentally, never the refusal wording); 20261127T144756Z-rekognition-ppe-4-mib-image-limit-not-enforced.md covers the PPE byte ceiling, the StartFaceDetection video-reference sentences, the idempotency-token sentence and GetLabelDetection's empty result; 20261128T154758Z-rekognition-request-validation-emits-wrong-error-class-and.md covers ValidationException constraint-sentence wording and error class for blank/list-member/pattern-constrained inputs, which is the OTHER step of this same fixture (task#2) and a different code path (member validation, not resource lookup).

=== Cause 1 of 1: GetContentModeration words its unknown-JobId ResourceNotFoundException with an emulator-authored sentence that quotes the job id ===
AWS: GetContentModeration takes a required JobId (Smithy: GetContentModeration.JobId required, @length min 1 max 64, @pattern ^[a-zA-Z0-9-_]+$) and models ResourceNotFoundException among its errors (errorKind client, httpError 400; shape doc: "The resource specified in the request cannot be found."). A JobId that is well-formed against that pattern and length but names no job the account started is therefore NOT a member-validation failure — it passes validation and is refused by the resource lookup. Recorded behavior: HTTP 400 with __type/Code "ResourceNotFoundException" and the message "Could not find JobId". That message is entirely FIXED text: it interpolates nothing from the request — no job id, no account, no region — and the model states no other wording, so the recording is the requirement (recorded behavior only for the exact sentence; the status and error code are the recorded response's).
Emulator: the status and the error class are right (HTTP 400, ResourceNotFoundException), but the message is the emulator's own sentence "The job id: <jobId> does not exist", built as the fixed fragments "The job id: " + the JobId taken verbatim from the request + " does not exist". The recorded step sends a 64-hex-character JobId and the emulator echoes it back into the message; the echoed id is a per-request value, not part of any requirement — the defect is that AWS's sentence has no variable part at all and is different fixed text.
Why: a client that distinguishes "this job id was never started" from the other 400-class refusals of the stored-video Get… family by message text — polling loops, job reconciliation, log scrapers and test assertions that match AWS's sentence — never matches, so the not-found condition is misclassified even though the error code is correct. Code-only clients are unaffected, which is why this is MEDIUM rather than HIGH, but the message is part of the wire contract and a client that surfaces it shows users wording real Rekognition never emits. The id interpolation also makes the message non-constant, so an equality assertion against it can never be written.
Fix: GetContentModeration's handler — specifically the not-found branch where it constructs the ResourceNotFoundException for a JobId absent from the video-job store. The wording belongs with the family's modeled-error text so every stored-video Get… refuses an unknown job with the same AWS sentence, rather than each handler formatting its own.
Traces: rekognition-get-content-moderation-request-validation#task#1.

## Evidence
Fixture rekognition-get-content-moderation-request-validation, step task#1 (GetContentModeration with a syntactically valid but unknown JobId).

Expected (recorded AWS): HTTP 400, $.__type = "ResourceNotFoundException", $.Code = "ResourceNotFoundException", $.Message = "Could not find JobId".
Actual (emulator): HTTP 400, $.__type = "ResourceNotFoundException", $.Code = "ResourceNotFoundException", $.Message = "The job id: 0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef does not exist".

Replay verdict: mismatch on $.Message only — status and error class agree (expected_status 400, actual_status 400). The 64-character hex id in the actual message is the id this recording's request sent; the requirement is the fixed sentence "Could not find JobId", which has no variable part.

## Steps to Reproduce
1. Point an AWS SDK/botocore Rekognition client at the emulator's endpoint.
2. Call GetContentModeration with a JobId that satisfies the modeled constraints (1-64 chars matching ^[a-zA-Z0-9-_]+$, e.g. a 64-character hex string) but that no StartContentModeration call produced.
3. Inspect the error: the code is ResourceNotFoundException and the status is 400, as AWS answers, but read the Message — the emulator answers "The job id: <the id you sent> does not exist" where AWS answers the constant "Could not find JobId".
4. Or replay fixture rekognition-get-content-moderation-request-validation, step task#1.
