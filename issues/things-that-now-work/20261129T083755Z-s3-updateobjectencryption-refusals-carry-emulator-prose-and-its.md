Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: s3.update-object-encryption-customer-key-source-object-rejected s3.update-object-encryption-on-an-sse-c-object-rejected s3.update-object-encryption-dsse-kms-source-object-rejected s3.update-object-encryption-dual-layer-kms-source-object-rejected s3.update-object-encryption-on-a-dsse-kms-object-rejected s3.update-object-encryption-alias-arn-rejected s3.update-object-encryption-behind-a-delete-marker-rejected s3.update-object-encryption-key-arn-from-another-region-rejected s3.update-object-encryption-key-arn-in-another-partition-rejected s3.update-object-encryption-on-directory-bucket-object-rejected
Issue-Shape-Id: com.amazonaws.s3#AmazonS3
Issue-Key: s3.update-object-encryption-customer-key-source-object-rejected|run#25|AssertionError|assert (code, message) == _UNSUPPORTED_SOURCE, (
Issue-Key: s3.update-object-encryption-on-an-sse-c-object-rejected|run#21|AssertionError|assert got == ("InvalidRequest", _SSEC_MESSAGE), (
Issue-Key: s3.update-object-encryption-dsse-kms-source-object-rejected|run#18|AssertionError|assert refused == (400, "InvalidRequest", _DSSE_SOURCE), (
Issue-Key: s3.update-object-encryption-dual-layer-kms-source-object-rejected|run#24|AssertionError|assert (code, message) == _UNSUPPORTED_SOURCE, (
Issue-Key: s3.update-object-encryption-on-a-dsse-kms-object-rejected|run#23|AssertionError|assert got == ("InvalidRequest", _DSSE_MESSAGE), (
Issue-Key: s3.update-object-encryption-alias-arn-rejected|run#20|AssertionError|assert got == want, f"an alias ARN as KMSKeyArn answered {got!r}, expected {want!r}"
Issue-Key: s3.update-object-encryption-behind-a-delete-marker-rejected|run#19|AssertionError|assert got == _MARKER_REFUSAL, (
Issue-Key: s3.update-object-encryption-key-arn-from-another-region-rejected|run#21|AssertionError|assert got == (400, "KMS.NotFoundException", f"Invalid arn {other}"), (
Issue-Key: s3.update-object-encryption-key-arn-in-another-partition-rejected|_expect_refusal#21|AssertionError|raise AssertionError(f"UpdateObjectEncryption accepted a key ARN in another partition: {reply!r}")
Issue-Key: s3.update-object-encryption-on-directory-bucket-object-rejected|run#26|AssertionError|assert got == expected, (
Issue-Commit: 5fadb113d3382ef5635d224aef655ee04999ac19

# s3: UpdateObjectEncryption refusals carry emulator prose, and its KMS key ARN checks are wrong in both directions

> _Note: this issue was identified against the code base at commit `5fadb113d3382ef5635d224aef655ee04999ac19`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
UpdateObjectEncryption

## Description
Five net-new root causes in UpdateObjectEncryption. Smithy: UpdateObjectEncryption models AccessDenied (403), InvalidRequest (400) and NoSuchKey (404), takes ObjectEncryption as a required payload and is addressed as PUT /{Bucket}/{Key+}?encryption.

Cause 1 of 5: the source-encryption-type refusals are reworded and conflated.
AWS: a source object encrypted with SSE-C is refused 400 InvalidRequest "Source objects with encryption type 'SSE-C' are not supported."; a DSSE-KMS source is refused 400 InvalidRequest "Source objects with encryption type 'DSSE' are not supported." — fixed text, with the encryption type as the variable part.
Emulator: answers one of two invented sentences for both: "The UpdateObjectEncryption operation doesn't supported unencrypted source objects. Only source objects encrypted with SSE-S3 or SSE-KMS are supported." (for SSE-C) and "The UpdateObjectEncryption operation doesn't support source objects with the encryption type DSSE-KMS or SSE-C. Only source objects encrypted with SSE-S3 or SSE-KMS are supported." (for DSSE) — the first even mis-describes an SSE-C object as unencrypted, and contains a grammatical defect ('doesn't supported').
Fix: the source-encryption classification and messages in the UpdateObjectEncryption handler.
Traces: s3.update-object-encryption-customer-key-source-object-rejected, s3.update-object-encryption-on-an-sse-c-object-rejected, s3.update-object-encryption-dsse-kms-source-object-rejected, s3.update-object-encryption-dual-layer-kms-source-object-rejected, s3.update-object-encryption-on-a-dsse-kms-object-rejected.

Cause 2 of 5: an alias ARN is refused with an ARN-parser message.
AWS: an alias ARN in KMSKeyArn is refused 400 InvalidRequest 'Invalid KMS Key ARN format. You must provide the full KMS Key ARN to make an UpdateObjectEncryption request' (fixed text).
Emulator: answers InvalidRequest 'Requests modifying object encryption configuration to SSE-KMS require a valid target kms key arn: Invalid ARN - the ARN does not name the resource this member requires' — the model-validation sentence appended to its own prose.
Fix: the KMSKeyArn validation message.
Traces: s3.update-object-encryption-alias-arn-rejected.

Cause 3 of 5: a key whose current version is a delete marker answers NoSuchKey.
AWS: refused 400 InvalidRequest 'Unencrypted source objects are not supported.' (the delete marker is not an encryptable source).
Emulator: answers ('NoSuchKey', 'The specified key does not exist.').
Fix: the delete-marker branch of the handler.
Traces: s3.update-object-encryption-behind-a-delete-marker-rejected.

Cause 4 of 5: cross-Region and cross-partition key ARNs are mishandled.
AWS: a key ARN naming another Region is refused 400 InvalidRequest naming the Region mismatch; a key ARN in another partition is refused 400 and the object's encryption is unchanged.
Emulator: the other-Region ARN is answered (403, 'AccessDenied', 'The KMS key must be from the same account as the bucket') — wrong status, wrong code and a message about the account rather than the Region — and the other-partition ARN is accepted HTTP 200.
Why: a caller can re-key an object to a key ARN that cannot exist, and a Region mistake is reported as an authorisation failure.
Fix: the KMS key ARN scope validation in the handler.
Traces: s3.update-object-encryption-key-arn-from-another-region-rejected, s3.update-object-encryption-key-arn-in-another-partition-rejected.

Cause 5 of 5: the directory-bucket refusal message is wrong.
AWS: re-keying an S3 Express One Zone object is refused NotImplemented 'This Put Encryption operation is not supported for S3 directory buckets.' (fixed text).
Emulator: answers NotImplemented 'This bucket does not support UpdateObjectEncryption.'
Fix: the directory-bucket guard's message.
Traces: s3.update-object-encryption-on-directory-bucket-object-rejected.

## Evidence
SSE-C source: got ('InvalidRequest', "The UpdateObjectEncryption operation doesn't supported unencrypted source objects. Only source objects encrypted with SSE-S3 or SSE-KMS are supported."), expected ('InvalidRequest', "Source objects with encryption type 'SSE-C' are not supported.").
DSSE-KMS source: got (400, 'InvalidRequest', "The UpdateObjectEncryption operation doesn't support source objects with the encryption type DSSE-KMS or SSE-C. ..."), expected "Source objects with encryption type 'DSSE' are not supported."
Alias ARN: got InvalidRequest 'Requests modifying object encryption configuration to SSE-KMS require a valid target kms key arn: Invalid ARN - the ARN does not name the resource this member requires', expected 'Invalid KMS Key ARN format. You must provide the full KMS Key ARN to make an UpdateObjectEncryption request'.
Delete marker: got ('NoSuchKey', 'The specified key does not exist.'), expected ('InvalidRequest', 'Unencrypted source objects are not supported.').
Other-Region key ARN: got (403, 'AccessDenied', 'The KMS key must be from the same account as the bucket').
Other-partition key ARN: accepted, HTTP 200.
Directory-bucket object: got ('NotImplemented', 'This bucket does not support UpdateObjectEncryption.'), expected ('NotImplemented', 'This Put Encryption operation is not supported for S3 directory buckets.').

## Steps to Reproduce
1. Put an object with SSE-C, then UpdateObjectEncryption on it; repeat with a DSSE-KMS object.
2. UpdateObjectEncryption with KMSKeyArn set to a KMS alias ARN.
3. Delete a key (leaving a delete marker) and UpdateObjectEncryption on that key.
4. UpdateObjectEncryption with a key ARN naming another Region, then one in another partition (arn:aws-cn:...).
5. UpdateObjectEncryption on an object in a --x-s3 directory bucket.
