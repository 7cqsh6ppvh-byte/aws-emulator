Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: s3.access-point-arn-copy-source-and-batch-delete-reach-the-bucket s3.access-point-arn-delete-bucket-rejected s3.cors-headers-on-header-signed-requests-follow-the-bucket-rule s3.cors-preflight-under-a-star-allowed-header-grants-every-requested-header s3.put-object-append-across-bucket-encryption-change-rejected s3.ssl-deny-bucket-policy-plain-http-head-refusal-carries-no-body
Issue-Shape-Id: com.amazonaws.s3#AmazonS3
Issue-Key: s3.access-point-arn-copy-source-and-batch-delete-reach-the-bucket|run#12|EgressRefused|ap_arn = s3c.create_access_point(AccountId=ctx.account, Name=point, Bucket=source)[
Issue-Key: s3.access-point-arn-delete-bucket-rejected|run#14|EgressRefused|created = s3c.create_access_point(AccountId=ctx.account, Name=point, Bucket=bucket)
Issue-Key: s3|GetObject|InvalidAccessKeyId
Issue-Key: s3.cors-preflight-under-a-star-allowed-header-grants-every-requested-header|run#19|AssertionError|assert status == 200, f"the cross-origin presigned PUT answered {status}: {body[:300]!r}"
Issue-Key: s3.put-object-append-across-bucket-encryption-change-rejected|run#26|AssertionError|assert got == _MISMATCH, f"appending under SSE-KMS to an SSE-S3 object gave {got!r}"
Issue-Key: s3.ssl-deny-bucket-policy-plain-http-head-refusal-carries-no-body|run#17|ConnectionError|refused_get = session.get(plain_get, timeout=20)
Issue-Commit: fc808fe238e62f2da85c9164b611d8dd67b32975

# s3: 4 net-new behavioral causes — the s3control {AccountId}. host is unserved, an Origin header on a signed request answers 403 InvalidAccessKeyId, a cross-encryption directory-bucket append answers InvalidRequest instead of EncryptionTypeMismatch, and the REST endpoint answers plaintext HTTP with a TLS alert

> _Note: this issue was identified against the code base at commit `fc808fe238e62f2da85c9164b611d8dd67b32975`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutObject

## Description
Four net-new root causes, all under the suite's `### s3` heading. Each is a distinct defect and each must be closed before this issue is submitted.

--------------------------------------------------------------------
Cause 1 of 4: the s3control `{AccountId}.` host prefix is not served, so every access-point-ARN data path is refused in egress before the emulator is asked anything about S3.

AWS: Smithy (com.amazonaws.s3control#AWSS3ControlServiceV20180820) binds every account-scoped operation under an endpoint host prefix — `CreateAccessPoint` and `DeleteAccessPoint` both carry `endpoint.hostPrefix = "{AccountId}."`, with `AccountId` marked `hostLabel: true`, `required: true`, `pattern ^\d{12}$` and also sent as `x-amz-account-id`. An SDK therefore resolves the request host by prepending the 12-digit account label to the resolved s3control endpoint host. Once the access point exists, its ARN (`arn:aws:s3:<region>:<account-id>:accesspoint/<name>`) is usable wherever a bucket name is: as `Bucket`, as a `CopySource` prefix, and in a `DeleteObjects` request, and those calls reach the underlying bucket.

Emulator: the account-label host is not served at all. The call is refused before it leaves the runner — `CapabilityNotOffered: the target serves no address for 000000000000.127.0.0.1`, then `simparity.egress.EgressRefused: egress refused: '000000000000.127.0.0.1' is not the endpoint under test (127.0.0.1); an emulator run may reach only the emulator. If the host came from a URL the emulator returned, the emulator announces an address other than the endpoint it is reached on`. The emulator is reached on the endpoint host but requires its clients to address a host prefixed with the account label, which it does not announce or serve. Both checks die at access-point creation, so nothing about the access-point data path is exercised.

Why: a client that follows the model cannot create or address an S3 access point at all. Every access-point-mediated read, copy-source and batch-delete is unreachable, and the diagnosis a client sees is a DNS/connection failure, not a service answer.

Fix: the endpoint/host routing layer that maps an inbound Host header to a service — it must accept (and announce) the modelled `{AccountId}.` label in front of the s3control endpoint host, and authorize the label against `x-amz-account-id`, instead of serving only the bare endpoint host.

Traces: check ids s3.access-point-arn-copy-source-and-batch-delete-reach-the-bucket and s3.access-point-arn-delete-bucket-rejected. Open issues that name the same host-prefix fault for OTHER services/checks and which the replay reports do NOT own these two: 20261116T230421Z-s3-the-account-id-prefixed-s3control-host-is.md and 20261203T211401Z-s3control-createaccesspoint-and-every-account-scoped-operation-is.md.

--------------------------------------------------------------------
Cause 2 of 4: a correctly SigV4-signed S3 request that carries an `Origin` header is refused 403 InvalidAccessKeyId, both when the signature is in the Authorization header and when it is in a presigned query string.

AWS: recorded behavior only — the Smithy model binds no `Origin` member on any S3 operation, so `Origin` is an ordinary request header. S3 authenticates first and evaluates the bucket CORS configuration afterwards: the operation is served exactly as it would be without the header, and the CORS grant is expressed only in response headers. With a matching rule the response carries `Access-Control-Allow-Origin` (the request's origin), `Access-Control-Allow-Methods` (the rule's methods), `Access-Control-Expose-Headers` (the rule's exposed headers), `Access-Control-Max-Age` (the rule's MaxAgeSeconds), `Access-Control-Allow-Credentials: true` and `Vary: Origin, Access-Control-Request-Headers, Access-Control-Request-Method`; with no matching rule, and on a bucket with no CORS configuration, no `Access-Control-*` header is emitted and the operation still succeeds. The presence of `Origin` can never change the credential verdict.

Emulator: every such request is answered 403 with `<Error><Code>InvalidAccessKeyId</Code><Message>The AWS Access Key Id you provided does not exist in our records.</Message></Error>`. Observed on two independent signing paths: (a) header-signed GetObject (and, in the same check, HeadObject / PutObject / ListObjectsV2 / GetObjectTagging / CreateMultipartUpload) issued by a botocore client that adds `Origin` at `before-sign`, so `origin` is inside SignedHeaders — `AssertionError: GetObject with an Origin header was refused: 'InvalidAccessKeyId' 'The AWS Access Key Id you provided does not exist in our records.'`; and (b) a presigned PUT whose signed header set includes `content-type` and `x-amz-meta-reviewer`, sent with `Origin` added — `the cross-origin presigned PUT answered 403: b'<Error><Code>InvalidAccessKeyId</Code><Message>The AWS Access Key Id you provided does not exist in our records.</Message>...'`. The identical credential succeeds on the same bucket when the header is absent, so the credential is not the cause.

Message rule: `InvalidAccessKeyId` with that exact sentence is AWS's fixed text for a genuinely unknown access key; here the status (403 where AWS serves 200), the code and the message are all wrong, and the message has no variable part to fill. The requirement is that the operation be served and the CORS headers above be emitted (or omitted) per the bucket rule.

Fix: the shared SigV4 verification path — `Origin` must not be folded into whatever header set the emulator uses to reach a credential verdict, CORS evaluation must run after authentication rather than as a precondition of it, and a signature that does not verify must be answered `SignatureDoesNotMatch`, never `InvalidAccessKeyId`.

Traces: check ids s3.cors-headers-on-header-signed-requests-follow-the-bucket-rule and s3.cors-preflight-under-a-star-allowed-header-grants-every-requested-header. Open issue describing the same fault from the wire corpus, which the replay reports does NOT own these two checks: 20261128T022809Z-s3-rejects-every-signed-request-that-carries-an.md (that one is scoped to a bucket with NO CORS configuration; these two are on buckets WITH a matching rule, and one of them is a presigned URL whose signed header set includes content-type and x-amz-meta-*).

--------------------------------------------------------------------
Cause 3 of 4: an append to a directory-bucket object whose encryption type differs from the session's is refused with the wrong error — 400 InvalidRequest instead of 400 EncryptionTypeMismatch.

AWS: Smithy `PutObject` models the error `EncryptionTypeMismatch` (errorKind client, httpError 400), documented as "The existing object was created with a different encryption type. Subsequent write requests must include the appropriate encryption parameters in the request or while creating the session." That sentence is entirely fixed text — it has no variable parts. An append is a `PutObject` carrying `x-amz-write-offset-bytes`; when the stored object's server-side encryption does not match the one the S3 Express session was created with (e.g. appending under an `aws:kms` session default to an object written `AES256`, or the reverse), AWS refuses with that status/code/message and leaves the object byte-for-byte and encryption-wise unchanged.

Emulator: `(400, 'InvalidRequest', "A parameter or header in your request isn't valid. For details, see the description of this API operation.")`. `InvalidRequest` is also modelled on PutObject, but it is the generic malformed-parameter refusal, so the specific encryption-mismatch diagnosis is lost.

Why: a client cannot tell an encryption-type mismatch (whose remedy is to open a new session with the matching encryption parameters, or to pass them on the request) from a malformed parameter (whose remedy is to fix the request). Retry/branch logic keyed on `EncryptionTypeMismatch` never fires, and the generic message points the caller at the API reference instead of at the session's encryption.

Fix: the PutObject handler's directory-bucket append path (the `x-amz-write-offset-bytes` branch) and its encryption validation — compare the session/bucket default SSE against the stored object's SSE before the offset check and raise `EncryptionTypeMismatch`, leaving the object untouched.

Traces: check id s3.put-object-append-across-bucket-encryption-change-rejected.

--------------------------------------------------------------------
Cause 4 of 4: the S3 REST endpoint answers a cleartext HTTP request with a TLS alert record instead of an HTTP response, so a scheme-conditioned refusal can never be observed.

AWS: the S3 REST endpoint serves the same host over both `http://` and `https://`. A bucket policy that Denies on `aws:SecureTransport: false` then refuses a SigV4-signed plain-HTTP GET with HTTP 403 and an XML body whose `Code` is `AccessDenied` and whose `Message` is the explicit-deny sentence — fixed text `User: <principal arn> is not authorized to perform: <action> on resource: "<resource arn>" with an explicit deny in a resource-based policy`, where the principal ARN comes from the signing credential, the action from the request (here `s3:GetObject`) and the quoted resource ARN from the requested bucket/key — and the refusal body never contains the object's bytes. The identically signed plain-HTTP HEAD is refused the same way but, because a HEAD response never carries a body, with 403 and an empty body (recorded behavior for the body-less HEAD; the GET wording is AWS's documented explicit-deny message). Deleting the policy restores plain HTTP on both verbs.

Emulator: the cleartext request gets no HTTP response at all. The client fails with `requests.exceptions.ConnectionError: ('Connection aborted.', BadStatusLine('\x15\x03\x03\x00\x02\x022'))` — those bytes are a TLS record of type 0x15 (alert), version 0x0303, carrying a fatal alert (level 2) with description 0x32. The listener is TLS-only and answers a cleartext request with a TLS alert, so there is no status line, no `AccessDenied` code and no body/no-body distinction between GET and HEAD.

Why: every client behaviour that depends on plain HTTP is impossible — a `aws:SecureTransport` Deny cannot be demonstrated or regression-tested, a caller that accidentally uses `http://` gets a protocol-level connection abort instead of a 403 it can read and act on, and the HEAD-carries-no-body contract cannot be checked.

Fix: the HTTP front end / listener for the S3 REST endpoint — it must accept cleartext HTTP on the endpoint it announces and route it into the same request pipeline, so the bucket-policy evaluator can answer 403 AccessDenied (with the explicit-deny message on GET, and with an empty body on HEAD).

Traces: check id s3.ssl-deny-bucket-policy-plain-http-head-refusal-carries-no-body. Open issues naming the same plaintext-HTTP gap for other checks, which the replay reports do NOT own this one: 20261118T010000Z-s3-the-rest-endpoint-serves-no-plaintext-http-and-no-website-endpoint.md and 20261106T072814Z-iam-s3-a-plaintext-http-getobject-to-the.md.

## Evidence
Replay of simparity-behavioral-aws-v1 against the emulator (2958/3407 passed). All six failing checks below are listed under the report's `### s3` heading and none is marked ALREADY FILED or OWNED.

Cause 1 — s3.access-point-arn-copy-source-and-batch-delete-reach-the-bucket and s3.access-point-arn-delete-bucket-rejected, both:
  Error: CapabilityNotOffered: the target serves no address for 000000000000.127.0.0.1
  File "egress.py", line 417, in resolve / refuse(
  simparity.egress.EgressRefused: egress refused: '000000000000.127.0.0.1' is not the endpoint under test (127.0.0.1); an emulator run may reach only the emulator. If the host came from a URL the emulator returned, the emulator announces an address other than the endpoint it is reached on
Expected: the request is delivered to the emulator on the modelled `{AccountId}.<endpoint>` host and CreateAccessPoint answers 200 with AccessPointArn/Alias.

Cause 2 — s3.cors-headers-on-header-signed-requests-follow-the-bucket-rule:
  AssertionError: GetObject with an Origin header was refused: 'InvalidAccessKeyId' 'The AWS Access Key Id you provided does not exist in our records.'
  (raised from _cors_headers for the first of GetObject/HeadObject/PutObject/ListObjectsV2/GetObjectTagging/CreateMultipartUpload, each issued by a client that registers `before-sign.s3` to add `Origin: https://app.sim2real-probe.example.com`.)
Expected before any CORS rule: each call answers normally with NO access-control-* header. After PutBucketCors with AllowedOrigins=[that origin], AllowedMethods=[GET,PUT,HEAD,POST], AllowedHeaders=["*"], ExposeHeaders=[ETag], MaxAgeSeconds=600: each call answers normally and carries access-control-allow-origin=<that origin>, access-control-allow-methods='GET, PUT, HEAD, POST', access-control-expose-headers='ETag', access-control-max-age='600', access-control-allow-credentials='true', and Vary naming Origin, Access-Control-Request-Headers and Access-Control-Request-Method. For a non-allowed origin: normal answer, no access-control-* header.

  s3.cors-preflight-under-a-star-allowed-header-grants-every-requested-header:
  AssertionError: the cross-origin presigned PUT answered 403: b'<Error><Code>InvalidAccessKeyId</Code><Message>The AWS Access Key Id you provided does not exist in our records.</Message><RequestId>...</RequestId><HostId>...</HostId></Error>'
Expected: 200, with access-control-allow-origin echoing the rule's origin, and the stored object carrying Metadata {'reviewer': 'kim'} and ContentType 'text/plain'. (The request id and host id in the body are per-run values and are not part of the requirement.)

Cause 3 — s3.put-object-append-across-bucket-encryption-change-rejected:
  AssertionError: appending under SSE-KMS to an SSE-S3 object gave (400, 'InvalidRequest', "A parameter or header in your request isn't valid. For details, see the description of this API operation.")
Expected: (400, 'EncryptionTypeMismatch', 'The existing object was created with a different encryption type. Subsequent write requests must include the appropriate encryption parameters in the request or while creating the session.') — and the object unchanged (ContentLength 11, ServerSideEncryption 'AES256'). The same refusal is required in the mirror direction (an SSE-S3 session appending to an SSE-KMS object).

Cause 4 — s3.ssl-deny-bucket-policy-plain-http-head-refusal-carries-no-body:
  File "sessions.py", line 784, in send / File "adapters.py", line 711, in send
  requests.exceptions.ConnectionError: ('Connection aborted.', BadStatusLine('\x15\x03\x03\x00\x02\x022'))
Expected: the plain-HTTP GET answers 403 with <Code>AccessDenied</Code> and the explicit-deny Message naming the signing principal, s3:GetObject and the quoted object ARN; the plain-HTTP HEAD answers 403 with an empty body; both verbs answer 200 over TLS; and after DeleteBucketPolicy both verbs answer 200 over plain HTTP again.

## Steps to Reproduce
Cause 1:
1. With any 12-digit account id, call s3control CreateAccessPoint (botocore resolves the host to `<accountid>.<s3control endpoint host>` from the modelled `endpoint.hostPrefix "{AccountId}."`).
2. The emulator must serve that host and answer 200 with AccessPointArn and Alias; today the host resolves to nothing, so the request is never delivered.
3. Then use the returned access-point ARN as `Bucket`, as a `CopySource` prefix and in `DeleteObjects`, and confirm each reaches the underlying bucket; and confirm `DeleteBucket` addressed by the access-point ARN is refused.

Cause 2:
1. Create a bucket, PutObject a key.
2. With a normal SigV4 client, register a `before-sign.s3` handler that sets `Origin: https://app.example.com`, then call GetObject, HeadObject, PutObject, ListObjectsV2, GetObjectTagging and CreateMultipartUpload. Each must answer exactly as it does without the header, with no access-control-* header while the bucket has no CORS configuration. None may answer 403 InvalidAccessKeyId.
3. PutBucketCors with AllowedOrigins=[that origin], AllowedMethods=[GET,PUT,HEAD,POST], AllowedHeaders=["*"], ExposeHeaders=[ETag], MaxAgeSeconds=600; repeat step 2 and require the five Access-Control-* headers and the Vary header listed in the evidence.
4. Repeat with an origin no rule allows: normal answers, no access-control-* header.
5. Separately: PutBucketCors with AllowedOrigins=["https://shop.example.org"], AllowedMethods=["PUT"], AllowedHeaders=["*"]; generate a presigned put_object URL with ContentType and Metadata params; PUT it with Origin, Content-Type and x-amz-meta-reviewer headers. It must answer 200 with access-control-allow-origin echoing the origin, and the stored object must carry that metadata and content type.
6. Confirm the same credential succeeds on every one of those calls with the Origin header removed — only the header changes the verdict.

Cause 3:
1. Create a directory bucket (`<base>--<zone-id>--x-s3`, Location Type AvailabilityZone, Bucket Type Directory, DataRedundancy SingleAvailabilityZone).
2. PutObject a key with the bucket default SSE-S3; confirm ServerSideEncryption 'AES256'. Append to it with WriteOffsetBytes and confirm the reported Size grows.
3. PutBucketEncryption switching the bucket default to aws:kms with a customer-managed key; with a NEW client (new session) write a second key and confirm ServerSideEncryption 'aws:kms' with that key, and that appending to that object works.
4. From the KMS session, PutObject the FIRST key with WriteOffsetBytes at its current size. Require 400 EncryptionTypeMismatch with the documented message, and require HeadObject to still report the pre-append size and 'AES256'.
5. Switch the bucket default back to AES256 and, from a new session, require the mirror refusal when appending to the SSE-KMS object.

Cause 4:
1. Create a bucket, PutObject an index.html, and put a bucket policy that Denies s3:* (or s3:GetObject) on the bucket's objects when aws:SecureTransport is false.
2. Generate presigned get_object and head_object URLs; confirm both answer 200 over https.
3. Rewrite both URLs to `http://` and send them. Each must receive an HTTP response: the GET 403 with an XML AccessDenied body whose Message is the explicit-deny sentence naming the signing principal, s3:GetObject and the quoted object ARN; the HEAD 403 with an empty body. Today the connection is aborted with a TLS alert record instead.
4. DeleteBucketPolicy and confirm both plain-HTTP verbs answer 200 again.
