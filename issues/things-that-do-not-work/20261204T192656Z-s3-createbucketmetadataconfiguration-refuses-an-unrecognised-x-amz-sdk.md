Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: s3.metadata-configuration-unlisted-checksum-algorithm-hint-ignored
Issue-Shape-Id: com.amazonaws.s3#AmazonS3
Issue-Key: s3|CreateBucketMetadataConfiguration|InvalidRequest
Issue-Commit: 5b5d9b3722781eb3828f6a902fdf82afe2185b8e

# s3 CreateBucketMetadataConfiguration refuses an unrecognised x-amz-sdk-checksum-algorithm hint with InvalidRequest instead of verifying the checksum that was sent

> _Note: this issue was identified against the code base at commit `5b5d9b3722781eb3828f6a902fdf82afe2185b8e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateBucketMetadataConfiguration

## Description
One net-new root cause in the S3 request-checksum path, reached through CreateBucketMetadataConfiguration.

Cause 1 of 1: the x-amz-sdk-checksum-algorithm hint is validated as if it were a server-side parameter, so a request AWS accepts is refused.

AWS: Smithy: CreateBucketMetadataConfiguration (POST /{Bucket}?metadataConfiguration) binds input member ChecksumAlgorithm to httpHeader "x-amz-sdk-checksum-algorithm", target enum com.amazonaws.s3#ChecksumAlgorithm [CRC32, CRC32C, SHA1, SHA256, CRC64NVME, SHA512, MD5, XXHASH64, XXHASH3, XXHASH128], and the operation carries httpChecksum {requestAlgorithmMember: ChecksumAlgorithm, requestChecksumRequired: true}. That header is the SDK's request-algorithm hint: it is the member the SDK reads to decide which x-amz-checksum-<alg> header to compute, and the enum is a client-side constraint the SDK enforces before sending. On the wire S3 verifies the checksum header that is actually present, not the hint. So a request whose hint names an algorithm outside that list (here the literal "SHA3", written onto the request after signing) but which carries a correct x-amz-checksum-crc32 over the body is accepted (HTTP 200) and the journal table is created and settles ACTIVE; the same request whose x-amz-checksum-crc32 does NOT match the body is refused HTTP 400 BadDigest with the message "The CRC32 you specified did not match the calculated checksum." — fixed text, with the algorithm name taken from the checksum header the request actually sent. Reference: https://docs.aws.amazon.com/AmazonS3/latest/userguide/checking-object-integrity-upload.html

Emulator: the request is refused HTTP 400 InvalidRequest with the message "Checksum algorithm provided is unsupported. Please try again with any of the valid types: [CRC32, CRC32C, CRC64NVME, MD5, SHA1, SHA256, SHA512, XXHASH128, XXHASH3, XXHASH64]". The recorded failure is raised from the call whose x-amz-checksum-crc32 DOES match the body — the call AWS answers 200 for — so the hint header is being resolved against an enum and the mismatch turned into a refusal, instead of the hint merely selecting which checksum header to verify. The whole sentence, and the bracketed value list it ends with, are emulator-authored prose: AWS words no such message for this operation, and the ordering of that list does not match the modeled enum either.

Why: a client whose SDK, proxy or signing layer puts any hint the emulator's list does not contain into x-amz-sdk-checksum-algorithm cannot create a bucket metadata configuration at all, even though the integrity checksum it supplied is correct — the operation is unavailable rather than degraded. The refusal is also unrecognisable: callers and retry logic keyed on S3's two real outcomes for this request (200, or 400 BadDigest "The CRC32 you specified did not match the calculated checksum.") never match InvalidRequest with an invented sentence, so the error is surfaced as an unknown client fault.

Fix: the shared request-checksum verification used by the S3 write handlers, as entered from the CreateBucketMetadataConfiguration handler — the x-amz-sdk-checksum-algorithm value must only select which x-amz-checksum-<alg> header to recompute over the body, and a value it does not recognise must not itself produce a refusal; the only refusal this path may raise is the checksum-mismatch one, with S3's BadDigest code and message.

Note on an adjacent open issue: 20261129T083755Z-s3-tagging-bucket-abac-notification-overlap-metadata-configuration.md lists this check under its Cause 5, but it is bound there to the earlier BadDigest assertion (the mismatched-CRC32 leg), which now passes; the surviving divergence is the InvalidRequest refusal of the leg AWS accepts, which that issue does not describe and the suite no longer attributes to it.

## Evidence
Check s3.metadata-configuration-unlisted-checksum-algorithm-hint-ignored, verdict [error].

Request: POST /{bucket}?metadataConfiguration with MetadataConfiguration {"JournalTableConfiguration": {"RecordExpiration": {"Expiration": "DISABLED"}}}, header x-amz-sdk-checksum-algorithm rewritten to "SHA3" after signing, and x-amz-checksum-crc32 set to the base64 CRC32 of the body actually sent (the check asserts crc == body_crc for this leg).

Expected (AWS): HTTP 200; GetBucketMetadataConfiguration then reports JournalTableConfigurationResult with TableStatus ACTIVE, TableName "journal" and RecordExpiration {"Expiration": "DISABLED"}.

Actual (emulator): botocore.errorfactory.InvalidRequest — An error occurred (InvalidRequest) when calling the CreateBucketMetadataConfiguration operation: Checksum algorithm provided is unsupported. Please try again with any of the valid types: [CRC32, CRC32C, CRC64NVME, MD5, SHA1, SHA256, SHA512, XXHASH128, XXHASH3, XXHASH64]

Message anatomy: the emulator's whole sentence is fixed emulator-authored text plus a fixed value list; AWS's message for the only refusal this request can draw is the fixed text "The CRC32 you specified did not match the calculated checksum." whose only variable part is the algorithm name taken from the x-amz-checksum-<alg> header in the request. No part of the emulator's sentence is an AWS requirement.

Status/code divergence: 400 InvalidRequest where AWS answers 200 (correct checksum) or 400 BadDigest (incorrect checksum).

## Steps to Reproduce
1. Create a bucket.
2. Build a CreateBucketMetadataConfiguration request for that bucket with MetadataConfiguration {"JournalTableConfiguration": {"RecordExpiration": {"Expiration": "DISABLED"}}} and ChecksumAlgorithm="CRC32", so the SDK computes and sends x-amz-checksum-crc32 over the body.
3. With a before-sign hook, replace the x-amz-sdk-checksum-algorithm header value with a name outside the modeled enum (e.g. "SHA3"), leaving the correct x-amz-checksum-crc32 in place, and send the request.
4. Observe the emulator answer 400 InvalidRequest "Checksum algorithm provided is unsupported. Please try again with any of the valid types: [...]" where AWS answers 200.
5. Repeat step 3 but also replace x-amz-checksum-crc32 with a value that is not the CRC32 of the body: AWS answers 400 BadDigest "The CRC32 you specified did not match the calculated checksum." — that is the only refusal this request may draw.
6. After the accepted request, call GetBucketMetadataConfiguration and confirm the journal table settles ACTIVE with TableName "journal" and RecordExpiration {"Expiration": "DISABLED"}.
