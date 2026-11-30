Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: s3.upload-part-copy-refuses-a-part-one-byte-over-5-gib-and-takes-one-at-5-gib
Issue-Shape-Id: com.amazonaws.s3#AmazonS3
Issue-Key: s3.upload-part-copy-refuses-a-part-one-byte-over-5-gib-and-takes-one-at-5-gib|_quadruple#10|Timeout|parts = list(pool.map(one, [1, 2, 3, 4]))
Issue-Commit: deab19be3503a9749b5c3a564ef899dfa5aa6ba8

# s3: UploadPartCopy at the 5 GiB part boundary never answers — a part of exactly 5 GiB is neither accepted nor is an over-limit part refused with InvalidRequest, so the whole copy-limits scenario reaches no verdict

> _Note: this issue was identified against the code base at commit `deab19be3503a9749b5c3a564ef899dfa5aa6ba8`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
UploadPartCopy

## Description
Cause 1 of 1: a multipart copy that exercises the 5 GiB per-part limit produces no response at all — the check consumes its entire 60 s budget without the emulator either taking the part at exactly 5 GiB or refusing the one a byte larger. Failing check id: s3.upload-part-copy-refuses-a-part-one-byte-over-5-gib-and-takes-one-at-5-gib.

AWS: Smithy (com.amazonaws.s3#AmazonS3) models UploadPartCopy as PUT /{Bucket}/{Key+}?x-id=UploadPartCopy with required members Bucket (httpLabel), Key (httpLabel, @length min 1), PartNumber (httpQuery partNumber), UploadId (httpQuery uploadId) and CopySource (header x-amz-copy-source, required, @pattern ^\/?.+\/.+$), plus the optional CopySourceRange (header x-amz-copy-source-range); the operation models no errors of its own, so the refusal class below is recorded behavior only. AWS caps a single copied part at 5 GiB however it is supplied (https://docs.aws.amazon.com/AmazonS3/latest/userguide/qfacts.html): a CopySourceRange of exactly 5368709120 bytes is accepted and answers 200 with a CopyPartResult carrying the part's ETag, while a range one byte larger — and, equivalently, a whole-source copy of a 5368709120+1-byte object with no CopySourceRange at all — is refused HTTP 400 with error code InvalidRequest and the message "The specified copy source is larger than the maximum allowable size for a copy source: 5368709120". The whole sentence is fixed text, including the limit 5368709120, which is the constant limit and not a value taken from the request. After the two refusals ListParts must show only the one accepted part, at the limit size: a refused UploadPartCopy records no part.

Emulator: neither outcome is produced. The replay ends with "Error: Check timed out after 60.0s" — no 200, no InvalidRequest refusal, and no part recorded; the boundary is never reached because the emulator does not complete the UploadPartCopy calls (nor the chain of whole-object UploadPartCopy calls the scenario uses to assemble the oversized source in the first place).

Why: a client doing a server-side multipart copy — the standard way to move, re-key or re-encrypt a large object without downloading it — hangs instead of either copying the part or being told the source/range exceeds the 5 GiB limit. A copy pipeline that sizes its parts against the documented limit can never confirm the limit, cannot distinguish "too large" from "slow", and its retry/backoff logic keyed on InvalidRequest never fires.

Fix: the UploadPartCopy handler, the source/range size validation that must raise the InvalidRequest refusal before any part is recorded, and the multipart object state it reads the copy source through (so that a copy whose source is an assembled multipart object completes at all).

Traces: s3.upload-part-copy-refuses-a-part-one-byte-over-5-gib-and-takes-one-at-5-gib.

Related already-open issue, which does NOT own this check in the replay report: 20261129T102142Z-s3-7-net-new-causes-copyobject-uploadpartcopy-at.md describes the same 5 GiB boundary family (its Cause 1 covers CopyObject and names this check among its traces), but the replay report returns this check with no owning issue and no blocking stub, so it is filed here; a fixer closing that issue should re-replay this check too.

## Evidence
Failing check (replay against the emulator built from this checkout):

[mismatch] s3.upload-part-copy-refuses-a-part-one-byte-over-5-gib-and-takes-one-at-5-gib
  Error: Check timed out after 60.0s

No HTTP status, error code or message was produced inside the budget, so there is nothing to compare: the divergence is the absence of any answer.

Expected (as the check grades it):
  - UploadPartCopy(PartNumber=1, CopySource=<assembled object>, CopySourceRange="bytes=0-5368709119") -> 200 with CopyPartResult.ETag (a part of exactly 5368709120 bytes is accepted).
  - UploadPartCopy(PartNumber=2, same source, CopySourceRange="bytes=0-5368709120") -> ('InvalidRequest', 'The specified copy source is larger than the maximum allowable size for a copy source: 5368709120').
  - UploadPartCopy(PartNumber=3, same source, no CopySourceRange, source is 5368709121 bytes) -> the same ('InvalidRequest', '...: 5368709120').
  - ListParts then shows exactly {1: 5368709120} — the two refused parts are not recorded.

Actual: the run never gets that far. The scenario first assembles the oversized source with five rounds of four concurrent whole-object UploadPartCopy calls plus CompleteMultipartUpload (5 MiB -> 20 -> 80 -> 320 -> 1280 MiB -> 5 GiB + 1), and the 60 s budget is consumed with no answer. The bucket name, key names and the per-run object ids are per-run values and are not part of the requirement; the graded parts are the 200-at-the-limit, the InvalidRequest code, the fixed sentence with its fixed 5368709120 limit, and the ListParts content afterwards.

## Steps to Reproduce
1. CreateBucket (with CreateBucketConfiguration.LocationConstraint outside us-east-1).
2. PutObject key 'base' with 5 MiB of bytes.
3. Four times over, CreateMultipartUpload a new key and issue four concurrent UploadPartCopy calls (PartNumber 1..4) whose CopySource is the previous key with no CopySourceRange, then CompleteMultipartUpload — growing the object 5 MiB -> 20 -> 80 -> 320 -> 1280 MiB.
4. Once more, quadruple the 1280 MiB object and add a 1-byte UploadPart as part 5, completing an object of exactly 5368709121 bytes (HeadObject.ContentLength confirms 5 GiB + 1).
5. CreateMultipartUpload a target key, then:
   a. UploadPartCopy PartNumber=1, CopySourceRange='bytes=0-5368709119' — AWS answers 200 with a CopyPartResult.
   b. UploadPartCopy PartNumber=2, CopySourceRange='bytes=0-5368709120' — AWS answers 400 InvalidRequest 'The specified copy source is larger than the maximum allowable size for a copy source: 5368709120'.
   c. UploadPartCopy PartNumber=3 with no CopySourceRange over the 5 GiB + 1 source — AWS answers the same refusal.
   d. ListParts — AWS shows only part 1, sized 5368709120.
Against the emulator none of steps 3-5 produce an answer within the budget.
6. Re-replay to confirm: s3.upload-part-copy-refuses-a-part-one-byte-over-5-gib-and-takes-one-at-5-gib.
