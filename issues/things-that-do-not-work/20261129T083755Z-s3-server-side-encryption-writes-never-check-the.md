Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: s3.asymmetric-key-bucket-default-put-object-rejected s3.asymmetric-key-bucket-default-copy-object-rejected s3.asymmetric-key-bucket-default-create-multipart-upload-rejected s3.default-encryption-under-rsa-key-refuses-headerless-put-object s3.dsse-kms-bucket-default-under-an-asymmetric-key-put-object-rejected s3.multipart-upload-under-rsa-kms-key-rejected-at-create s3.put-object-sse-kms-under-rsa-key-rejected-symmetric-key-accepted s3.directory-bucket-default-encryption-asymmetric-kms-key-rejected s3.put-object-customer-key-with-server-side-encryption-header-rejected s3.create-multipart-upload-customer-key-with-server-side-encryption-header-rejected s3.copy-object-customer-key-destination-with-server-side-encryption-header-rejected s3.ssec-algorithm-other-than-aes256-rejected-and-object-kept s3.copy-object-ssec-source-with-a-non-aes256-algorithm-rejected s3.sse-c-multipart-upload-completes-without-customer-key-headers s3.sse-c-checksum-multipart-complete-without-customer-key-rejected
Issue-Shape-Id: com.amazonaws.s3#AmazonS3
Issue-Key: s3.asymmetric-key-bucket-default-put-object-rejected|_refusal#14|AssertionError|raise AssertionError(f"the call was expected to be refused but succeeded: {result!r}")
Issue-Key: s3.asymmetric-key-bucket-default-copy-object-rejected|_code_and_message#14|AssertionError|raise AssertionError(f"the call was accepted although a refusal was expected: {outcome!r}")
Issue-Key: s3.asymmetric-key-bucket-default-create-multipart-upload-rejected|_error_of#12|AssertionError|raise AssertionError(f"expected a refusal, got a success: {answer!r}")
Issue-Key: s3.default-encryption-under-rsa-key-refuses-headerless-put-object|_refusal#17|AssertionError|raise AssertionError(f"the call was expected to be refused but returned {got!r}")
Issue-Key: s3.dsse-kms-bucket-default-under-an-asymmetric-key-put-object-rejected|_failure#15|AssertionError|raise AssertionError(f"the request should have been refused; it returned {value!r}")
Issue-Key: s3.multipart-upload-under-rsa-kms-key-rejected-at-create|_refusal#12|AssertionError|raise AssertionError(f"the call was expected to be refused but returned {got!r}")
Issue-Key: s3.put-object-sse-kms-under-rsa-key-rejected-symmetric-key-accepted|_refusal#12|AssertionError|raise AssertionError(f"the call was expected to be refused but returned {got!r}")
Issue-Key: s3.directory-bucket-default-encryption-asymmetric-kms-key-rejected|_refusal#11|AssertionError|raise AssertionError("the asymmetric key was accepted as the bucket's default key")
Issue-Key: s3.put-object-customer-key-with-server-side-encryption-header-rejected|run#22|AssertionError|assert (code, message) == _CONFLICT, (
Issue-Key: s3.create-multipart-upload-customer-key-with-server-side-encryption-header-rejected|run#26|AssertionError|assert (code, message) == _CONFLICT, (
Issue-Key: s3|CopyObject|NotImplemented
Issue-Key: s3.ssec-algorithm-other-than-aes256-rejected-and-object-kept|run#13|AssertionError|assert got == _UNSUPPORTED, f"a put naming AES128 answered {got!r}, expected {_UNSUPPORTED!r}"
Issue-Key: s3.copy-object-ssec-source-with-a-non-aes256-algorithm-rejected|run#15|AssertionError|assert got == ("InvalidEncryptionAlgorithmError",
Issue-Key: s3|CompleteMultipartUpload|InvalidRequest
Issue-Key: s3.sse-c-checksum-multipart-complete-without-customer-key-rejected|run#23|AssertionError|assert keyless == ("InvalidRequest", 400, (
Issue-Commit: 5fadb113d3382ef5635d224aef655ee04999ac19

# s3: server-side-encryption writes never check the KMS key's usability, and SSE-C refusals carry the wrong code/message

> _Note: this issue was identified against the code base at commit `5fadb113d3382ef5635d224aef655ee04999ac19`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutObject

## Description
Five net-new root causes in the S3 emulator's server-side-encryption validation. An open issue (20261127T103003Z-kms-s3-sse-kms-writes-never-consult-the.md) covers the kms__s3 scenario group; it does not carry these s3 checks.

Cause 1 of 5: SSE-KMS writes accept a key that cannot encrypt (asymmetric/RSA/HMAC).
AWS: a PutObject/CopyObject/CreateMultipartUpload that resolves to a KMS key whose KeyUsage is not ENCRYPT_DECRYPT or whose spec is asymmetric is refused HTTP 400 InvalidArgument (KMS.InvalidKeyUsageException surfaces as a 400 refusal naming the key); the object is not stored. This holds whether the key comes from the header or from the bucket's default encryption rule.
Emulator: every such write succeeds HTTP 200 and answers x-amz-server-side-encryption: aws:kms with the asymmetric key's ARN echoed in x-amz-server-side-encryption-aws-kms-key-id.
Why: a client that uses an unusable key never learns it; objects appear encrypted under a key that could not have wrapped them, so a later read under real AWS semantics is impossible.
Fix: the PutObject / CopyObject / CreateMultipartUpload handlers' SSE resolution (the KMS key lookup that must reject a non-symmetric, non-encrypt key).
Traces: s3.asymmetric-key-bucket-default-put-object-rejected, s3.asymmetric-key-bucket-default-copy-object-rejected, s3.asymmetric-key-bucket-default-create-multipart-upload-rejected, s3.default-encryption-under-rsa-key-refuses-headerless-put-object, s3.dsse-kms-bucket-default-under-an-asymmetric-key-put-object-rejected, s3.multipart-upload-under-rsa-kms-key-rejected-at-create, s3.put-object-sse-kms-under-rsa-key-rejected-symmetric-key-accepted.

Cause 2 of 5: a directory bucket accepts an asymmetric key as its default encryption key.
AWS: PutBucketEncryption on an S3 Express One Zone bucket with an asymmetric KMS key is refused 400 InvalidArgument; the bucket keeps its previous rule.
Emulator: the asymmetric key is stored as the bucket's default key.
Fix: the PutBucketEncryption handler's directory-bucket validation.
Traces: s3.directory-bucket-default-encryption-asymmetric-kms-key-rejected.

Cause 3 of 5: SSE-C combined with x-amz-server-side-encryption is refused with the wrong message, and CopyObject refuses it as an unimplemented scaffold.
AWS: a request that carries both x-amz-server-side-encryption-customer-algorithm and x-amz-server-side-encryption is refused HTTP 400 InvalidArgument with 'Server Side Encryption with Customer provided key is incompatible with the encryption method specified' (fixed text).
Emulator: PutObject and CreateMultipartUpload answer InvalidArgument with 'Requests specifying Server Side Encryption with Customer provided keys must not specify the x-amz-server-side-encryption header.'; CopyObject answers 501 NotImplemented 'operation CopyObject with x-amz-server-side-encryption-customer-algorithm is scaffolded but not implemented in this emulator'.
Why: the 501 means no SSE-C copy is possible at all, and the reworded 400 is not the refusal clients match on.
Fix: the SSE header-combination validation shared by PutObject/CreateMultipartUpload, and the SSE-C branch of the CopyObject handler.
Traces: s3.put-object-customer-key-with-server-side-encryption-header-rejected, s3.create-multipart-upload-customer-key-with-server-side-encryption-header-rejected, s3.copy-object-customer-key-destination-with-server-side-encryption-header-rejected.

Cause 4 of 5: an SSE-C algorithm other than AES256 is refused with the wrong code.
AWS: x-amz-server-side-encryption-customer-algorithm other than AES256 is refused HTTP 400 InvalidEncryptionAlgorithmError with 'The Encryption request you specified is not valid. Supported value: AES256.' (fixed text); the stored object is untouched. The same holds for the copy-source algorithm header.
Emulator: answers InvalidArgument with 'Requests specifying Server Side Encryption with Customer provided keys must provide a valid encryption algorithm.'
Fix: the SSE-C algorithm validation in the object write and copy paths.
Traces: s3.ssec-algorithm-other-than-aes256-rejected-and-object-kept, s3.copy-object-ssec-source-with-a-non-aes256-algorithm-rejected.

Cause 5 of 5: CompleteMultipartUpload of an SSE-C upload is refused when the customer key headers are omitted.
AWS: the SSE-C key headers are not required on CompleteMultipartUpload (the model carries them as optional); the completion succeeds and assembles the object.
Emulator: answers HTTP 400 InvalidRequest 'The object was stored using a form of Server Side Encryption. The correct parameters must be provided to retrieve the object.', so an SSE-C multipart upload can never be completed by a standard SDK call.
Why: every SSE-C multipart upload is unfinishable; the parts are stranded.
Fix: the CompleteMultipartUpload handler's SSE-C precondition.
Traces: s3.sse-c-multipart-upload-completes-without-customer-key-headers, s3.sse-c-checksum-multipart-complete-without-customer-key-rejected.

## Evidence
PutObject into a bucket whose default rule names an RSA KMS key: expected a 400 refusal; got HTTP 200 with 'ServerSideEncryption': 'aws:kms', 'SSEKMSKeyId': 'arn:aws:kms:<region>:<account>:key/<id>'.
CreateMultipartUpload under an RSA key: got HTTP 200 with an UploadId.
PutObject with SSE-C + x-amz-server-side-encryption: got ('InvalidArgument', 'Requests specifying Server Side Encryption with Customer provided keys must not specify the x-amz-server-side-encryption header.'), expected ('InvalidArgument', 'Server Side Encryption with Customer provided key is incompatible with the encryption method specified').
CopyObject with the SSE-C destination headers: got (NotImplemented) 'operation CopyObject with x-amz-server-side-encryption-customer-algorithm is scaffolded but not implemented in this emulator'.
SSE-C PutObject naming AES128: got ('InvalidArgument', 'Requests specifying Server Side Encryption with Customer provided keys must provide a valid encryption algorithm.'), expected ('InvalidEncryptionAlgorithmError', 'The Encryption request you specified is not valid. Supported value: AES256.').
CompleteMultipartUpload without the SSE-C headers: got InvalidRequest 'The object was stored using a form of Server Side Encryption. The correct parameters must be provided to retrieve the object.', expected a successful completion.

## Steps to Reproduce
1. Create an asymmetric (RSA) KMS key and a bucket whose default encryption rule names it; PutObject with no SSE headers — the emulator stores the object.
2. Repeat with CopyObject and CreateMultipartUpload.
3. PutBucketEncryption on a --x-s3 directory bucket naming the asymmetric key.
4. PutObject with both x-amz-server-side-encryption-customer-algorithm: AES256 and x-amz-server-side-encryption: AES256 and read code/message; repeat with CopyObject.
5. PutObject with x-amz-server-side-encryption-customer-algorithm: AES128.
6. Start an SSE-C multipart upload, upload a part, then call CompleteMultipartUpload without the customer-key headers.
