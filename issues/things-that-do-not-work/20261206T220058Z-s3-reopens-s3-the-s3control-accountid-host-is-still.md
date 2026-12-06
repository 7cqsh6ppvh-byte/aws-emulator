Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: s3.access-point-arn-copy-source-and-batch-delete-reach-the-bucket s3.access-point-arn-delete-bucket-rejected s3.put-bucket-logging-access-point-alias-target-rejected s3.cors-headers-on-header-signed-requests-follow-the-bucket-rule s3.cors-preflight-under-a-star-allowed-header-grants-every-requested-header s3.ssl-deny-bucket-policy-plain-http-head-refusal-carries-no-body
Issue-Shape-Id: com.amazonaws.s3#AmazonS3
Issue-Key: s3.access-point-arn-copy-source-and-batch-delete-reach-the-bucket|run#12|EgressRefused|ap_arn = s3c.create_access_point(AccountId=ctx.account, Name=point, Bucket=source)[
Issue-Key: s3.access-point-arn-delete-bucket-rejected|run#14|EgressRefused|created = s3c.create_access_point(AccountId=ctx.account, Name=point, Bucket=bucket)
Issue-Key: s3.put-bucket-logging-access-point-alias-target-rejected|run#7|EgressRefused|created = s3c.create_access_point(AccountId=ctx.account, Name=ap_name, Bucket=target)
Issue-Key: s3|GetObject|InvalidAccessKeyId
Issue-Key: s3.cors-preflight-under-a-star-allowed-header-grants-every-requested-header|run#19|AssertionError|assert status == 200, f"the cross-origin presigned PUT answered {status}: {body[:300]!r}"
Issue-Key: s3.ssl-deny-bucket-policy-plain-http-head-refusal-carries-no-body|run#17|ConnectionError|refused_get = session.get(plain_get, timeout=20)
Issue-Commit: 2c54b7df630d00fe9b4ffaa9e0b9f3cf9c73d4ec

# REOPENS s3: the s3control {AccountId}. host is still unserved, a signed request carrying Origin / extra signed headers is still refused 403 InvalidAccessKeyId, and the REST endpoint still answers plaintext HTTP with a TLS alert (3 causes)

> _Note: this issue was identified against the code base at commit `2c54b7df630d00fe9b4ffaa9e0b9f3cf9c73d4ec`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetObject

## Description
REOPENS 20261205T060637Z-s3-4-net-new-behavioral-causes-the-s3control.md: its fix left the call refused.

That issue is marked fixed, but three of its four causes reproduce unchanged in this replay, with the same refusals, on the same checks it listed in Issue-Trace-Ids (only its Cause 3, s3.put-object-append-across-bucket-encryption-change-rejected, now passes). All three causes below are under the suite's `### s3` heading and none of the six failing checks is marked ALREADY FILED or OWNED. Each cause is a distinct defect and each must be closed before this issue is submitted. Cause 1 additionally carries one check the earlier issue did not list.

--------------------------------------------------------------------
Cause 1 of 3: the s3control `{AccountId}.` endpoint host prefix is still not served, so every access-point path is refused in egress before the emulator is asked anything. Failing checks: s3.access-point-arn-copy-source-and-batch-delete-reach-the-bucket, s3.access-point-arn-delete-bucket-rejected, s3.put-bucket-logging-access-point-alias-target-rejected (this third check is net-new to this cause — it was not listed by the reopened issue).

AWS: Smithy (com.amazonaws.s3control#AWSS3ControlServiceV20180820) binds CreateAccessPoint as PUT /v20180820/accesspoint/{Name} with `endpoint.hostPrefix = "{AccountId}."`; the AccountId member is `hostLabel: true`, `required: true`, `pattern ^\d{12}$` and is also sent as the `x-amz-account-id` header. An SDK therefore resolves the request host by prepending the 12-digit account label to the resolved s3control endpoint host, and the service answers 200 with AccessPointArn (`arn:aws:s3:<region>:<account-id>:accesspoint/<name>`) and Alias (`pattern ^[0-9a-z\\-]{63}$`, ending in `-s3alias`). The access-point ARN is then usable wherever a bucket name is (as `Bucket`, as a `CopySource` prefix, in `DeleteObjects`), the alias is usable as a bucket name for object writes, and Smithy PutBucketLogging (PUT /{Bucket}?logging) refuses an access-point alias as a logging TargetBucket with code `InvalidTargetBucketForLogging` and the fixed message "The target bucket for logging does not exist" (recorded behavior; the message has no variable part).

Emulator: the account-label host is not served or announced. The request never leaves the runner: `CapabilityNotOffered: the target serves no address for <accountid>.<endpoint-host>`, then `simparity.egress.EgressRefused: egress refused: '<accountid>.<endpoint-host>' is not the endpoint under test (<endpoint-host>); an emulator run may reach only the emulator. If the host came from a URL the emulator returned, the emulator announces an address other than the endpoint it is reached on`. (In this run the host was `000000000000.127.0.0.1` against an endpoint of `127.0.0.1`; the account id, host and port are per-run values, the account-label prefix is the requirement.) All three checks die at CreateAccessPoint, so no access-point ARN read, copy-source, batch delete, DeleteBucket refusal or alias-as-logging-target refusal is exercised at all.

Why: a client that follows the model cannot create or address an S3 access point, because the emulator demands a host it neither announces nor serves. Every access-point-mediated read, copy and delete is unreachable, and what the client sees is a name-resolution failure rather than a service answer it can act on.

Fix: the endpoint/host routing layer that maps an inbound Host header onto a service — it must accept and announce the modelled `{AccountId}.` label in front of the s3control endpoint host and authorize that label against `x-amz-account-id`, instead of serving only the bare endpoint host.

Traces: s3.access-point-arn-copy-source-and-batch-delete-reach-the-bucket, s3.access-point-arn-delete-bucket-rejected, s3.put-bucket-logging-access-point-alias-target-rejected. Open issues naming the same host-prefix fault for OTHER services/checks, which the replay report does NOT mark as owning these three: 20261116T230421Z-s3-the-account-id-prefixed-s3control-host-is.md, 20261203T211401Z-s3control-createaccesspoint-and-every-account-scoped-operation-is.md and 20261130T121332Z-s3-s3control-the-modeled-s3control-accountid-host-prefix.md.

--------------------------------------------------------------------
Cause 2 of 3: a correctly SigV4-signed S3 request whose signed-header set is anything other than the emulator's expected minimum — an `Origin` header folded into SignedHeaders, or a presigned URL whose signature covers `content-type` and `x-amz-meta-*` — is still refused 403 InvalidAccessKeyId. Failing checks: s3.cors-headers-on-header-signed-requests-follow-the-bucket-rule, s3.cors-preflight-under-a-star-allowed-header-grants-every-requested-header.

AWS: recorded behavior only — the Smithy model (com.amazonaws.s3#AmazonS3) binds no `Origin` member on any operation, so `Origin` is an ordinary request header, and botocore signs it (it is not in the signing blacklist). S3 authenticates the request first and evaluates the bucket CORS configuration afterwards: the operation is served exactly as it would be without the header, and the CORS grant appears only in response headers. Under a matching rule the response carries `Access-Control-Allow-Origin` (the request's origin), `Access-Control-Allow-Methods` (the rule's methods), `Access-Control-Expose-Headers` (the rule's ExposeHeaders), `Access-Control-Max-Age` (the rule's MaxAgeSeconds), `Access-Control-Allow-Credentials: true` and `Vary: Origin, Access-Control-Request-Headers, Access-Control-Request-Method`; with no matching rule, and on a bucket with no CORS configuration, no `Access-Control-*` header is emitted and the operation still succeeds. Neither the presence of `Origin` nor the composition of SignedHeaders can change the credential verdict; a signature that genuinely does not verify is answered `SignatureDoesNotMatch`, and `InvalidAccessKeyId` ("The AWS Access Key Id you provided does not exist in our records.") is reserved for a key the account does not hold — both sentences are fixed text with no variable part.

Emulator: 403 with `<Error><Code>InvalidAccessKeyId</Code><Message>The AWS Access Key Id you provided does not exist in our records.</Message>...</Error>` on two independent signing paths. (a) Header-signed: a botocore client that registers `before-sign.s3` to add `Origin: <origin>` — so `origin` is inside SignedHeaders — has its very first call refused: `AssertionError: GetObject with an Origin header was refused: 'InvalidAccessKeyId' 'The AWS Access Key Id you provided does not exist in our records.'` (the same client also issues HeadObject, PutObject, ListObjectsV2, GetObjectTagging and CreateMultipartUpload). (b) Query-signed: a presigned put_object URL generated with ContentType and Metadata params, so `content-type` and `x-amz-meta-reviewer` are in its SignedHeaders, sent with those headers plus `Origin` — `AssertionError: the cross-origin presigned PUT answered 403: b'<Error><Code>InvalidAccessKeyId</Code>...'`. In that same check the OPTIONS preflights on the same bucket answered 200, and in both checks the identical credential works on the same bucket without the extra header, so the credential is not the cause.

Why: the status (403 where AWS serves 200), the code and the message are all wrong, and the diagnosis is actively misleading — a client is told its access key does not exist when its credential is valid. Every browser-facing flow is dead: a cross-origin XHR/fetch to S3, and any presigned upload URL that pins Content-Type or user metadata (the normal way a presigned PUT is issued), are refused outright, and a caller branching on `InvalidAccessKeyId` will re-mint credentials forever instead of being told `SignatureDoesNotMatch`.

Fix: the shared SigV4 verification path — the canonical request must be rebuilt from the SignedHeaders the request actually names (including `origin`, `content-type` and `x-amz-meta-*`) rather than from a fixed header set; CORS evaluation must run after authentication, not as a precondition of it; and a signature that does not verify must answer `SignatureDoesNotMatch`, never `InvalidAccessKeyId`.

Traces: s3.cors-headers-on-header-signed-requests-follow-the-bucket-rule, s3.cors-preflight-under-a-star-allowed-header-grants-every-requested-header. Related open issues which the replay report does NOT mark as owning these two: 20261117T213222Z-s3-3-net-new-browser-edge-refusal-causes.md and 20261126T074828Z-s3-a-presigned-get-head-that-carries-an.md.

--------------------------------------------------------------------
Cause 3 of 3: the S3 REST endpoint still answers a cleartext HTTP request with a TLS alert record instead of an HTTP response, so a scheme-conditioned refusal can never be observed. Failing check: s3.ssl-deny-bucket-policy-plain-http-head-refusal-carries-no-body.

AWS: the S3 REST endpoint serves the same host over both `http://` and `https://`. A bucket policy that Denies on `aws:SecureTransport: false` then refuses a signed plain-HTTP GET with HTTP 403 and an XML body whose `Code` is `AccessDenied` and whose `Message` is the explicit-deny sentence — fixed text `User: <principal arn> is not authorized to perform: <action> on resource: "<resource arn>" with an explicit deny in a resource-based policy`, where the principal ARN comes from the signing credential, the action from the request (here `s3:GetObject`) and the quoted resource ARN from the requested bucket/key — and the body never contains the object's bytes. The identically signed plain-HTTP HEAD is refused the same way but, because a HEAD response carries no body, with 403 and an empty body. Deleting the policy restores plain HTTP on both verbs.

Emulator: the cleartext request gets no HTTP response at all. The client fails with `requests.exceptions.ConnectionError: ('Connection aborted.', BadStatusLine('\x15\x03\x03\x00\x02\x022'))` — a TLS record of type 0x15 (alert), version 0x0303, carrying a fatal (level 2) alert with description 0x32. The listener is TLS-only and answers cleartext with a TLS alert, so there is no status line, no `AccessDenied` code, and no GET-has-body / HEAD-has-no-body distinction.

Why: everything that depends on plain HTTP is impossible — an `aws:SecureTransport` Deny cannot be demonstrated or regression-tested, and a caller that uses `http://` by accident gets a protocol-level connection abort instead of a 403 it can read and act on.

Fix: the HTTP front end / listener for the S3 REST endpoint — it must accept cleartext HTTP on the endpoint it announces and route it into the same request pipeline, so the bucket-policy evaluator answers 403 AccessDenied (with the explicit-deny message on GET and an empty body on HEAD).

Traces: s3.ssl-deny-bucket-policy-plain-http-head-refusal-carries-no-body. Open issues naming the same plaintext-HTTP gap for other checks, which the replay report does NOT mark as owning this one: 20261118T010000Z-s3-the-rest-endpoint-serves-no-plaintext-http-and-no-website-endpoint.md and 20261106T072814Z-iam-s3-a-plaintext-http-getobject-to-the.md.

## Evidence
Replay of simparity-behavioral-aws-v1 against the emulator built from this checkout: 3004/3407 passed (88.2%); 331 mismatched, 72 errored. All six failing checks below are listed under the report's `### s3` heading and none is marked ALREADY FILED or OWNED by an open issue.

Cause 1 — [mismatch] s3.access-point-arn-copy-source-and-batch-delete-reach-the-bucket, [mismatch] s3.access-point-arn-delete-bucket-rejected and [mismatch] s3.put-bucket-logging-access-point-alias-target-rejected, all three identically:
  Error: CapabilityNotOffered: the target serves no address for 000000000000.127.0.0.1
  File "egress.py", line 417, in resolve / refuse(
  File "egress.py", line 317, in refuse / raise EgressRefused(
  simparity.egress.EgressRefused: egress refused: '000000000000.127.0.0.1' is not the endpoint under test (127.0.0.1); an emulator run may reach only the emulator. If the host came from a URL the emulator returned, the emulator announces an address other than the endpoint it is reached on
All three call `s3c = ctx.client("s3control")` and then `s3c.create_access_point(AccountId=ctx.account, Name=<name>, Bucket=<bucket>)`.
Expected: the request is delivered on the modelled `{AccountId}.<endpoint host>` host and CreateAccessPoint answers 200 with AccessPointArn `arn:aws:s3:<region>:<account>:accesspoint/<name>` and an Alias ending `-s3alias`; then (a) the ARN used as Bucket / CopySource / in DeleteObjects reaches the underlying bucket and DeleteBucket addressed by the ARN is refused `MethodNotAllowed` "The specified method is not allowed against this resource.", with DeleteBucket by name refused `BucketHasAccessPointsAttached` "Bucket has access points attached and cannot be deleted."; and (b) PutObject through the alias lands in the bucket while PutBucketLogging naming the alias as TargetBucket is refused `InvalidTargetBucketForLogging` "The target bucket for logging does not exist", leaving GetBucketLogging with no LoggingEnabled, and the same call naming the real bucket succeeds. The account id, host and port in the message are per-run values; the `<12-digit account>.` host label is the requirement.

Cause 2 — [mismatch] s3.cors-headers-on-header-signed-requests-follow-the-bucket-rule:
  File "check_s3_cors_headers_on_header_signed_requests_follow_the_bucket_rule.py", line 101, in run / before = {op: _cors_headers(op, call) for op, call in calls.items()}
  AssertionError: GetObject with an Origin header was refused: 'InvalidAccessKeyId' 'The AWS Access Key Id you provided does not exist in our records.'
Expected before any CORS rule: each of GetObject/HeadObject/PutObject/ListObjectsV2/GetObjectTagging/CreateMultipartUpload answers normally with NO access-control-* header. After PutBucketCors with AllowedOrigins=[the origin], AllowedMethods=[GET,PUT,HEAD,POST], AllowedHeaders=["*"], ExposeHeaders=[ETag], MaxAgeSeconds=600: each answers normally and carries access-control-allow-origin=<the origin>, access-control-allow-methods='GET, PUT, HEAD, POST', access-control-expose-headers='ETag', access-control-max-age='600', access-control-allow-credentials='true' and Vary naming Origin, Access-Control-Request-Headers, Access-Control-Request-Method. For an origin no rule allows: normal answers, no access-control-* header.

  [mismatch] s3.cors-preflight-under-a-star-allowed-header-grants-every-requested-header:
  File "check_s3_cors_preflight_under_a_star_allowed_header_grants_every_requested_header.py", line 73, in run
  AssertionError: the cross-origin presigned PUT answered 403: b'<Error><Code>InvalidAccessKeyId</Code><Message>The AWS Access Key Id you provided does not exist in our records.</Message><RequestId>...</RequestId><HostId>...</HostId></Error>'
Expected: HTTP 200, access-control-allow-origin echoing the rule's origin, and the stored object carrying Metadata {'reviewer': 'kim'} and ContentType 'text/plain'. The two OPTIONS preflights before it already answer 200 with the requested headers echoed, so only the signed PUT diverges. The RequestId/HostId in the body are per-run values and are not part of the requirement.

Cause 3 — [error] s3.ssl-deny-bucket-policy-plain-http-head-refusal-carries-no-body:
  File "sessions.py", line 784, in send / File "adapters.py", line 711, in send
  requests.exceptions.ConnectionError: ('Connection aborted.', BadStatusLine('\x15\x03\x03\x00\x02\x022'))
Expected: the plain-HTTP GET answers 403 with <Code>AccessDenied</Code> and the explicit-deny Message naming the signing principal, s3:GetObject and the quoted object ARN; the plain-HTTP HEAD answers 403 with an empty body; both verbs answer 200 over TLS; and after DeleteBucketPolicy both verbs answer 200 over plain HTTP again.

## Steps to Reproduce
Cause 1:
1. With any 12-digit account id, call s3control CreateAccessPoint (an SDK resolves the host to `<accountid>.<s3control endpoint host>` from the modelled `endpoint.hostPrefix "{AccountId}."`). The emulator must serve and announce that host and answer 200 with AccessPointArn and Alias; today the host resolves to nothing, so the request is never delivered.
2. Use the returned ARN as `Bucket`, as a `CopySource` prefix and in `DeleteObjects`, and confirm each reaches the underlying bucket; confirm DeleteBucket addressed by the ARN is refused MethodNotAllowed and DeleteBucket by name is refused BucketHasAccessPointsAttached while the access point is attached.
3. PutObject through the returned Alias as a bucket name and confirm it lands in the bucket; then PutBucketLogging on another bucket with LoggingEnabled.TargetBucket = that alias and require ('InvalidTargetBucketForLogging', 'The target bucket for logging does not exist') with GetBucketLogging still reporting no LoggingEnabled; the same call naming the real target bucket must succeed and read back.
4. Re-replay: s3.access-point-arn-copy-source-and-batch-delete-reach-the-bucket, s3.access-point-arn-delete-bucket-rejected, s3.put-bucket-logging-access-point-alias-target-rejected.

Cause 2:
1. Create a bucket and PutObject a key.
2. With a normal SigV4 client, register a `before-sign.s3` handler that sets `Origin: https://app.example.com`, then call GetObject, HeadObject, PutObject, ListObjectsV2, GetObjectTagging and CreateMultipartUpload. Each must answer exactly as it does without the header, with no access-control-* header while the bucket has no CORS configuration. None may answer 403 InvalidAccessKeyId.
3. PutBucketCors with AllowedOrigins=[that origin], AllowedMethods=[GET,PUT,HEAD,POST], AllowedHeaders=["*"], ExposeHeaders=[ETag], MaxAgeSeconds=600; repeat step 2 and require the five Access-Control-* headers and the Vary header listed in the evidence. Repeat with an origin no rule allows: normal answers, no access-control-* header.
4. Separately: PutBucketCors with AllowedOrigins=["https://shop.example.org"], AllowedMethods=["PUT"], AllowedHeaders=["*"]; generate a presigned put_object URL with ContentType and Metadata params (so content-type and x-amz-meta-reviewer are in its SignedHeaders); PUT it with Origin, Content-Type and x-amz-meta-reviewer headers. Require 200, access-control-allow-origin echoing the origin, and the stored object carrying that metadata and content type.
5. Confirm the same credential succeeds with the extra header removed — only the signed-header set changes the verdict — and that a deliberately tampered signature answers SignatureDoesNotMatch, not InvalidAccessKeyId.
6. Re-replay: s3.cors-headers-on-header-signed-requests-follow-the-bucket-rule, s3.cors-preflight-under-a-star-allowed-header-grants-every-requested-header.

Cause 3:
1. Create a bucket, PutObject an index.html, and put a bucket policy that Denies s3:GetObject on the bucket's objects when aws:SecureTransport is false.
2. Generate presigned get_object and head_object URLs; confirm both answer 200 over https.
3. Rewrite both URLs to `http://` and send them. Each must receive an HTTP response: the GET 403 with an XML AccessDenied body whose Message is the explicit-deny sentence naming the signing principal, s3:GetObject and the quoted object ARN; the HEAD 403 with an empty body. Today the connection is aborted with a TLS alert record instead.
4. DeleteBucketPolicy and confirm both plain-HTTP verbs answer 200 again.
5. Re-replay: s3.ssl-deny-bucket-policy-plain-http-head-refusal-carries-no-body.
