Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: s3.access-point-arn-copy-source-and-batch-delete-reach-the-bucket s3.access-point-arn-delete-bucket-rejected s3.cors-headers-on-header-signed-requests-follow-the-bucket-rule s3.cors-preflight-under-a-star-allowed-header-grants-every-requested-header s3.cors-wildcard-rule-answers-a-named-origin-for-a-method-its-own-rule-lacks s3.rename-object-to-key-ending-in-slash-rejected s3.put-object-append-across-bucket-encryption-change-rejected s3.put-object-encoded-word-metadata-spellings-read-back-as-one-value s3.ssl-deny-bucket-policy-plain-http-head-refusal-carries-no-body
Issue-Shape-Id: com.amazonaws.s3#AmazonS3
Issue-Key: s3.access-point-arn-copy-source-and-batch-delete-reach-the-bucket|run#12|EgressRefused|ap_arn = s3c.create_access_point(AccountId=ctx.account, Name=point, Bucket=source)[
Issue-Key: s3.access-point-arn-delete-bucket-rejected|run#14|EgressRefused|created = s3c.create_access_point(AccountId=ctx.account, Name=point, Bucket=bucket)
Issue-Key: s3|GetObject|InvalidAccessKeyId
Issue-Key: s3.cors-preflight-under-a-star-allowed-header-grants-every-requested-header|run#19|AssertionError|assert status == 200, f"the cross-origin presigned PUT answered {status}: {body[:300]!r}"
Issue-Key: s3.cors-wildcard-rule-answers-a-named-origin-for-a-method-its-own-rule-lacks|run#11|AssertionError|assert (status, _cors_headers(headers)) == (200, fallthrough), (
Issue-Key: s3.rename-object-to-key-ending-in-slash-rejected|_refusal#5|AssertionError|raise AssertionError(f"the call was expected to be refused but succeeded: {result!r}")
Issue-Key: s3.put-object-append-across-bucket-encryption-change-rejected|_refusal#25|AssertionError|raise AssertionError(f"the append was expected to be refused but returned {result!r}")
Issue-Key: s3.put-object-encoded-word-metadata-spellings-read-back-as-one-value|run#10|AssertionError|assert label["q-spelling"] == label["b-spelling"], (
Issue-Key: s3.ssl-deny-bucket-policy-plain-http-head-refusal-carries-no-body|run#17|ConnectionError|refused_get = session.get(plain_get, timeout=20)
Issue-Commit: 5fadb113d3382ef5635d224aef655ee04999ac19

# s3: object-level leftovers — access-point ARN host unserved, CORS on header-signed reads, rename/append/metadata encoding and plain-HTTP refusal body

> _Note: this issue was identified against the code base at commit `5fadb113d3382ef5635d224aef655ee04999ac19`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetObject

## Description
Four net-new root causes left over after the larger clusters.

Cause 1 of 4: requests addressed through an access-point ARN reach no endpoint.
AWS: an access-point ARN used as a copy source, as a batch-delete target, or as the bucket of a DeleteBucket call resolves to the account-id-prefixed access-point host and is served (the DeleteBucket is refused by S3 itself, not by DNS).
Emulator: the call fails before any request is made — 'CapabilityNotOffered: the target serves no address for <account-id>.<host>' — because the emulator announces an endpoint whose account-id-prefixed host it does not serve. Open issues name this for other scenario groups (e.g. 20261116T230421Z-s3-the-account-id-prefixed-s3control-host-is.md); neither carries these s3 checks.
Why: no access-point-addressed request can be made at all, so the whole access-point surface is unreachable from an SDK.
Fix: the endpoint/host resolution that must serve <account-id>-prefixed access-point hosts.
Traces: s3.access-point-arn-copy-source-and-batch-delete-reach-the-bucket, s3.access-point-arn-delete-bucket-rejected.

Cause 2 of 4: a header-signed (SigV4 Authorization) GET carrying an Origin is refused InvalidAccessKeyId, and a wildcard CORS rule does not answer.
AWS: a request signed with the Authorization header and carrying Origin is authorised normally and the bucket's matching CORS rule adds Access-Control-Allow-Origin to the response; a '*' AllowedHeader grants every requested header on the preflight, and a wildcard rule answers for a named origin whose own rule lacks the method.
Emulator: the GET is refused ('InvalidAccessKeyId', 'The AWS Access Key Id you provided does not exist in our records.') and cross-origin presigned PUTs answer 403 with the same body, so no CORS headers are produced. An open issue (20261117T213222Z-s3-3-net-new-browser-edge-refusal-causes.md) covers other browser-edge refusals; it does not carry these checks.
Why: the credential the SDK signed with is rejected, so CORS behaviour cannot be observed and every browser flow fails.
Fix: credential resolution for header-signed/presigned requests that carry an Origin, and the CORS rule matching in the response path.
Traces: s3.cors-headers-on-header-signed-requests-follow-the-bucket-rule, s3.cors-preflight-under-a-star-allowed-header-grants-every-requested-header, s3.cors-wildcard-rule-answers-a-named-origin-for-a-method-its-own-rule-lacks.

Cause 3 of 4: object-level semantics: rename, append and encoded-word metadata.
AWS: RenameObject to a key ending in '/' is refused 400; a PutObject append across a change of the bucket's default encryption is refused 400 InvalidRequest and nothing is appended; two RFC 2047 spellings (Q and B) of the same metadata text read back as one decoded value.
Emulator: the append succeeds (HTTP 200 with x-amz-object-size), and the two encoded-word spellings read back verbatim ('=?UTF-8?Q?caf=C3=A9?=' and '=?UTF-8?B?Y2Fmw6k=?=') instead of one value.
Fix: the RenameObject key validation, the append path's encryption check, and metadata header decoding on write/read.
Traces: s3.rename-object-to-key-ending-in-slash-rejected, s3.put-object-append-across-bucket-encryption-change-rejected, s3.put-object-encoded-word-metadata-spellings-read-back-as-one-value.

Cause 4 of 4: a plain-HTTP HEAD denied by an SSL-only bucket policy answers with a body.
AWS: a HEAD refused by an aws:SecureTransport deny carries the status and no response body (HEAD never has one).
Emulator: the refusal diverges from that (recorded behavior only: the check fails on the refusal's body/shape).
Fix: the HEAD response serializer in the policy-denial path.
Traces: s3.ssl-deny-bucket-policy-plain-http-head-refusal-carries-no-body.

## Evidence
Access-point ARN as copy source / DeleteBucket: 'CapabilityNotOffered: the target serves no address for 000000000000.<host>' — no request left the client.
GetObject with an Origin header, signed with the Authorization header: refused 'InvalidAccessKeyId' 'The AWS Access Key Id you provided does not exist in our records.'
Cross-origin presigned PUT under a '*' AllowedHeader rule: 403 b'<Error><Code>InvalidAccessKeyId</Code>...'.
PutObject append after the bucket's default encryption changed: HTTP 200 with 'Size': 17 and the new SSE-KMS key echoed; expected a refusal.
Metadata encoded words: the Q spelling read back as '=?UTF-8?Q?caf=C3=A9?=' and the B spelling as '=?UTF-8?B?Y2Fmw6k=?='; expected one value for both.

## Steps to Reproduce
1. Create an access point and use its ARN as x-amz-copy-source, as a DeleteObjects target, and as the Bucket of DeleteBucket.
2. Put a CORS rule, then GET an object with an Origin header using ordinary SigV4 header signing; then preflight a presigned PUT under a rule whose AllowedHeader is '*'.
3. RenameObject to 'dir/'; append to an object after changing the bucket's default encryption; put two objects whose x-amz-meta-* value is the same text in RFC 2047 Q and B spellings and read them back.
4. With an aws:SecureTransport deny policy, send a plain-HTTP HEAD and inspect the response body.
