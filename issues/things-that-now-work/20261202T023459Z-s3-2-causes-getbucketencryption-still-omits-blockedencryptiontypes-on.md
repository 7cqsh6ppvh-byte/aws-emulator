Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: s3.sseinv-new-bucket-default-is-sse-s3-with-bucket-key-off-and-sse-c-blocked s3.s3-objver-versioned-hardened-bucket-config-round-trips s3.versioned-sse-s3-bucket-configuration-round-trips s3.sse-c-wrong-customer-key-rejected s3.put-object-encryption-type-mismatch
Issue-Shape-Id: com.amazonaws.s3#AmazonS3
Issue-Key: s3.sseinv-new-bucket-default-is-sse-s3-with-bucket-key-off-and-sse-c-blocked|run#7|AssertionError|assert blocked == ["SSE-C"], f"a new bucket blocks SSE-C by default, got {blocked!r}"
Issue-Key: s3.s3-objver-versioned-hardened-bucket-config-round-trips|run#12|AssertionError|assert rules[0].get("BlockedEncryptionTypes") == {"EncryptionType": ["SSE-C"]}, (
Issue-Key: s3.versioned-sse-s3-bucket-configuration-round-trips|run#7|AssertionError|assert rules == [{
Issue-Key: s3.sse-c-wrong-customer-key-rejected|run#13|AssertionError|assert exc is not None, (
Issue-Key: s3.put-object-encryption-type-mismatch|_client_error#7|AssertionError|raise AssertionError(
Issue-Commit: 814223794590206ce66cb4d1a202b821479f5785

# s3: 2 causes — GetBucketEncryption still omits BlockedEncryptionTypes on every bucket-encryption read, and SSE-C writes the bucket blocks are accepted 200 instead of refused 403 AccessDenied

> _Note: this issue was identified against the code base at commit `814223794590206ce66cb4d1a202b821479f5785`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetBucketEncryption

## Description
2 net-new root causes under `### s3`, grounded in five failing checks the replay report marks neither ALREADY FILED nor OWNED. Both are the two halves of the bucket blocked-encryption-types setting — the read model and its enforcement — and both were previously claimed fixed: 20261114T150051Z-s3-getbucketencryption-omits-blockedencryptiontypes-so-a-general-purpose.md and 20261114T194358Z-s3-getbucketencryption-rule-omits-blockedencryptiontypes-on-the-wire.md (cause 1) and cause 1 of 20261110T210333Z-s3-6-net-new-causes-in-the-sse.md (cause 2) are all in the resolved folder, yet the same divergences are serving now; the behaviour is not a refusal, it is the member being absent and the write being accepted, so these are re-filed with their current replay keys. Close both before submitting.

Cause 1 of 2: the ServerSideEncryptionRule the emulator serialises carries no BlockedEncryptionTypes child, so no general purpose bucket ever reports SSE-C as blocked.
AWS: Smithy (com.amazonaws.s3) ServerSideEncryptionRule has three members — ApplyServerSideEncryptionByDefault (ServerSideEncryptionByDefault), BucketKeyEnabled (boolean) and BlockedEncryptionTypes (structure com.amazonaws.s3#BlockedEncryptionTypes { EncryptionType: EncryptionTypeList, @xmlFlattened }), documented as "a bucket-level setting for Amazon S3 general purpose buckets used to prevent the upload of new objects encrypted with the specified server-side encryption type", used with PutBucketEncryption / GetBucketEncryption / DeleteBucketEncryption and "currently ... only supports blocking or unblocking server-side encryption with customer-provided keys (SSE-C)". Recorded behavior: GetBucketEncryption answers HTTP 200 and the rule carries BlockedEncryptionTypes {EncryptionType: ["SSE-C"]} on every general purpose bucket — one never configured (implicit AES256 / BucketKeyEnabled=false rule), one that PUT a plain AES256 rule, and one that PUT AES256 with BucketKeyEnabled=true. It is derived bucket state, not an echo of the request.
Emulator: the same reads answer 200 with a two-member rule, {'ApplyServerSideEncryptionByDefault': {'SSEAlgorithm': 'AES256'}, 'BucketKeyEnabled': False} — BlockedEncryptionTypes is absent, so a parsing client reads it as None.
Why: a client that reads GetBucketEncryption to confirm its buckets refuse SSE-C uploads (compliance gate, config rule, deploy-time hardening assertion, any exact round-trip comparison of the rule it PUT) cannot distinguish "SSE-C is blocked" from "the setting is unset", and concludes the bucket is unhardened where AWS reports it hardened.
Fix: the s3 bucket default-encryption state plus the GetBucketEncryption ServerSideEncryptionRule serializer — the stored state must carry the bucket's blocked-encryption-type set (SSE-C blocked by default on a general purpose bucket, including one never configured or whose configuration was deleted) and the serializer must emit the BlockedEncryptionTypes wrapper with its flattened EncryptionType element. The CloudFormation-provisioned path is filed separately in this sweep under `### cloudformation__s3`; the open issue 20261111T003921Z-cloudformation-s3-2-net-new-causes-the-legacy.md reports the member being emitted where the template asked for an aws:kms rule, so a fix must reconcile the two paths rather than delete the member.
Traces: s3.sseinv-new-bucket-default-is-sse-s3-with-bucket-key-off-and-sse-c-blocked, s3.s3-objver-versioned-hardened-bucket-config-round-trips, s3.versioned-sse-s3-bucket-configuration-round-trips.

Cause 2 of 2: SSE-C writes the bucket blocks are accepted and stored instead of denied.
AWS: Smithy — PutObject and CreateMultipartUpload bind SSECustomerAlgorithm (x-amz-server-side-encryption-customer-algorithm), SSECustomerKey (x-amz-server-side-encryption-customer-key, sensitive) and SSECustomerKeyMD5. Recorded behavior: on a general purpose bucket whose encryption rule blocks SSE-C (the default for a freshly created bucket, per cause 1) both calls are refused HTTP 403 <Code>AccessDenied</Code>; the message's FIXED text is "User: <caller ARN> is not authorized to perform: s3:PutObject on resource: \"<object ARN>\" because this bucket has blocked upload requests that specify Server Side Encryption with Customer provided keys (SSE-C). Please specify a different server-side encryption type." Its VARIABLE parts are only the caller ARN (the signing principal, as GetCallerIdentity reports it) and the object ARN arn:aws:s3:::<bucket>/<key> taken from the request. A plain PutObject/GetObject on the same bucket succeeds, and after the refusals the bucket lists no object and no multipart upload.
Emulator: both calls answer HTTP 200 — PutObject stores the object, and CreateMultipartUpload echoes SSECustomerAlgorithm: AES256 plus SSECustomerKeyMD5 and mints an UploadId. Hypothesis: with the blocked-encryption-types state gone from the bucket (cause 1) there is nothing for the write path to consult.
Why: a write AWS refuses succeeds, so the bucket-level SSE-C block is invisible; the fallback a caller runs on AccessDenied (re-write under SSE-S3/SSE-KMS) never executes, and data lands under a customer key the service was supposed to reject — on the multipart path an upload id is handed out for an upload AWS never admits.
Fix: the SSE-C admission check in the PutObject and CreateMultipartUpload handlers — consult the bucket's blocked-encryption-type state before the object is stored or the upload is registered, and map the refusal to 403 AccessDenied with the sentence above.
Traces: s3.sse-c-wrong-customer-key-rejected, s3.put-object-encryption-type-mismatch.

## Evidence
Replay output (simparity-behavioral-aws-v1, section ### s3; emulator serving).

Cause 1 — [mismatch] s3.sseinv-new-bucket-default-is-sse-s3-with-bucket-key-off-and-sse-c-blocked:
  AssertionError: a new bucket blocks SSE-C by default, got None
  [mismatch] s3.s3-objver-versioned-hardened-bucket-config-round-trips:
  AssertionError: a new bucket's encryption rule reports SSE-C as blocked by default; got {'ApplyServerSideEncryptionByDefault': {'SSEAlgorithm': 'AES256'}, 'BucketKeyEnabled': False}
  [mismatch] s3.versioned-sse-s3-bucket-configuration-round-trips:
  AssertionError: a plain AES256 rule must read back with no KMS key, BucketKeyEnabled=False and SSE-C blocked; got [{'ApplyServerSideEncryptionByDefault': {'SSEAlgorithm': 'AES256'}, 'BucketKeyEnabled': False}]
  Expected (AWS): HTTP 200 and Rule = {ApplyServerSideEncryptionByDefault:{SSEAlgorithm:AES256}, BucketKeyEnabled:false, BlockedEncryptionTypes:{EncryptionType:["SSE-C"]}} — on the unconfigured bucket and after PutBucketEncryption with AES256 and with AES256+BucketKeyEnabled=true.

Cause 2 — [mismatch] s3.sse-c-wrong-customer-key-rejected:
  AssertionError: PutObject with SSE-C headers succeeded; this account/region is expected to block SSE-C uploads account-wide
  [mismatch] s3.put-object-encryption-type-mismatch:
  AssertionError: real AWS rejects this call, but it SUCCEEDED and returned {... 'HTTPStatusCode': 200, 'x-amz-server-side-encryption-customer-algorithm': 'AES256', 'SSECustomerAlgorithm': 'AES256', 'SSECustomerKeyMD5': '<md5>', 'Key': 'ssec-multipart-object.bin', 'UploadId': '<id>'}
  Expected (AWS): HTTP 403, <Code>AccessDenied</Code>, Message "User: <caller ARN> is not authorized to perform: s3:PutObject on resource: \"arn:aws:s3:::<bucket>/<key>\" because this bucket has blocked upload requests that specify Server Side Encryption with Customer provided keys (SSE-C). Please specify a different server-side encryption type.", and neither an object nor a multipart upload left behind. Request ids, key md5, upload id and bucket names above are per-run values.

## Steps to Reproduce
Cause 1:
1. Build and boot the emulator from this checkout (s3 is bootstrapped and serving).
2. CreateBucket a general purpose bucket (with LocationConstraint when the region is not us-east-1) and call GetBucketEncryption WITHOUT configuring it. Expect Rule = {ApplyServerSideEncryptionByDefault:{SSEAlgorithm:AES256}, BucketKeyEnabled:false, BlockedEncryptionTypes:{EncryptionType:["SSE-C"]}}; observe the first two members only.
3. PutBucketEncryption with a single {ApplyServerSideEncryptionByDefault:{SSEAlgorithm:AES256}} rule, then with BucketKeyEnabled=true, and re-read each time. Expect the same three-member rule; observe the two-member rule.
4. Equivalently: re-replay s3.sseinv-new-bucket-default-is-sse-s3-with-bucket-key-off-and-sse-c-blocked, s3.s3-objver-versioned-hardened-bucket-config-round-trips, s3.versioned-sse-s3-bucket-configuration-round-trips.

Cause 2:
1. CreateBucket a fresh general purpose bucket; confirm a plain PutObject/GetObject round-trip succeeds.
2. PutObject the same key with x-amz-server-side-encryption-customer-algorithm=AES256 and a 32-byte customer key. Expect HTTP 403 AccessDenied with the SSE-C-blocked sentence naming the caller ARN and arn:aws:s3:::<bucket>/<key>; observe HTTP 200 and a stored object.
3. Repeat with CreateMultipartUpload and the same SSE-C headers. Expect the identical 403; observe 200 with an UploadId and the SSE-C headers echoed.
4. ListObjectsV2 and ListMultipartUploads — expect both empty after the refusals.
5. Equivalently: re-replay s3.sse-c-wrong-customer-key-rejected and s3.put-object-encryption-type-mismatch.
