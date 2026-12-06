Issue-Source: trace-sweep-divergence
Issue-Trace: s3-origin-header-on-signed-requests-to-a-bucket-without-cors
Issue-Step: task#10
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: s3-origin-header-on-signed-requests-to-a-bucket-without-cors
Issue-Shape-Id: com.amazonaws.s3#AmazonS3
Issue-Key: s3|GetObject|2xx->4xx|$headers.x-amz-checksum-crc64nvme
Issue-Related: 20261128T022809Z-s3-rejects-signed-requests-whose-header-values-carry.md
Issue-Commit: 6353590dc04a5e0d2aede263e7cff7131c4e1c21

# s3 GetObject of a multipart-assembled object answers 403 InvalidAccessKeyId on a signed request carrying Origin

> _Note: this issue was identified against the code base at commit `6353590dc04a5e0d2aede263e7cff7131c4e1c21`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetObject

## Description
Cause 1 of 1: a correctly signed GetObject that also carries an Origin request header is refused with HTTP 403 and an XML error envelope Code InvalidAccessKeyId, instead of being served. The object read here is the one assembled by a completed multipart upload, so the whole read path of a multipart-assembled object is unreachable from any browser-originated (Origin-bearing) client.

An open issue describes the same symptom class but does NOT carry this fixture step (replay reports owned_by empty and stub_path empty for this cluster), so it does not cover it: 20261128T022809Z-s3-rejects-every-signed-request-that-carries-an.md ("s3 rejects every signed request that carries an Origin header with 403 InvalidAccessKeyId") owns the sibling steps task#3, task#5, task#6, task#7, task#11 and task#12 of this same fixture; 20261205T060637Z-s3-4-net-new-behavioral-causes-the-s3control.md records the behavioural counterpart. This step must be re-replayed on its own: it is the only cluster that grades the multipart-assembled object's body, its x-amz-checksum-crc64nvme/x-amz-checksum-type and its binary/octet-stream content-type.

AWS: Smithy (services/service-com-amazonaws-s3-amazons3/smithy-model/com-amazonaws-s3-amazons3.json) models GetObject as GET /{Bucket}/{Key+}?x-id=GetObject, output Body (httpPayload, streaming) plus the header-bound members AcceptRanges (accept-ranges), LastModified (Last-Modified), ETag, ContentType (Content-Type), ServerSideEncryption (x-amz-server-side-encryption), ChecksumCRC64NVME (x-amz-checksum-crc64nvme) and ChecksumType (x-amz-checksum-type); the only modeled errors are NoSuchKey (404) and InvalidObjectState (403). Origin is not an input member of GetObject and is not part of any modeled authorization or signing rule: it is a CORS request header, so its presence cannot change whether a request is authenticated. AWS answers such a request exactly as it answers the same request without Origin — the recording shows HTTP 200 with the assembled object's bytes, accept-ranges: bytes, content-type binary/octet-stream, x-amz-server-side-encryption: AES256, an ETag, and the checksum headers; a bucket with no CORS configuration simply omits the CORS response headers rather than refusing. InvalidAccessKeyId is AWS's code for an access key that does not exist, with the fixed message "The AWS Access Key Id you provided does not exist in our records." and no variable parts — it is not a condition this request meets, since the very same credentials are accepted on the fixture's other requests.
Emulator: the read answers HTTP 403 with content-type application/xml and the body {"Error": {"Code": "InvalidAccessKeyId", "Message": "The AWS Access Key Id you provided does not exist in our records.", "RequestId": ..., "HostId": ...}}, and none of the object's response headers. Replay detail: "status: expected 200, got 403", "$: type_mismatch (expected 'part-one-of-a-single-part-upload', got {...InvalidAccessKeyId...})", plus last-modified/etag/x-amz-checksum-crc64nvme/x-amz-checksum-type/x-amz-server-side-encryption/accept-ranges missing and content-type 'binary/octet-stream' replaced by 'application/xml'. Hypothesis: the Origin header is being folded into the SigV4 canonical request (or otherwise diverts the request into an unauthenticated path), so verification of an otherwise valid signature fails and the generic key-not-found refusal is emitted.
Why: every browser-side and CORS-aware client sends Origin. Such a client cannot read any object at all — it is told its credentials do not exist, which is the one error class a caller must never retry and will escalate as a credential-provisioning fault, so the failure is both total and misdiagnosed. It also makes the multipart-upload round trip unverifiable: the parts complete, but the assembled object cannot be read back by the same client.
Fix: the SigV4 request-verification path in services/service-com-amazonaws-s3-amazons3/src/ — the canonical request must be built from the signed headers the request declares (SignedHeaders) only, so an unsigned CORS header such as Origin never participates in signature verification and never changes the authorization verdict; a bucket without a CORS configuration must still serve the request and merely omit CORS response headers.
Traces: s3-origin-header-on-signed-requests-to-a-bucket-without-cors#task#10.

## Evidence
Fixture s3-origin-header-on-signed-requests-to-a-bucket-without-cors, step task#10, operation GetObject, service s3, expected 200 / actual 403.
Expected (recorded AWS): HTTP 200, body = the multipart-assembled object's bytes, headers accept-ranges: bytes, content-type: binary/octet-stream, x-amz-server-side-encryption: AES256, ETag and Last-Modified (shaped, not asserted), x-amz-checksum-crc64nvme and x-amz-checksum-type: FULL_OBJECT.
Actual (emulator): HTTP 403, content-type application/xml, body Error.Code 'InvalidAccessKeyId', Error.Message 'The AWS Access Key Id you provided does not exist in our records.', and no object headers.
Fixed vs variable: in that refusal envelope the code and the quoted message are entirely fixed text (InvalidAccessKeyId interpolates nothing), while RequestId and HostId are per-run values — the defect is that this error class is emitted at all for a request AWS serves 200. On the expected side, the body bytes, ETag, checksum value and timestamp come from the object written earlier in the fixture; the requirement is a 200 carrying the object with its accept-ranges, content-type, SSE and checksum headers.
Replay cluster key: service=s3|GetObject|status=200->403|keys=$,$headers.accept-ranges,$headers.content-type,$headers.etag,$headers.last-modified,$headers.x-amz-checksum-crc64nvme,$headers.x-amz-checksum-type,$headers.x-amz-server-side-encryption,status; affected_count 1; stub_path empty and owned_by empty, so nothing already filed carries this step.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the wire corpus (trace set simparity-wire-aws-v1).
2. Replay fixture s3-origin-header-on-signed-requests-to-a-bucket-without-cors through step task#10: a bucket with NO CORS configuration is created, a multipart upload is created, one part uploaded and the upload completed, then the assembled object is fetched with GET /{Bucket}/{Key} signed with SigV4 and carrying an `Origin:` request header.
3. Observe HTTP 403 with an application/xml Error envelope, Code InvalidAccessKeyId. Expected: HTTP 200 with the assembled object's bytes and its accept-ranges / content-type / x-amz-server-side-encryption / x-amz-checksum-crc64nvme / x-amz-checksum-type headers.
4. Equivalent minimal repro: PutObject any key with valid credentials, then GET the same key with the identical signature plus an extra `Origin: https://example.com` header that is NOT listed in SignedHeaders — the response must be identical to the request without Origin (CORS response headers simply absent because the bucket has no CORS configuration).
