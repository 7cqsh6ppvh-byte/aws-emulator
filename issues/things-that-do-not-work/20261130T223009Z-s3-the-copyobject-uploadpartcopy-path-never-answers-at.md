Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: s3.copy-object-refuses-a-source-one-byte-over-5-gib-and-copies-one-at-5-gib
Issue-Shape-Id: com.amazonaws.s3#AmazonS3
Issue-Key: s3.copy-object-refuses-a-source-one-byte-over-5-gib-and-copies-one-at-5-gib|_assemble#10|Timeout|parts = list(pool.map(copy_part, range(1, 5)))
Issue-Commit: 73fec43205ecca21b147bb0ebb2509d3b4f4091d

# s3: the CopyObject/UploadPartCopy path never answers at the 5 GiB single-request copy boundary — the 5 GiB-source copy and the over-limit InvalidRequest refusal are both unreachable

> _Note: this issue was identified against the code base at commit `73fec43205ecca21b147bb0ebb2509d3b4f4091d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CopyObject

## Description
One net-new root cause in the s3 service.

Related open issue: 20261129T102142Z-s3-7-net-new-causes-copyobject-uploadpartcopy-at.md describes the same copy-limit family as its Cause 1, but the replay report does NOT mark this check as OWNED by it (the check's replay key has moved — the timeout is now reported by the harness as a whole-check timeout rather than from the `_assemble` ThreadPoolExecutor frame that issue's Issue-Key pins). It is therefore filed here so the cause is not left un-gated.

Cause 1 of 1: a server-side copy whose source is at or around the 5 GiB single-request limit never produces any response at all; the whole check consumes its budget without the emulator answering, so neither the accepted 5 GiB copy nor the over-limit refusal is ever observable.
  AWS: Smithy (com.amazonaws.s3#AmazonS3): CopyObject is PUT /{Bucket}/{Key+}?x-id=CopyObject with required `CopySource` (header x-amz-copy-source, pattern ^\/?.+\/.+$) and answers HTTP 200 with a `CopyObjectResult` payload; UploadPartCopy is PUT /{Bucket}/{Key+}?x-id=UploadPartCopy with required `CopySource`, `PartNumber`, `UploadId` plus optional `CopySourceRange` (header x-amz-copy-source-range) and answers HTTP 200 with `CopyPartResult`. Neither models a size error, so the boundary behaviour is documented/recorded behavior: AWS copies a source of exactly 5 GiB in one CopyObject request (200, CopyObjectResult carrying ETag and LastModified; the destination reads back byte for byte at any range) and refuses a source one byte larger with HTTP 400, error code `InvalidRequest` and the message "The specified copy source is larger than the maximum allowable size for a copy source: 5368709120". In that message the whole sentence is fixed text and the trailing limit is the fixed constant 5368709120 (5 GiB in bytes) — nothing in it is taken from the request. After the refusal the destination key must not exist (HeadObject answers 404) and the source must be unchanged. The same 5 GiB ceiling applies to an UploadPartCopy `CopySourceRange`. Equally a requirement for this path: UploadPartCopy is a server-side copy, so assembling a large object by repeatedly copying an existing object into parts moves no bytes through the client and completes in server time.
  Emulator: no answer is produced on this path at all. The check ends with "Error: Check timed out after 60.0s": the emulator returns neither a 200 nor the InvalidRequest refusal, and the preceding server-side assembly (CreateMultipartUpload, four concurrent UploadPartCopy calls per doubling step, CompleteMultipartUpload) does not complete, so the 5 GiB and 5 GiB+1 sources are never even materialised. The emulator therefore has no observable behaviour at the copy-size boundary, and its server-side copy path does not make progress on large sources.
  Why: a client that moves or re-encrypts large objects without downloading them — the whole purpose of CopyObject/UploadPartCopy — hangs instead of either copying or being told the source exceeds the per-request limit. A multipart-copy pipeline never finishes, and a client that branches on `InvalidRequest` to fall back to a multipart copy never reaches that branch because no error is returned.
  Fix: the CopyObject and UploadPartCopy handlers and the object-state/byte-store path they read a source through (it must perform a server-side copy rather than a client-paced byte transfer), plus the source-size validation in those handlers that must raise the 400 InvalidRequest refusal above when the source (or CopySourceRange) exceeds 5368709120 bytes while accepting exactly that size.
  Traces: s3.copy-object-refuses-a-source-one-byte-over-5-gib-and-copies-one-at-5-gib.

## Evidence
Cause 1 — s3.copy-object-refuses-a-source-one-byte-over-5-gib-and-copies-one-at-5-gib [mismatch]
  Expected (AWS): the check assembles a 5 MiB seed into a 5 GiB object by four successive UploadPartCopy doublings (5 -> 20 -> 80 -> 320 -> 1280 MiB, then a 4x copy to 5 GiB) and a 5 GiB+1 variant, then:
    - HeadObject reports ContentLength 5368709120 for "at-limit" and 5368709121 for "over-limit";
    - CopyObject of "at-limit" answers 200 and the destination HeadObject reports ContentLength 5368709120, with ranged GETs at the head, the midpoint and the tail all returning the source's bytes;
    - CopyObject of "over-limit" is refused with ('InvalidRequest', 'The specified copy source is larger than the maximum allowable size for a copy source: 5368709120');
    - HeadObject on the refused destination key answers 404 and the source still has 5368709121 bytes.
  Actual (emulator): Error: Check timed out after 60.0s — no HTTP status, no error code and no message were produced on any of these calls; the server-side assembly never completed, so the emulator returned neither the 200 copy nor the InvalidRequest refusal.
  Fixed vs variable parts of the required message: "The specified copy source is larger than the maximum allowable size for a copy source: " is fixed text and 5368709120 is the fixed 5 GiB limit constant; the bucket and key names in the request are per-run values and do not appear in the message.

## Steps to Reproduce
1. CreateBucket (with CreateBucketConfiguration.LocationConstraint outside us-east-1) and PutBucketTagging.
2. PutObject a 5 MiB body under key "seed".
3. Four times, assemble the next object as four server-side copies of the previous one: CreateMultipartUpload, four concurrent UploadPartCopy calls (CopySource = the previous key, PartNumber 1..4), CompleteMultipartUpload — producing 20, 80, 320 and 1280 MiB objects.
4. Assemble "at-limit" the same way from the 1280 MiB object (4 x 1280 MiB = 5368709120 bytes) and "over-limit" as the same four copies plus a 1-byte UploadPart as part 5 (5368709121 bytes).
5. HeadObject both; expect ContentLength 5368709120 and 5368709121.
6. CopyObject "at-limit" -> "copy-of-at-limit"; expect 200 and a destination of 5368709120 bytes that reads back the source bytes at the head, midpoint and tail ranges.
7. CopyObject "over-limit" -> "copy-of-over-limit"; expect 400 InvalidRequest "The specified copy source is larger than the maximum allowable size for a copy source: 5368709120", HeadObject 404 on the destination, and the source unchanged.
Against the emulator the run produces no response on this path and the check is killed at the 60 s cap.
