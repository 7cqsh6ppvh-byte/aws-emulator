Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: s3.copy-object-refuses-a-source-one-byte-over-5-gib-and-copies-one-at-5-gib s3.upload-part-copy-refuses-a-part-one-byte-over-5-gib-and-takes-one-at-5-gib s3.s3x-s3express-session-and-listing-expired-token-denied
Issue-Shape-Id: com.amazonaws.s3#AmazonS3
Issue-Key: s3.copy-object-refuses-a-source-one-byte-over-5-gib-and-copies-one-at-5-gib|_assemble#11|Timeout|s3.complete_multipart_upload(
Issue-Key: s3.upload-part-copy-refuses-a-part-one-byte-over-5-gib-and-takes-one-at-5-gib|_quadruple#11|Timeout|s3.complete_multipart_upload(
Issue-Key: s3.s3x-s3express-session-and-listing-expired-token-denied|run#24|AssertionError|assert st["pinned"] == len(st["ops"]), (
Issue-Commit: 2c54b7df630d00fe9b4ffaa9e0b9f3cf9c73d4ec

# s3: the 5 GiB server-side copy boundary still produces no answer at all (CopyObject and UploadPartCopy), and two of 33 directory-bucket session requests are answered retryably (3 causes)

> _Note: this issue was identified against the code base at commit `2c54b7df630d00fe9b4ffaa9e0b9f3cf9c73d4ec`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CopyObject

## Description
Three root causes in the s3 service, all under the suite's `### s3` heading; none of the three failing checks is marked ALREADY FILED or OWNED by an open issue in the replay report. Each cause is a distinct defect and each must be closed before this issue is submitted.

--------------------------------------------------------------------
Cause 1 of 3: a CopyObject whose source is at or around the 5 GiB single-request limit produces no response at all — the check is killed at its 60 s ceiling, so neither the accepted 5 GiB copy nor the over-limit refusal is observable. Failing check: s3.copy-object-refuses-a-source-one-byte-over-5-gib-and-copies-one-at-5-gib.

AWS: Smithy (com.amazonaws.s3#AmazonS3) binds CopyObject as PUT /{Bucket}/{Key+}?x-id=CopyObject with required `CopySource` (header x-amz-copy-source, pattern ^\/?.+\/.+$) answering HTTP 200 with a CopyObjectResult payload, and models no size error, so the boundary class is documented/recorded behavior: AWS copies a source of exactly 5368709120 bytes in one CopyObject request (200; the destination reads back byte for byte at the head, the midpoint and the tail) and refuses a source one byte larger with HTTP 400, code `InvalidRequest` and the message "The specified copy source is larger than the maximum allowable size for a copy source: 5368709120" — the whole sentence is fixed text and the trailing 5368709120 is the fixed 5 GiB constant, not a value from the request. After the refusal the destination key must not exist (HeadObject 404) and the source must be unchanged. Equally a requirement for this path: UploadPartCopy is a server-side copy, so assembling a large object by repeatedly copying an existing object into parts moves no bytes through the client and completes in server time.

Emulator: no answer on this path. `Error: Check timed out after 60.0s` — no HTTP status, no code and no message were produced for any call. The server-side assembly the scenario needs (CreateMultipartUpload, four concurrent whole-object UploadPartCopy calls per doubling step, CompleteMultipartUpload: 5 MiB -> 20 -> 80 -> 320 -> 1280 MiB -> 5 GiB and 5 GiB+1) does not complete, so the 5 GiB sources are never even materialised and the divergence is the absence of any answer.

Why: a client that moves or re-encrypts large objects without downloading them — the whole point of CopyObject — hangs instead of either copying or being told the source exceeds the per-request limit. It cannot distinguish "too large" from "slow", and a pipeline that branches on `InvalidRequest` to fall back to a multipart copy never reaches that branch.

Fix: the CopyObject handler and the object-state/byte-store path it reads a source through (it must perform a server-side copy rather than a client-paced byte transfer), plus the source-size validation that must raise the 400 InvalidRequest refusal above while accepting exactly 5368709120 bytes.

Traces: s3.copy-object-refuses-a-source-one-byte-over-5-gib-and-copies-one-at-5-gib. Open issue naming the same cause, which the replay report does NOT mark as owning this check (its Issue-Key pins the `_assemble#10` frame, while the harness now reports a whole-check timeout): 20261130T223009Z-s3-the-copyobject-uploadpartcopy-path-never-answers-at.md — a fixer closing that issue must re-replay this check.

--------------------------------------------------------------------
Cause 2 of 3: the same absence of any answer on the UploadPartCopy per-part 5 GiB boundary. Failing check: s3.upload-part-copy-refuses-a-part-one-byte-over-5-gib-and-takes-one-at-5-gib. The fixed issue 20261130T062117Z-s3-uploadpartcopy-at-the-5-gib-part-boundary.md claimed this path; its fix did not land — the check still times out with no response.

AWS: Smithy models UploadPartCopy as PUT /{Bucket}/{Key+}?x-id=UploadPartCopy with required Bucket (httpLabel), Key (httpLabel, @length min 1), PartNumber (httpQuery partNumber), UploadId (httpQuery uploadId) and CopySource (header x-amz-copy-source, required, pattern ^\/?.+\/.+$), plus optional CopySourceRange (header x-amz-copy-source-range), answering 200 with a CopyPartResult; it models no errors of its own, so the refusal class is recorded behavior. AWS caps one copied part at 5368709120 bytes however it is supplied: a CopySourceRange of exactly that length is accepted (200, CopyPartResult with the part ETag), while a range one byte larger — and, equivalently, a whole-source copy of a 5368709121-byte object with no CopySourceRange — is refused HTTP 400 `InvalidRequest` with the same fixed sentence "The specified copy source is larger than the maximum allowable size for a copy source: 5368709120". After the refusals ListParts must show only the one accepted part, at the limit size: a refused UploadPartCopy records no part.

Emulator: `Error: Check timed out after 60.0s` — neither the 200 at the limit nor the InvalidRequest refusal is produced, and no part is recorded; the chain of whole-object UploadPartCopy calls that assembles the oversized source does not complete either.

Why: a server-side multipart copy — the standard way to move, re-key or re-encrypt a large object without downloading it — hangs. A copy pipeline that sizes its parts against the documented limit can never confirm the limit, and retry/backoff keyed on InvalidRequest never fires.

Fix: the UploadPartCopy handler, the per-part/range size validation that must raise the InvalidRequest refusal before any part is recorded, and the multipart object state it reads the copy source through, so a copy whose source is an assembled multipart object completes at all.

Traces: s3.upload-part-copy-refuses-a-part-one-byte-over-5-gib-and-takes-one-at-5-gib. Prior issue on this cause, now marked fixed but reproducing unchanged: 20261130T062117Z-s3-uploadpartcopy-at-the-5-gib-part-boundary.md; related: 20261130T223009Z-s3-the-copyobject-uploadpartcopy-path-never-answers-at.md.

--------------------------------------------------------------------
Cause 3 of 3: on an S3 Express directory bucket, two of the 33 data-plane requests signed with a pinned CreateSession token were signed twice, i.e. the emulator did not answer those two requests with one final response. Failing check: s3.s3x-s3express-session-and-listing-expired-token-denied.

AWS: Smithy binds CreateSession as GET /{Bucket}?session, returning a required `Credentials` (SessionCredentials) member; the token is then carried as `x-amz-s3session-token` on directory-bucket data-plane calls. Recorded behavior: every such GetObject/PutObject is answered once and finally — a single 200 while the token is live, a single 403 AccessDenied "Access Denied" once its server-declared Expiration has passed. botocore emits `before-call` once per API call and signs once per ATTEMPT, so on AWS the number of signings equals the number of API calls; a second signing of the same call happens only when the SDK retries the attempt, which it does for a retryable answer (5xx, a throttling code, a redirect).

Emulator: 35 signings for 33 API calls. `AssertionError: expired: not every call was signed with the pinned session: pinned=35 ops=['GetObject' x32, 'PutObject']`. Everything the check grades about session expiry passed before this: the 300 s lifetime, the refusal arriving within the allowed window after Expiration as ('AccessDenied', 403, 'Access Denied') for both GetObject and PutObject, the refused write leaving no object, and a freshly minted token reading the object again. The only divergence is that two of those requests needed a second signed attempt. Hypothesis: the directory-bucket data path answers intermittently with a retryable status (a 5xx, a throttle or a redirect) instead of the single final answer AWS gives; the check does not capture that intermediate response, so the observable is the extra attempt itself.

Why: a client sees failures AWS never produces. Retries it did not budget for inflate latency and request counts, a retried non-idempotent write can be applied twice, and any caller measuring an error budget or asserting exactly-once delivery on the S3 Express data plane reaches the wrong conclusion.

Fix: the directory-bucket (S3 Express) data-plane path in the GetObject/PutObject handlers and whatever front-end layer can emit a retryable status on it — every such request must receive exactly one final response (200, or 403 AccessDenied once the session token has expired).

Traces: s3.s3x-s3express-session-and-listing-expired-token-denied.

## Evidence
Replay of simparity-behavioral-aws-v1 against the emulator built from this checkout: 3004/3407 passed (88.2%); 331 mismatched, 72 errored. All three checks are listed under the report's `### s3` heading, unmarked.

Cause 1 — [mismatch] s3.copy-object-refuses-a-source-one-byte-over-5-gib-and-copies-one-at-5-gib
  Error: Check timed out after 60.0s
Expected (as the check grades it): HeadObject reports ContentLength 5368709120 for the assembled 'at-limit' object and 5368709121 for 'over-limit'; CopyObject of 'at-limit' answers 200 and the destination reports ContentLength 5368709120 with ranged GETs at bytes=0-63, at the midpoint and at bytes=-64 all returning the source's bytes; CopyObject of 'over-limit' is refused ('InvalidRequest', 'The specified copy source is larger than the maximum allowable size for a copy source: 5368709120'); HeadObject on the refused destination key answers 404 and the source still has 5368709121 bytes.
Actual: no HTTP status, error code or message was produced inside the budget — there is nothing to compare; the divergence is the absence of any answer. Bucket and key names are per-run values; the graded parts are the 200 at the limit, the InvalidRequest code, the fixed sentence with its fixed 5368709120 limit, and the destination's absence after the refusal.

Cause 2 — [mismatch] s3.upload-part-copy-refuses-a-part-one-byte-over-5-gib-and-takes-one-at-5-gib
  Error: Check timed out after 60.0s
Expected: UploadPartCopy(PartNumber=1, CopySourceRange='bytes=0-5368709119') -> 200 with CopyPartResult.ETag; UploadPartCopy(PartNumber=2, CopySourceRange='bytes=0-5368709120') -> ('InvalidRequest', 'The specified copy source is larger than the maximum allowable size for a copy source: 5368709120'); UploadPartCopy(PartNumber=3, no CopySourceRange, over a 5368709121-byte source) -> the same refusal; ListParts then shows exactly {1: 5368709120}.
Actual: no answer at all inside the 60 s budget, and the preceding server-side assembly never completes.

Cause 3 — [mismatch] s3.s3x-s3express-session-and-listing-expired-token-denied
  File "check_s3_s3x_s3express_session_and_listing_expired_token_denied.py", line 212, in run
  assert st["pinned"] == len(st["ops"])
  AssertionError: expired: not every call was signed with the pinned session: pinned=35 ops=['GetObject', ... 32 GetObject entries ..., 'PutObject']
Expected: one signed attempt per API call, i.e. pinned == len(ops) == 33, because each directory-bucket GetObject/PutObject carrying the pinned x-amz-s3session-token is answered once and finally (200 while live; 403 AccessDenied 'Access Denied' after Expiration). Every other assertion in the check passed, including the ('AccessDenied', 403, 'Access Denied') refusals and the fresh-token positive control.
Actual: 35 signings for 33 API calls — two calls were retried, so two requests were answered retryably rather than finally. The absolute counts depend on how many polling reads fit the token's lifetime and are not themselves the requirement; the requirement is one attempt per call.

## Steps to Reproduce
Cause 1:
1. CreateBucket (with CreateBucketConfiguration.LocationConstraint outside us-east-1) and PutBucketTagging.
2. PutObject a 5 MiB body under key 'seed'.
3. Four times, assemble the next object as four server-side copies of the previous one: CreateMultipartUpload, four concurrent UploadPartCopy calls (CopySource = the previous key, no CopySourceRange, PartNumber 1..4), CompleteMultipartUpload — producing 20, 80, 320 and 1280 MiB objects.
4. Assemble 'at-limit' the same way from the 1280 MiB object (4 x 1280 MiB = 5368709120 bytes) and 'over-limit' as the same four copies plus a 1-byte UploadPart as part 5 (5368709121 bytes). HeadObject both and expect those ContentLengths.
5. CopyObject 'at-limit' -> a new key: expect 200, a destination of 5368709120 bytes, and the source bytes at the head, midpoint and tail ranges.
6. CopyObject 'over-limit' -> a new key: expect 400 InvalidRequest 'The specified copy source is larger than the maximum allowable size for a copy source: 5368709120', HeadObject 404 on the destination, and the source unchanged.
7. Re-replay: s3.copy-object-refuses-a-source-one-byte-over-5-gib-and-copies-one-at-5-gib.

Cause 2:
1. Steps 1-4 above, assembling a 5368709121-byte source.
2. CreateMultipartUpload a target key, then: (a) UploadPartCopy PartNumber=1 CopySourceRange='bytes=0-5368709119' -> 200 with CopyPartResult; (b) PartNumber=2 CopySourceRange='bytes=0-5368709120' -> 400 InvalidRequest with the fixed sentence; (c) PartNumber=3 with no CopySourceRange over the 5 GiB+1 source -> the same refusal; (d) ListParts -> only part 1, sized 5368709120.
3. Re-replay: s3.upload-part-copy-refuses-a-part-one-byte-over-5-gib-and-takes-one-at-5-gib.

Cause 3:
1. CreateBucket a directory bucket ('<base>--<zone-id>--x-s3', Location Type AvailabilityZone, Bucket Type Directory, DataRedundancy SingleAvailabilityZone) and PutObject a key.
2. CreateSession(SessionMode=ReadWrite) and build a client that signs with exactly those credentials and never re-mints (no CreateSession may appear in its operation list).
3. Poll GetObject on that client every 10 s until it is refused; then PutObject once with the same expired token. Each call must receive exactly one final answer: 200 while the token is live, 403 AccessDenied 'Access Denied' after its Expiration — no 5xx, throttle or redirect that makes the SDK re-sign and retry.
4. Count signing attempts against API calls: they must be equal (today 35 attempts for 33 calls).
5. Re-replay: s3.s3x-s3express-session-and-listing-expired-token-denied.
