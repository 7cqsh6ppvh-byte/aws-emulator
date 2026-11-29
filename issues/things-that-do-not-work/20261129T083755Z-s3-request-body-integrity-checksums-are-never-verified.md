Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: s3.delete-objects-crc32c-mismatch-rejected-and-deletes-nothing s3.delete-objects-sha256-body-mismatch-rejected-and-deletes-nothing s3.delete-objects-with-a-mismatched-crc32-checksum-rejected-and-no-delete-marker-lands s3.delete-objects-with-a-mismatched-md5-checksum-rejected-and-keys-survive s3.delete-objects-with-a-wrong-sha512-request-checksum-rejected s3.delete-objects-wrong-crc64nvme-body-checksum-rejected-and-keys-survive s3.quiet-delete-objects-with-a-mismatched-sha1-rejected-object-still-readable s3.restore-object-crc32-mismatch-rejected-and-no-restore-starts s3.restore-object-crc32c-mismatch-rejected-and-starts-no-restore s3.restore-object-sha256-body-mismatch-rejected-and-starts-no-restore s3.restore-object-with-a-mismatched-md5-checksum-rejected s3.restore-object-wrong-crc64nvme-rejected-and-no-restore-starts s3.deep-archive-restore-with-a-mismatched-sha512-rejected-and-the-matching-digest-accepted s3.put-object-with-a-malformed-content-md5-rejected s3.upload-part-with-a-malformed-content-md5-rejected s3.put-object-sha512-algorithm-header-without-a-checksum-rejected s3.put-object-lock-retention-without-an-integrity-checksum-rejected
Issue-Shape-Id: com.amazonaws.s3#AmazonS3
Issue-Key: s3.delete-objects-crc32c-mismatch-rejected-and-deletes-nothing|_rejection#16|AssertionError|raise AssertionError(f"expected the call to be refused, but it returned {result!r}")
Issue-Key: s3.delete-objects-sha256-body-mismatch-rejected-and-deletes-nothing|_refusal#18|AssertionError|raise AssertionError(f"DeleteObjects with a mismatched body SHA256 was accepted: {answer!r}")
Issue-Key: s3.delete-objects-with-a-mismatched-crc32-checksum-rejected-and-no-delete-marker-lands|_rejection#18|AssertionError|raise AssertionError(f"expected DeleteObjects to be refused, but it returned {result!r}")
Issue-Key: s3.delete-objects-with-a-mismatched-md5-checksum-rejected-and-keys-survive|_refusal#17|AssertionError|raise AssertionError(f"expected DeleteObjects to be refused, but it returned {result!r}")
Issue-Key: s3.delete-objects-with-a-wrong-sha512-request-checksum-rejected|_refusal#12|AssertionError|raise AssertionError(f"the call was expected to be refused but succeeded: {result!r}")
Issue-Key: s3.delete-objects-wrong-crc64nvme-body-checksum-rejected-and-keys-survive|_refusal#9|AssertionError|raise AssertionError(f"the call was expected to be refused but returned {result!r}")
Issue-Key: s3.quiet-delete-objects-with-a-mismatched-sha1-rejected-object-still-readable|_refused#9|AssertionError|raise AssertionError(f"expected a refusal, the call returned {out!r}")
Issue-Key: s3.restore-object-crc32-mismatch-rejected-and-no-restore-starts|_refusal#13|AssertionError|raise AssertionError(f"expected the call to be refused, but it succeeded: {result!r}")
Issue-Key: s3.restore-object-crc32c-mismatch-rejected-and-starts-no-restore|_code_and_message#15|AssertionError|raise AssertionError(f"the call was expected to fail but returned {result!r}")
Issue-Key: s3.restore-object-sha256-body-mismatch-rejected-and-starts-no-restore|_refused#17|AssertionError|raise AssertionError(f"RestoreObject with a mismatched body SHA256 was accepted: {answer!r}")
Issue-Key: s3.restore-object-with-a-mismatched-md5-checksum-rejected|_expect_refusal#17|AssertionError|raise AssertionError(f"{context} was accepted, expected {code}: {result!r}")
Issue-Key: s3.restore-object-wrong-crc64nvme-rejected-and-no-restore-starts|_error_of#9|AssertionError|raise AssertionError(f"the request was accepted, returning {value!r}")
Issue-Key: s3.deep-archive-restore-with-a-mismatched-sha512-rejected-and-the-matching-digest-accepted|_denial#9|AssertionError|raise AssertionError(f"the request should have been refused; it returned {reply!r}")
Issue-Key: s3.put-object-with-a-malformed-content-md5-rejected|run#9|AssertionError|assert got == want, f"PutObject with Content-MD5 as {label} answered {got!r}, expected {want!r}"
Issue-Key: s3.upload-part-with-a-malformed-content-md5-rejected|run#11|AssertionError|assert got == want, f"UploadPart with Content-MD5 as {label} answered {got!r}, expected {want!r}"
Issue-Key: s3.put-object-sha512-algorithm-header-without-a-checksum-rejected|_refusal#8|AssertionError|raise AssertionError(f"expected the call to be refused, but it succeeded: {result!r}")
Issue-Key: s3.put-object-lock-retention-without-an-integrity-checksum-rejected|_refusal#12|AssertionError|raise AssertionError(f"expected a refusal, but the upload was stored: {result!r}")
Issue-Commit: 5fadb113d3382ef5635d224aef655ee04999ac19

# s3: request-body integrity checksums are never verified outside PutObject (DeleteObjects, RestoreObject, retention writes)

> _Note: this issue was identified against the code base at commit `5fadb113d3382ef5635d224aef655ee04999ac19`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DeleteObjects

## Description
Four net-new root causes in how the S3 emulator handles request-payload integrity checksums. All four let a corrupted or mis-declared request body through, or refuse it with the wrong message.

Cause 1 of 4: DeleteObjects ignores the declared request checksum.
AWS: Smithy: DeleteObjects carries httpChecksum {requestAlgorithmMember: ChecksumAlgorithm, requestChecksumRequired: true}, so the x-amz-checksum-<alg> (or Content-MD5) value sent with the ?delete payload is recomputed over the body; a value that does not match the body is refused HTTP 400 with code BadDigest (Content-MD5: InvalidDigest/BadDigest) and nothing is deleted. The fixed text is S3's BadDigest message; the variable parts are the algorithm name and the keys in the request.
Emulator: every mismatch is accepted with HTTP 200 and a full Deleted list (or delete markers) — the objects named in the request are destroyed. Observed for crc32, crc32c, crc64nvme, sha1, sha256, sha512 and Content-MD5.
Why: a client that relies on the checksum to detect a truncated/garbled delete batch gets the batch applied anyway; silent data loss where AWS refuses the call.
Fix: the DeleteObjects handler's request validation (shared request-checksum verification used by the ?delete payload path).
Traces: s3.delete-objects-crc32c-mismatch-rejected-and-deletes-nothing, s3.delete-objects-sha256-body-mismatch-rejected-and-deletes-nothing, s3.delete-objects-with-a-mismatched-crc32-checksum-rejected-and-no-delete-marker-lands, s3.delete-objects-with-a-mismatched-md5-checksum-rejected-and-keys-survive, s3.delete-objects-with-a-wrong-sha512-request-checksum-rejected, s3.delete-objects-wrong-crc64nvme-body-checksum-rejected-and-keys-survive, s3.quiet-delete-objects-with-a-mismatched-sha1-rejected-object-still-readable.

Cause 2 of 4: RestoreObject ignores the declared request checksum.
AWS: Smithy: RestoreObject carries httpChecksum {requestAlgorithmMember: ChecksumAlgorithm}; a checksum header that does not match the ?restore body is refused HTTP 400 BadDigest and no restore is started.
Emulator: answers HTTP 202 Accepted and starts the restore for every mismatched crc32, crc32c, sha256, sha512 and md5 value.
Why: a corrupted restore request (wrong Days/Tier) is executed instead of refused, so the object is restored on terms the caller never sent.
Fix: the RestoreObject handler's request validation.
Traces: s3.restore-object-crc32-mismatch-rejected-and-no-restore-starts, s3.restore-object-crc32c-mismatch-rejected-and-starts-no-restore, s3.restore-object-sha256-body-mismatch-rejected-and-starts-no-restore, s3.restore-object-with-a-mismatched-md5-checksum-rejected, s3.restore-object-wrong-crc64nvme-rejected-and-no-restore-starts, s3.deep-archive-restore-with-a-mismatched-sha512-rejected-and-the-matching-digest-accepted.

Cause 3 of 4: a malformed Content-MD5 is refused with the wrong message.
AWS: a Content-MD5 that is not valid base64 is refused HTTP 400 InvalidDigest with the message 'The Content-MD5 you specified was invalid.' (fixed text; no variable part).
Emulator: answers InvalidDigest with 'The Content-MD5 or checksum value that you specified is not valid.'
Why: clients and tests that match on S3's documented message do not recognise the refusal.
Fix: the InvalidDigest message in the shared Content-MD5 validation used by PutObject and UploadPart.
Traces: s3.put-object-with-a-malformed-content-md5-rejected, s3.upload-part-with-a-malformed-content-md5-rejected.

Cause 4 of 4: a declared checksum algorithm with no checksum value, and an Object Lock retention write with no integrity checksum, are both accepted.
AWS: a PutObject that names x-amz-sdk-checksum-algorithm/SHA512 but sends no x-amz-checksum-sha512 is refused HTTP 400 InvalidRequest; a PutObjectRetention-style write that AWS requires an integrity checksum for is refused rather than stored.
Emulator: both are accepted HTTP 200; for the first the emulator even computes and returns an x-amz-checksum-sha512 of its own, so the response claims a checksum the caller never supplied.
Why: a client relying on S3 to reject an incompletely declared checksum gets a stored object whose returned checksum is server-invented, which defeats end-to-end integrity.
Fix: the PutObject handler's checksum header validation and the object-lock retention write path.
Traces: s3.put-object-sha512-algorithm-header-without-a-checksum-rejected, s3.put-object-lock-retention-without-an-integrity-checksum-rejected.

## Evidence
DeleteObjects, mismatched crc32: expected BadDigest/400 and no delete; got HTTP 200 'Deleted': [{'Key': 'archive/jan.log', 'DeleteMarker': True, ...}, ...].
DeleteObjects, mismatched Content-MD5: expected refusal; got HTTP 200 'Deleted': [{'Key': 'batch/a.txt'}, {'Key': 'batch/b.txt'}].
RestoreObject, mismatched x-amz-checksum-md5: expected BadDigest; got HTTP 202 (restore started).
UploadPart, Content-MD5 outside the base64 alphabet: got ('InvalidDigest', 'The Content-MD5 or checksum value that you specified is not valid.'), expected ('InvalidDigest', 'The Content-MD5 you specified was invalid.').
PutObject with x-amz-sdk-checksum-algorithm SHA512 and no checksum value: got HTTP 200 with a server-computed 'x-amz-checksum-sha512', expected a 400 refusal.

## Steps to Reproduce
1. Create a bucket and put two objects.
2. Send DeleteObjects for those keys with x-amz-checksum-crc32 (or Content-MD5) set to a value that is not the digest of the XML body: the emulator deletes the keys and answers 200.
3. Put an archived object and call RestoreObject with x-amz-checksum-sha256 not matching the restore body: the emulator answers 202.
4. Call UploadPart with Content-MD5 set to non-base64 text and read the error message.
5. Call PutObject with x-amz-sdk-checksum-algorithm: SHA512 and no x-amz-checksum-sha512 header.
