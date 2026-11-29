Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: s3.directory-bucket-logging-calls-rejected s3.directory-bucket-object-lock-rejected s3.directory-bucket-put-bucket-acl-rejected s3.directory-bucket-put-object-acl-rejected s3.directory-bucket-website-configuration-rejected s3.directory-bucket-acl-and-object-writer-ownership-rejected s3.get-bucket-request-payment-on-directory-bucket-rejected s3.server-access-log-target-on-directory-bucket-rejected s3.directory-bucket-policy-admits-only-create-session-rejected s3.create-session-encryption-context-other-than-bucket-arn-rejected s3.create-session-encryption-override-of-bucket-default-rejected s3.create-session-encryption-override-rejected s3.create-session-kms-override-on-sse-s3-directory-bucket-rejected s3.create-session-other-kms-key-on-sse-kms-directory-bucket-rejected s3.directory-bucket-default-kms-key-switch-to-another-key-rejected s3.directory-bucket-second-customer-managed-key-rejected s3.directory-bucket-second-customer-managed-key-rejected-first-key-kept s3.directory-bucket-sse-kms-key-override-rejected s3.put-object-directory-bucket-extra-encryption-context-pair-rejected s3.directory-bucket-conditional-delete-of-an-absent-key-rejected-while-plain-delete-succeeds s3.directory-bucket-delete-object-size-and-mtime-preconditions-rejected s3.directory-bucket-size-conditioned-delete-of-an-absent-key-rejected s3.s3-directory-delete-object-if-match-size-on-an-absent-key-rejected s3.directory-bucket-delete-objects-size-mismatch-entry-rejected s3.directory-bucket-delete-objects-size-mismatch-key-rejected-beside-a-deleted-match s3.s3-directory-delete-objects-size-mismatch-fails-only-that-key s3.directory-bucket-complete-multipart-with-a-part-number-gap-rejected s3.directory-bucket-complete-multipart-with-nonconsecutive-part-numbers-rejected s3.directory-bucket-complete-multipart-with-a-superseded-part-etag-rejected s3.directory-bucket-multipart-crc32-composite-checksum-is-stored-on-the-object s3.directory-bucket-abort-multipart-upload-discards-only-that-upload s3.directory-bucket-list-parts-tracks-overwritten-part-and-pages-by-marker s3.directory-bucket-list-uploads-unterminated-prefix-rejected s3.list-multipart-uploads-unterminated-prefix-on-directory-bucket-rejected s3.directory-bucket-abort-multipart-upload-if-match-initiated-time-mismatch-rejected s3.directory-bucket-abort-with-stale-initiated-time-rejected s3.directory-access-point-alias-writes-land-in-the-bucket-and-survive-its-delete s3.directory-bucket-delete-rejected-while-access-point-attached s3.directory-bucket-delete-with-access-point-rejected s3.directory-bucket-delete-with-an-open-multipart-upload-rejected s3.directory-bucket-delete-with-in-progress-multipart-upload-rejected s3.upload-part-content-md5-on-directory-bucket-rejected s3.get-object-attributes-directory-bucket-non-null-version-id-rejected s3.directory-bucket-inventory-unsupported-optional-field-rejected
Issue-Shape-Id: com.amazonaws.s3#AmazonS3
Issue-Key: s3.directory-bucket-logging-calls-rejected|run#13|AssertionError|assert write_code == "NotImplemented", f"PutBucketLogging gave code {write_code!r}"
Issue-Key: s3.directory-bucket-object-lock-rejected|run#13|AssertionError|assert (code, message) == ("NotImplemented", "This bucket does not support Object Locks."), (
Issue-Key: s3.directory-bucket-put-bucket-acl-rejected|run#18|AssertionError|assert (code, message) == (_EXPECTED_CODE, _EXPECTED_MESSAGE), (
Issue-Key: s3.directory-bucket-put-object-acl-rejected|run#19|AssertionError|assert (code, message) == ("NotSupported", "This bucket does not support ACLs"), (
Issue-Key: s3.directory-bucket-website-configuration-rejected|run#16|AssertionError|assert put_code == "NotImplemented", f"PutBucketWebsite on a directory bucket gave {put_code!r}"
Issue-Key: s3.directory-bucket-acl-and-object-writer-ownership-rejected|run#19|AssertionError|assert message == unsupported, f"PutBucketAcl on a directory bucket said {message!r}"
Issue-Key: s3.get-bucket-request-payment-on-directory-bucket-rejected|run#13|AssertionError|assert (code, message) == (
Issue-Key: s3.server-access-log-target-on-directory-bucket-rejected|_rejected#8|AssertionError|raise AssertionError(f"expected a refusal, the request succeeded with {out!r}")
Issue-Key: s3.directory-bucket-policy-admits-only-create-session-rejected|run#12|AssertionError|assert got == ("MalformedPolicy", "Policy has invalid action"), (
Issue-Key: s3.create-session-encryption-context-other-than-bucket-arn-rejected|_refusal#18|AssertionError|raise AssertionError(f"expected CreateSession to be refused, it returned {result!r}")
Issue-Key: s3.create-session-encryption-override-of-bucket-default-rejected|_refusal#6|AssertionError|raise AssertionError(f"expected a refusal, but the call succeeded and returned {out!r}")
Issue-Key: s3.create-session-encryption-override-rejected|_refusal#9|AssertionError|raise AssertionError(f"the call was accepted, answering {out!r}")
Issue-Key: s3.create-session-kms-override-on-sse-s3-directory-bucket-rejected|_refusal#9|AssertionError|raise AssertionError(f"the request was expected to be refused but succeeded: {answer!r}")
Issue-Key: s3.create-session-other-kms-key-on-sse-kms-directory-bucket-rejected|run#10|AssertionError|assert (granted.get("ServerSideEncryption"), granted.get("SSEKMSKeyId"), granted.get("BucketKeyEnabled")) == (
Issue-Key: s3.directory-bucket-default-kms-key-switch-to-another-key-rejected|_rejection#20|AssertionError|raise AssertionError(f"expected the request to be refused, but it was accepted: {reply!r}")
Issue-Key: s3.directory-bucket-second-customer-managed-key-rejected|_refusal#11|AssertionError|raise AssertionError(f"the request was expected to be refused but succeeded: {answer!r}")
Issue-Key: s3.directory-bucket-second-customer-managed-key-rejected-first-key-kept|_refused#13|AssertionError|raise AssertionError("a second customer managed key replaced the bucket's first one")
Issue-Key: s3.directory-bucket-sse-kms-key-override-rejected|_refusal#9|AssertionError|raise AssertionError(f"the call was expected to be refused but succeeded: {result!r}")
Issue-Key: s3.put-object-directory-bucket-extra-encryption-context-pair-rejected|_refusal#13|AssertionError|raise AssertionError(f"expected PutObject to be refused, it returned {result!r}")
Issue-Key: s3.directory-bucket-conditional-delete-of-an-absent-key-rejected-while-plain-delete-succeeds|_refusal#8|AssertionError|raise AssertionError(f"the call was expected to be refused but succeeded: {out!r}")
Issue-Key: s3.directory-bucket-delete-object-size-and-mtime-preconditions-rejected|_refusal#25|AssertionError|raise AssertionError(f"expected a refusal, but the call succeeded: {result!r}")
Issue-Key: s3.directory-bucket-size-conditioned-delete-of-an-absent-key-rejected|_refused_with#14|AssertionError|raise AssertionError(f"the size-conditioned delete of an absent key was accepted: {reply!r}")
Issue-Key: s3.s3-directory-delete-object-if-match-size-on-an-absent-key-rejected|_refusal#12|AssertionError|raise AssertionError(f"the call was expected to be refused but returned {out!r}")
Issue-Key: s3.directory-bucket-delete-objects-size-mismatch-entry-rejected|run#12|AssertionError|assert errors == [(guarded, _ENTRY_CODE, _PRECONDITION_MESSAGE)], (
Issue-Key: s3.directory-bucket-delete-objects-size-mismatch-key-rejected-beside-a-deleted-match|run#9|AssertionError|assert errors == [(longer, _BATCH_CODE, _PRECONDITION)], (
Issue-Key: s3.s3-directory-delete-objects-size-mismatch-fails-only-that-key|run#16|AssertionError|assert errors == [(stale, *_ENTRY_PRECONDITION)], (
Issue-Key: s3.directory-bucket-complete-multipart-with-a-part-number-gap-rejected|_refused#12|AssertionError|raise AssertionError(f"expected a refusal, the call succeeded: {result!r}")
Issue-Key: s3.directory-bucket-complete-multipart-with-nonconsecutive-part-numbers-rejected|_refusal#8|AssertionError|raise AssertionError(f"expected a refusal, the call succeeded: {got.get('ETag', got)!r}")
Issue-Key: s3.directory-bucket-complete-multipart-with-a-superseded-part-etag-rejected|run#19|AssertionError|assert got == expected, f"completing with the replaced part-1 ETag answered {got!r}, expected {expected!r}"
Issue-Key: s3.directory-bucket-multipart-crc32-composite-checksum-is-stored-on-the-object|run#19|AssertionError|assert stored == composite, f"GetObjectAttributes reported ChecksumCRC32 {stored!r}, want {composite!r}"
Issue-Key: s3.directory-bucket-abort-multipart-upload-discards-only-that-upload|run#24|AssertionError|assert got == ("NoSuchUpload", _NO_UPLOAD_MSG), f"ListParts on the aborted upload gave {got!r}"
Issue-Key: s3.directory-bucket-list-parts-tracks-overwritten-part-and-pages-by-marker|run#15|AssertionError|assert listing.get("StorageClass") == "EXPRESS_ONEZONE", (
Issue-Key: s3.directory-bucket-list-uploads-unterminated-prefix-rejected|_code_and_message#10|AssertionError|raise AssertionError(f"expected the listing to be refused, but it answered {result!r}")
Issue-Key: s3.list-multipart-uploads-unterminated-prefix-on-directory-bucket-rejected|_refusal#10|AssertionError|raise AssertionError(f"expected a refusal, got uploads {[u['Key'] for u in listed.get('Uploads', [])]!r}")
Issue-Key: s3.directory-bucket-abort-multipart-upload-if-match-initiated-time-mismatch-rejected|run#11|AssertionError|assert got == ("PreconditionFailed", _PRECONDITION), (
Issue-Key: s3.directory-bucket-abort-with-stale-initiated-time-rejected|run#14|AssertionError|assert got == (412, "PreconditionFailed", _PRECONDITION_MSG), (
Issue-Key: s3-control|CreateAccessPoint|404
Issue-Key: s3.directory-bucket-delete-with-an-open-multipart-upload-rejected|_code_and_message#14|AssertionError|raise AssertionError(f"expected a refusal, got a success: {value!r}")
Issue-Key: s3.directory-bucket-delete-with-in-progress-multipart-upload-rejected|_refusal#9|AssertionError|raise AssertionError(f"the call was accepted: {answer.get('ResponseMetadata', {}).get('HTTPStatusCode')!r}")
Issue-Key: s3.upload-part-content-md5-on-directory-bucket-rejected|run#13|AssertionError|raise AssertionError(
Issue-Key: s3.get-object-attributes-directory-bucket-non-null-version-id-rejected|run#7|AssertionError|assert plain == want, f"GetObjectAttributes without a version returned {plain!r}, want {want!r}"
Issue-Key: s3.directory-bucket-inventory-unsupported-optional-field-rejected|_refusal#17|AssertionError|raise AssertionError(f"the request was expected to be refused but succeeded: {got!r}")
Issue-Commit: 5fadb113d3382ef5635d224aef655ee04999ac19

# s3: directory-bucket unsupported-feature refusals, CreateSession encryption overrides, conditional deletes, access points and multipart semantics all diverge

> _Note: this issue was identified against the code base at commit `5fadb113d3382ef5635d224aef655ee04999ac19`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateSession

## Description
Ten net-new root causes in the S3 Express One Zone (directory bucket) data and control plane, beyond the naming causes filed separately.

Cause 1 of 10: refusals for features a directory bucket does not support carry the wrong code/message, and some are accepted.
AWS: PutBucketLogging/PutBucketAcl/PutObjectAcl/PutBucketWebsite/PutBucketRequestPayment/object-lock calls and a directory bucket named as a server-access-log target are each refused with the error S3 documents for directory buckets; a bucket policy that admits only CreateSession is enforced as written.
Emulator: answers its own prose ('This bucket does not support ACL.', 'RequestPaymentConfiguration is not valid, expected CreateBucketConfiguration') and accepts the directory bucket as a logging target (HTTP 200).
Fix: the directory-bucket guard in each of those sub-resource handlers.
Traces: s3.directory-bucket-logging-calls-rejected, s3.directory-bucket-object-lock-rejected, s3.directory-bucket-put-bucket-acl-rejected, s3.directory-bucket-put-object-acl-rejected, s3.directory-bucket-website-configuration-rejected, s3.directory-bucket-acl-and-object-writer-ownership-rejected, s3.get-bucket-request-payment-on-directory-bucket-rejected, s3.server-access-log-target-on-directory-bucket-rejected, s3.directory-bucket-policy-admits-only-create-session-rejected.

Cause 2 of 10: CreateSession accepts encryption overrides it must refuse.
AWS: Smithy: CreateSession takes x-amz-server-side-encryption, x-amz-server-side-encryption-aws-kms-key-id and x-amz-server-side-encryption-context. A session may not override the bucket's default encryption: a KMS override on an SSE-S3 bucket, a different key on an SSE-KMS bucket, or an encryption context other than the bucket's own s3express ARN is refused 400 (InvalidArgument/InvalidRequest).
Emulator: every override is accepted and session credentials are returned, with the override echoed in the response headers.
Why: objects written in the session are reported under an encryption configuration the bucket never had.
Fix: the CreateSession handler's encryption validation.
Traces: s3.create-session-encryption-context-other-than-bucket-arn-rejected, s3.create-session-encryption-override-of-bucket-default-rejected, s3.create-session-encryption-override-rejected, s3.create-session-kms-override-on-sse-s3-directory-bucket-rejected, s3.create-session-other-kms-key-on-sse-kms-directory-bucket-rejected.

Cause 3 of 10: a directory bucket's default KMS key can be switched or doubled.
AWS: a directory bucket's customer-managed key is fixed at creation; PutBucketEncryption naming a second/other key is refused 400 and the first key is kept.
Emulator: the switch is accepted HTTP 200.
Fix: the PutBucketEncryption directory-bucket branch.
Traces: s3.directory-bucket-default-kms-key-switch-to-another-key-rejected, s3.directory-bucket-second-customer-managed-key-rejected, s3.directory-bucket-second-customer-managed-key-rejected-first-key-kept, s3.directory-bucket-sse-kms-key-override-rejected, s3.put-object-directory-bucket-extra-encryption-context-pair-rejected.

Cause 4 of 10: conditional DeleteObject preconditions are ignored.
AWS: DeleteObject on a directory bucket with x-amz-if-match-size / x-amz-if-match-last-modified-time against an absent key, or with a size that does not match, is refused (404/412) and nothing is deleted.
Emulator: answers 204 — the conditional delete behaves as an unconditional one.
Why: a compare-and-delete loop silently deletes the wrong state.
Fix: the DeleteObject handler's directory-bucket precondition evaluation.
Traces: s3.directory-bucket-conditional-delete-of-an-absent-key-rejected-while-plain-delete-succeeds, s3.directory-bucket-delete-object-size-and-mtime-preconditions-rejected, s3.directory-bucket-size-conditioned-delete-of-an-absent-key-rejected, s3.s3-directory-delete-object-if-match-size-on-an-absent-key-rejected.

Cause 5 of 10: per-key DeleteObjects precondition errors use the wrong code.
AWS: the failing entry is reported in Errors with Code '412 Precondition Failed' for that key only, while matching keys are deleted.
Emulator: reports ('PreconditionFailed', 'At least one of the pre-conditions you specified did not hold').
Fix: the per-entry error mapping in the DeleteObjects handler.
Traces: s3.directory-bucket-delete-objects-size-mismatch-entry-rejected, s3.directory-bucket-delete-objects-size-mismatch-key-rejected-beside-a-deleted-match, s3.s3-directory-delete-objects-size-mismatch-fails-only-that-key.

Cause 6 of 10: multipart completion on a directory bucket accepts gaps and non-consecutive part numbers.
AWS: a directory bucket requires consecutive part numbers starting at 1; a gap or a non-consecutive list is refused 400 InvalidPart/InvalidPartOrder and nothing is assembled. A superseded part ETag is refused InvalidPart with S3's message 'One or more of the specified parts could not be found. The part might not have been uploaded, or the specified entity tag might not have matched the part's entity tag.'
Emulator: the gapped and non-consecutive completions succeed (ETag '...-2'), and the superseded-ETag refusal uses the general-purpose wording with a double space ('could not be found.  The part may not have been uploaded, or the specified entity tag may not match ...').
Fix: the CompleteMultipartUpload directory-bucket part-list validation and its message.
Traces: s3.directory-bucket-complete-multipart-with-a-part-number-gap-rejected, s3.directory-bucket-complete-multipart-with-nonconsecutive-part-numbers-rejected, s3.directory-bucket-complete-multipart-with-a-superseded-part-etag-rejected, s3.directory-bucket-multipart-crc32-composite-checksum-is-stored-on-the-object.

Cause 7 of 10: abort/list semantics on directory-bucket uploads diverge.
AWS: aborting one upload leaves the others listable; ListParts on an aborted upload answers NoSuchUpload with S3's message; an unterminated prefix on ListMultipartUploads is refused; ListParts pages by part-number-marker and reflects an overwritten part.
Emulator: the NoSuchUpload answer and the listing behaviour do not match, the unterminated prefix is accepted and returns uploads, and x-amz-if-match-initiated-time is a scaffold (see cause 8).
Fix: the directory-bucket branches of AbortMultipartUpload/ListParts/ListMultipartUploads.
Traces: s3.directory-bucket-abort-multipart-upload-discards-only-that-upload, s3.directory-bucket-list-parts-tracks-overwritten-part-and-pages-by-marker, s3.directory-bucket-list-uploads-unterminated-prefix-rejected, s3.list-multipart-uploads-unterminated-prefix-on-directory-bucket-rejected.

Cause 8 of 10: AbortMultipartUpload with x-amz-if-match-initiated-time is an unimplemented scaffold.
AWS: Smithy: AbortMultipartUpload models IfMatchInitiatedTime (x-amz-if-match-initiated-time, http-date). An initiated time that does not match the upload is refused 412 PreconditionFailed 'At least one of the pre-conditions you specified did not hold'.
Emulator: answers 501 NotImplemented 'operation AbortMultipartUpload with IfMatchInitiatedTime is scaffolded but not implemented in this emulator'.
Fix: the IfMatchInitiatedTime branch of the AbortMultipartUpload handler.
Traces: s3.directory-bucket-abort-multipart-upload-if-match-initiated-time-mismatch-rejected, s3.directory-bucket-abort-with-stale-initiated-time-rejected.

Cause 9 of 10: directory-bucket access points cannot be created, so the delete guards never engage.
AWS: CreateAccessPoint for a directory bucket succeeds and its alias serves object writes; DeleteBucket is refused while an access point is attached.
Emulator: CreateAccessPoint answers HTTP 404 Not Found, so the alias writes and the delete-guard behaviour are unreachable.
Fix: the CreateAccessPoint route for directory buckets (and the DeleteBucket guard that depends on it).
Traces: s3.directory-access-point-alias-writes-land-in-the-bucket-and-survive-its-delete, s3.directory-bucket-delete-rejected-while-access-point-attached, s3.directory-bucket-delete-with-access-point-rejected.

Cause 10 of 10: other directory-bucket surface details.
AWS: DeleteBucket is refused while an upload is in progress; UploadPart on a directory bucket refuses Content-MD5; GetObjectAttributes returns the ETag quoted; an unsupported inventory optional field is refused.
Emulator: the delete-guard refusals differ, Content-MD5 is accepted on UploadPart, GetObjectAttributes returns an unquoted ETag ('917e...' instead of '"917e..."'), and the inventory field is accepted.
Fix: those handlers' directory-bucket branches and the GetObjectAttributes ETag serializer.
Traces: s3.directory-bucket-delete-with-an-open-multipart-upload-rejected, s3.directory-bucket-delete-with-in-progress-multipart-upload-rejected, s3.upload-part-content-md5-on-directory-bucket-rejected, s3.get-object-attributes-directory-bucket-non-null-version-id-rejected, s3.directory-bucket-inventory-unsupported-optional-field-rejected, s3.directory-bucket-delete-objects-size-mismatch-entry-rejected.

## Evidence
CreateSession with an encryption context other than the bucket ARN: returned 200 with Credentials and the context echoed.
CreateSession with a KMS override on an SSE-S3 directory bucket: 200 with 'ServerSideEncryption': 'aws:kms'.
PutBucketAcl on a directory bucket: 'This bucket does not support ACL.' (emulator prose).
PutBucketRequestPayment on a directory bucket: ('InvalidArgument', 'RequestPaymentConfiguration is not valid, expected CreateBucketConfiguration').
Conditional DeleteObject of an absent key: 204.
DeleteObjects per-key precondition: Errors [('batch/guarded.bin', 'PreconditionFailed', 'At least one of the pre-conditions you specified did not hold')], expected one '412 Precondition Failed' entry.
CompleteMultipartUpload with a part-number gap: succeeded, ETag '"acea...-2"'.
AbortMultipartUpload with x-amz-if-match-initiated-time: (501, 'NotImplemented', 'operation AbortMultipartUpload with IfMatchInitiatedTime is scaffolded but not implemented in this emulator').
CreateAccessPoint on a directory bucket: ClientError (404) 'Not Found'.
GetObjectAttributes: {'ETag': '917e865f85920b4400834470ce3f0cca', ...}, want {'ETag': '"917e865f85920b4400834470ce3f0cca"', ...}.

## Steps to Reproduce
1. Create a --x-s3 directory bucket. Call PutBucketAcl, PutBucketLogging, PutBucketWebsite, PutBucketRequestPayment and object-lock calls on it; name it as another bucket's logging target.
2. CreateSession with x-amz-server-side-encryption/aws-kms-key-id/context overriding the bucket default.
3. PutBucketEncryption naming a second customer-managed key.
4. DeleteObject with x-amz-if-match-size on an absent key; DeleteObjects with a wrong size on one key.
5. Start an upload, upload parts 1 and 3, and complete with that list.
6. AbortMultipartUpload with x-amz-if-match-initiated-time one hour early.
7. CreateAccessPoint for the directory bucket.
8. GetObjectAttributes for an object in the directory bucket and inspect the ETag quoting.
