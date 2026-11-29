Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: s3.copy-object-refuses-a-source-one-byte-over-5-gib-and-copies-one-at-5-gib s3.upload-part-copy-refuses-a-part-one-byte-over-5-gib-and-takes-one-at-5-gib s3.create-bucket-directory-name-zone-unlike-its-location-rejected s3.dsse-kms-key-id-without-encryption-header-rejected s3.inactive-access-key-is-refused s3.put-bucket-logging-access-point-alias-target-rejected s3.s3-csv-presigned-sigv2-url-for-an-sse-kms-object-rejected-invalid-argument s3.s3x-s3express-session-and-listing-expired-token-denied
Issue-Shape-Id: com.amazonaws.s3#AmazonS3
Issue-Key: s3.copy-object-refuses-a-source-one-byte-over-5-gib-and-copies-one-at-5-gib|_assemble#10|Timeout|with ThreadPoolExecutor(max_workers=4) as pool:
Issue-Key: s3.upload-part-copy-refuses-a-part-one-byte-over-5-gib-and-takes-one-at-5-gib|_quadruple#10|Timeout|with ThreadPoolExecutor(max_workers=4) as pool:
Issue-Key: s3.create-bucket-directory-name-zone-unlike-its-location-rejected|run#10|AssertionError|assert got == ("InvalidRequest", "Invalid Name value for Location configuration."), (
Issue-Key: s3.dsse-kms-key-id-without-encryption-header-rejected|run#8|AssertionError|assert refused == _NEEDS_HEADER, (
Issue-Key: s3.inactive-access-key-is-refused|_poll_refused#18|TimeoutError|raise TimeoutError(f"{reason}: the run budget ended first; not graded")
Issue-Key: s3.put-bucket-logging-access-point-alias-target-rejected|run#7|EgressRefused|created = s3c.create_access_point(AccountId=ctx.account, Name=ap_name, Bucket=target)
Issue-Key: s3.s3-csv-presigned-sigv2-url-for-an-sse-kms-object-rejected-invalid-argument|run#16|AssertionError|assert got == (400, "InvalidArgument", "Authorization"), (
Issue-Key: s3.s3x-s3express-session-and-listing-expired-token-denied|run#24|AssertionError|assert st["pinned"] == len(st["ops"]), (
Issue-Commit: 67a5a87400251f595d39acd4e3ca819cc8784d67

# s3: 7 net-new causes — CopyObject/UploadPartCopy at the 5 GiB boundary never answer, directory-bucket zone-mismatch and SSE-KMS-key-id refusals are re-worded, an Inactive access key is never refused, a SigV2 URL reads an SSE-KMS object, PutBucketLogging announces an unserved access-point-alias host, and S3 Express session calls draw SDK retries

> _Note: this issue was identified against the code base at commit `67a5a87400251f595d39acd4e3ca819cc8784d67`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CopyObject

## Description
Seven independent root causes, each with its own failing check ids. All are in the s3 service.

Cause 1 of 7: a CopyObject / UploadPartCopy whose source is at the 5 GiB single-request limit never produces a response — both checks in the copy-limits group consume their entire 60 s budget with no answer.
  AWS: Smithy: CopyObject (PUT /{Bucket}/{Key+}?x-id=CopyObject) takes `CopySource` (required, pattern ^\/?.+\/.+$) and UploadPartCopy (PUT /{Bucket}/{Key+}?x-id=UploadPartCopy) takes `CopySource` plus `CopySourceRange`. AWS documents 5 GiB as the largest source a single CopyObject copies and the largest part UploadPartCopy accepts (https://docs.aws.amazon.com/AmazonS3/latest/userguide/copy-object.html): a source over that limit is refused 400 InvalidRequest with the fixed sentence "The specified copy source is larger than the maximum allowable size for a copy source: 5368709120" (the limit in the message is the fixed 5368709120 bytes), while a source exactly at 5 GiB copies and answers 200 with a CopyObjectResult. For UploadPartCopy, a CopySourceRange one byte over the limit is likewise refused and a range of exactly 5 GiB is accepted.
  Emulator: neither call is answered at all. Both checks end with "Check timed out after 60.0s" — the emulator produces no refusal, no 200, and no object; the boundary is never reached because the emulator never completes the large-source assembly or the copy itself.
  Why: a client doing a server-side copy of a large object — the standard way to move or re-encrypt data without downloading it — hangs instead of either copying or being told the source is too large, and a multipart copy pipeline never makes progress.
  Fix: the CopyObject and UploadPartCopy handlers and the object-state path they read the source through, including the size-limit validation for the source/range.
  Traces: s3.copy-object-refuses-a-source-one-byte-over-5-gib-and-copies-one-at-5-gib, s3.upload-part-copy-refuses-a-part-one-byte-over-5-gib-and-takes-one-at-5-gib.

Cause 2 of 7: CreateBucket for a directory bucket whose NAME encodes one Availability Zone ID while its CreateBucketConfiguration names another is refused with the generic bucket-name error instead of the location-configuration error.
  AWS: Smithy: CreateBucket (PUT /{Bucket}) with `CreateBucketConfiguration` as the XML payload; the modelled errors are only BucketAlreadyExists/BucketAlreadyOwnedByYou, so the refusal is recorded behavior. The recording shows AWS answering 400 with error code `InvalidRequest` and the fixed message "Invalid Name value for Location configuration." when the zone ID embedded in an S3 Express directory-bucket name (`<base>--<zone-id>--x-s3`) disagrees with the `Location.Name` in the request. The message is entirely fixed text; the zone IDs come from the request.
  Emulator: answers `InvalidBucketName` with "The specified bucket is not valid." — the code and the whole sentence differ, so the refusal reads as a malformed name rather than a name/location disagreement.
  Why: a client cannot tell a syntactically bad bucket name from a correctly formed name placed in the wrong zone, and retry logic keyed on InvalidRequest vs InvalidBucketName takes the wrong branch.
  Fix: the CreateBucket handler's directory-bucket validation, which must compare the name's zone ID against the Location configuration and raise the location-configuration refusal.
  Traces: s3.create-bucket-directory-name-zone-unlike-its-location-rejected.

Cause 3 of 7: PutObject carrying an SSE-KMS key id with NO server-side-encryption header is refused with an emulator-authored sentence instead of AWS's "requires HTTP header" sentence.
  AWS: Smithy: PutObject input members `SSEKMSKeyId` (header x-amz-server-side-encryption-aws-kms-key-id) and `ServerSideEncryption` (header x-amz-server-side-encryption, enum including aws:kms and aws:kms:dsse). When the key id is sent with no encryption header, AWS answers 400 `InvalidArgument` with the fixed message "Server Side Encryption with AWS KMS managed key requires HTTP header x-amz-server-side-encryption : aws:kms" — fixed text throughout; nothing in it comes from the request.
  Emulator: answers the right code but the message "x-amz-server-side-encryption-aws-kms-key-id is only valid with a server-side encryption algorithm of aws:kms or aws:kms:dsse", which is AWS's wording for a DIFFERENT refusal class (a key id paired with a non-KMS algorithm), not for a missing header.
  Why: a client that keys on the message — or a user reading it — is told to change the algorithm it never sent, instead of to add the x-amz-server-side-encryption header.
  Fix: the PutObject handler's server-side-encryption header validation and the message it emits for a key id with no encryption header.
  Traces: s3.dsse-kms-key-id-without-encryption-header-rejected.

Cause 4 of 7: an IAM access key whose Status is Inactive is never refused by S3 — the check's propagation poll for the refusal never sees one before the run budget ends.
  AWS: recorded behavior only for the propagation timing; the requirement is that once UpdateAccessKey sets Status=Inactive, SigV4-signed S3 requests made with that key id are refused 403 `InvalidAccessKeyId` with the fixed message "The AWS Access Key Id you provided does not exist in our records." — the key id itself never appears in the sentence. The check polls for up to 240 s to absorb IAM propagation, so a single slow read is tolerated; a key that is never refused is not.
  Emulator: no refusal is ever observed. The check ends with TimeoutError "an Inactive access key's GetObject: the run budget ended first; not graded" — the poll for the refusal ran out of budget without the emulator ever rejecting the deactivated key's GetObject.
  Why: deactivating an access key is the primary way to cut off a leaked credential; against the emulator the key keeps reading objects, so a security control a client relies on is silently absent.
  Fix: the S3 SigV4 request-authentication path, which must resolve the access key id against IAM state and refuse a key whose Status is Inactive (and the IAM UpdateAccessKey state it reads).
  Traces: s3.inactive-access-key-is-refused.

Cause 5 of 7: PutBucketLogging with an access-point alias as TargetBucket makes the run reach an address the emulator does not serve — the emulator announces the account-id-prefixed s3control host rather than the endpoint it is reached on.
  AWS: recorded behavior only. S3 Control's account-scoped endpoint is `<account-id>.s3-control.<region>.amazonaws.com`, and a bucket-logging target named by an access-point alias must be refused by S3 rather than resolved to a host of the emulator's own invention; the recorded run reaches only the service endpoint under test.
  Emulator: the run is refused at egress with "CapabilityNotOffered: the target serves no address for 000000000000.127.0.0.1" / "egress refused: '000000000000.127.0.0.1' is not the endpoint under test (127.0.0.1); an emulator run may reach only the emulator". The emulator announced an address other than the one it is reached on, by prefixing the bare account id onto the endpoint host instead of serving the account-prefixed virtual host itself.
  Why: any client using the account-id-prefixed S3 Control host — which is the only form the SDK builds for s3control calls — cannot reach the emulator at all, so the access-point-alias logging refusal can never be observed.
  Fix: the endpoint/host resolution for the account-id-prefixed s3control virtual host (it must be served on the endpoint under test), and the PutBucketLogging TargetBucket validation that rejects an access-point alias.
  Traces: s3.put-bucket-logging-access-point-alias-target-rejected. The open issue 20261116T230421Z-s3-the-account-id-prefixed-s3control-host-is.md describes the same host-prefix family for other checks; the replay report does not mark this check as owned by it.

Cause 6 of 7: a SigV2 presigned GET of an SSE-KMS-encrypted object is served the object instead of being refused.
  AWS: recorded behavior only (presigning is a client-side construction, not a modelled member). AWS refuses any request touching an SSE-KMS object unless it is SigV4-signed: the response is HTTP 400 with `<Code>InvalidArgument</Code>` and `<ArgumentName>Authorization</ArgumentName>` in the error body. `InvalidArgument` and the argument name `Authorization` are fixed; the bucket and key come from the URL. The same SigV2 URL form must still read an SSE-S3 object with 200 — that control pins the refusal to the encryption, not to the signature version.
  Emulator: the SigV2 URL for the SSE-KMS object is answered HTTP 200 with the object's bytes and no error body at all (the check recorded (200, None, None) plus the CSV content).
  Why: a client relying on SSE-KMS to force SigV4-only access gets its KMS-protected object served to a legacy-signed URL, so an access path AWS closes is open.
  Fix: the GetObject request-authentication path, which must refuse a non-SigV4-signed request for an object encrypted with aws:kms (or aws:kms:dsse) with the InvalidArgument/Authorization refusal.
  Traces: s3.s3-csv-presigned-sigv2-url-for-an-sse-kms-object-rejected-invalid-argument.

Cause 7 of 7: calls signed with an S3 Express session token draw SDK retries — two of the run's requests were signed more than once, which only happens when the emulator answers with a retryable response.
  AWS: Smithy: CreateSession (GET /{Bucket}?session) vends `Credentials`; the session-signed GetObject/PutObject calls are answered either 200 or, once the token's Expiration passes, 403 AccessDenied "Access Denied" — none of which the SDK retries. Over this check's lifetime (32 GetObject plus 1 PutObject) AWS therefore signs exactly once per call.
  Emulator: the check's instrumentation counted 35 signing events for 33 API calls, i.e. two requests were re-signed and resent. botocore only re-signs on a retryable outcome (an HTTP 5xx, a throttling code, or a dropped connection), so the emulator answered two of these session-signed object calls with a retryable failure rather than the 200/403 AWS gives. The graded expiry behaviour itself was correct; it is the spurious retryable answers that diverge.
  Why: a client sees intermittent 5xx/connection failures on directory-bucket object calls, which inflates latency, breaks at-most-once write assumptions for PutObject, and makes an idempotency-sensitive pipeline retry writes AWS would have accepted on the first attempt.
  Fix: the directory-bucket GetObject/PutObject handlers and the S3 Express session-credential verification path they go through, which must answer deterministically (200 or 403) and never with a retryable error.
  Traces: s3.s3x-s3express-session-and-listing-expired-token-denied.

## Evidence
Cause 1 — s3.copy-object-refuses-a-source-one-byte-over-5-gib-and-copies-one-at-5-gib [mismatch]
  Expected: a CopySource one byte over 5 GiB is refused 400 InvalidRequest ("The specified copy source is larger than the maximum allowable size for a copy source: 5368709120") and a source of exactly 5 GiB copies with 200.
  Actual: Error: Check timed out after 60.0s — no response at all.
s3.upload-part-copy-refuses-a-part-one-byte-over-5-gib-and-takes-one-at-5-gib [mismatch]
  Expected: a CopySourceRange one byte over 5 GiB is refused and a range of exactly 5 GiB is accepted as a part.
  Actual: Error: Check timed out after 60.0s.

Cause 2 — s3.create-bucket-directory-name-zone-unlike-its-location-rejected [mismatch]
  Expected: ('InvalidRequest', 'Invalid Name value for Location configuration.')
  Actual: ('InvalidBucketName', 'The specified bucket is not valid.') — AssertionError: "a name carrying zone 'usw2-az3' created in zone 'usw2-az1' was answered ('InvalidBucketName', 'The specified bucket is not valid.')". The zone ids are per-run request values; the graded parts are the code and the fixed sentence.

Cause 3 — s3.dsse-kms-key-id-without-encryption-header-rejected [mismatch]
  Expected: ('InvalidArgument', 'Server Side Encryption with AWS KMS managed key requires HTTP header x-amz-server-side-encryption : aws:kms')
  Actual: ('InvalidArgument', 'x-amz-server-side-encryption-aws-kms-key-id is only valid with a server-side encryption algorithm of aws:kms or aws:kms:dsse')

Cause 4 — s3.inactive-access-key-is-refused [error]
  Expected: after UpdateAccessKey Status=Inactive, GetObject with that key id is refused 403 InvalidAccessKeyId "The AWS Access Key Id you provided does not exist in our records."
  Actual: TimeoutError: "an Inactive access key's GetObject: the run budget ended first; not graded" — the poll (bounded at 240 s and by the run budget) never observed any refusal.

Cause 5 — s3.put-bucket-logging-access-point-alias-target-rejected [mismatch]
  Expected: the run reaches only the endpoint under test, and S3 refuses an access-point alias as a logging TargetBucket.
  Actual: CapabilityNotOffered: the target serves no address for 000000000000.127.0.0.1 — simparity.egress.EgressRefused: "'000000000000.127.0.0.1' is not the endpoint under test (127.0.0.1) ... the emulator announces an address other than the endpoint it is reached on". The literal host/account digits are per-run values; the defect is the account-id-prefixed host being unserved.

Cause 6 — s3.s3-csv-presigned-sigv2-url-for-an-sse-kms-object-rejected-invalid-argument [mismatch]
  Expected: (400, 'InvalidArgument', ArgumentName 'Authorization')
  Actual: (200, None, None) with the object body served — AssertionError: "a SigV2 URL for an SSE-KMS object must be 400 InvalidArgument on Authorization; got (200, None, None)". The positive control (the same SigV2 URL form reading an SSE-S3 object with 200) passed, so the divergence is pinned to the SSE-KMS object.

Cause 7 — s3.s3x-s3express-session-and-listing-expired-token-denied [mismatch]
  Expected: one signing per API call (every call signed with the pinned session), i.e. pinned == len(ops).
  Actual: AssertionError: "expired: not every call was signed with the pinned session: pinned=35 ops=[32 GetObject, 1 PutObject]" — 35 signings for 33 calls, i.e. two attempts were retried by the SDK after a retryable answer from the emulator. The counts are per-run; the requirement is one signing per call because no answer is retryable.

## Steps to Reproduce
Cause 1: create a bucket, assemble a 5 GiB object (multipart), then (a) CopyObject with that object as CopySource and with a source one byte larger, and (b) CreateMultipartUpload + UploadPartCopy with CopySourceRange of exactly 5 GiB and of 5 GiB + 1. The emulator answers neither call within 60 s.
Cause 2: in us-west-2, CreateBucket with the directory-bucket name `<base>--usw2-az3--x-s3` while CreateBucketConfiguration names Location.Name 'usw2-az1' (AvailabilityZone type). The emulator answers InvalidBucketName/"The specified bucket is not valid." instead of InvalidRequest/"Invalid Name value for Location configuration.".
Cause 3: PutObject with header x-amz-server-side-encryption-aws-kms-key-id set to a KMS key id and NO x-amz-server-side-encryption header. Compare the error message with AWS's "Server Side Encryption with AWS KMS managed key requires HTTP header x-amz-server-side-encryption : aws:kms".
Cause 4: create an IAM user with an access key, grant it s3:GetObject on a seeded object, confirm GetObject succeeds with that key, then UpdateAccessKey Status=Inactive and poll GetObject with the same key: the emulator keeps serving instead of answering 403 InvalidAccessKeyId.
Cause 5: create an S3 access point over a bucket and call PutBucketLogging with the access point's alias as TargetBucket; the s3control call is addressed to <account-id>.<endpoint-host>, which the emulator does not serve, so the run is refused at egress.
Cause 6: create one bucket with SSE-KMS default encryption and one with SSE-S3, seed the same CSV key in both, then generate a SigV2 (signature_version='s3', path addressing) presigned GET for each and fetch them over HTTP. The SSE-S3 URL must be 200; the SSE-KMS URL must be 400 InvalidArgument with ArgumentName Authorization, but the emulator serves it 200.
Cause 7: create a directory bucket, put an object, CreateSession(SessionMode=ReadWrite), pin that session's credentials on a client and poll GetObject every 10 s through the token's ~300 s lifetime until it is refused, then PutObject with the same expired token; count before-sign events against before-call events. The emulator produces more signings than calls, i.e. it answered some calls with a retryable error.
