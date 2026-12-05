Issue-Source: trace-sweep-divergence
Issue-Trace: s3-object-header-values-sent-as-iso-8859-1-bytes-or-with-an-interior-tab
Issue-Step: task#7
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: s3-object-header-values-sent-as-iso-8859-1-bytes-or-with-an-interior-tab s3-origin-header-on-signed-requests-to-a-bucket-without-cors
Issue-Shape-Id: com.amazonaws.s3#AmazonS3
Issue-Key: s3|GetObject|2xx->4xx|$headers.x-amz-checksum-crc64nvme
Issue-Related: 20261128T022809Z-s3-rejects-signed-requests-whose-header-values-carry.md
Issue-Commit: d88637b76140a11a30662c46103715cfed992ddb

# s3 object reads fail after a signed write the emulator refused for its headers

> _Note: this issue was identified against the code base at commit `d88637b76140a11a30662c46103715cfed992ddb`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Status after the fix

Cause 1 is fixed. A SigV4 signature is now recomputed against the request AS IT ARRIVED: each
signed header's value is the bytes that header carried, canonicalised by trimming it and
folding its interior runs of SPACE alone, and compared under either reading of a byte outside
ASCII (the byte itself, or the ISO-8859-1 character it spells). The two readings that refused
these writes are gone — the routing copy of a request carries its headers as text, so a value
written in ISO-8859-1 is not in it at all, and has the `aws-chunked` framing stripped out of
them, so `content-length`, `content-encoding` and `x-amz-decoded-content-length` no longer say
there what a streaming write signed. The writes of this fixture are served, and the presigned
`GetObject` at task#7 answers 200 with the object's bytes and its checksum, SSE and
`last-modified` headers instead of 404 `NoSuchKey`
(`services/service-com-amazonaws-s3-amazons3/src/service/sent_header_bytes.rs`,
`src/service/sigv4.rs`, `src/service/sigv4_verification.rs`; pinned by
`tests/all/signed_request_bytes_as_sent.rs` and `tests/all/tolerated_signed_header_values.rs`).

Two remainders, neither of them this cause and both outside a service crate:

- Cause 2 (an `Origin` header on a signed request) is NOT fixed and cannot be fixed from a
  service crate: the 403 is the CORE's. `refuse_cross_site_browsers`
  (`vendor/smithy-server-runtime/src/multi_service_router.rs:258`) refuses every request
  carrying an `Origin` header before authentication, with `RemoteOrigins::SameOriginOnly` and
  `allow_remote = false` fixed in the call, and `vendor/` is read-only here. No seam of a
  generated service runs after it: `Service::override_operation` runs before,
  `override_routing_error` only for a request that names no operation, and `override_refusal`
  can reword that denial but can neither serve the request nor change its status. Serving such
  a request needs that guard to stop treating the presence of an `Origin` as grounds for
  refusal — deciding on the browser's unforgeable `Sec-Fetch-Site`, and/or admitting a request
  whose SigV4 signature verifies, which a cross-site page cannot produce. The same blocker is
  recorded by `20261117T143723Z-s3-8-net-new-data-plane-and-validation.md` and
  `20261117T221515Z-dynamodb-http-edge-omits-cors-response-headers-and.md`.
- A user-metadata or `Content-Disposition` value whose bytes are not UTF-8 is now SIGNED over
  correctly, so the write is served, but it is still neither stored nor echoed: the routing copy
  of the request does not carry it
  (`vendor/smithy-server-runtime/src/multi_service_router.rs:573`, which keeps only the values
  that are text), and a response's headers are text too, so bytes that spell no text cannot be
  answered back either. That half of the round trip is owned by
  `20261128T022809Z-s3-rejects-signed-requests-whose-header-values-carry.md` (its causes 2 and
  3) and needs the same core change.

## Operation
GetObject

## Description
2 net-new causes sharing ONE fault: the emulator refuses a correctly signed request because of a header AWS tolerates, and the read that follows therefore finds no object — the divergence surfaces on the GET, not on the write. Model: services/service-com-amazonaws-s3-amazons3/smithy-model/com-amazonaws-s3-amazons3.json (GetObject, GET /{Bucket}/{Key+}, code 200).

Cause 1 of 2 — a presigned GetObject answers 404 NoSuchKey for an object whose write carried non-ASCII / interior-tab header values. AWS: header values that are ISO-8859-1 bytes or contain an interior tab are accepted on a signed PutObject (SigV4 canonicalizes header values by trimming and collapsing interior whitespace, it does not reject them), the object is stored with its x-amz-meta-* and content-disposition values, and the later presigned GET returns 200 with the object bytes, content-type 'text/plain', accept-ranges 'bytes', ETag, last-modified, x-amz-server-side-encryption 'AES256' and the recorded checksum headers. Recorded behavior for the stored header values. Emulator: the GET is 404 with Code 'NoSuchKey', Message 'The specified key does not exist.' and <Key> = the requested key, as application/xml — correct wording for a genuinely absent key, but the key is absent only because the emulator refused the write. Why: every client whose metadata is not pure ASCII (accented filenames, RFC 2047 encoded-words, tab-separated notes) sees its uploads vanish, and a presigned-URL handoff that works against AWS returns NoSuchKey here. Fix: the SigV4 canonicalization of header values in the request-signing/auth layer (trim and collapse, do not reject), after which the object exists and GetObject's normal path serves it.

Cause 2 of 2 — a signed GetObject carrying an Origin header against a bucket with no CORS configuration is refused 403 InvalidAccessKeyId. AWS: Origin is an ordinary request header; on a non-OPTIONS signed request to a bucket without a CORS configuration it changes nothing — the request is authorized on its signature and the GET returns 200 with the object (here the part body of a completed upload), content-type 'binary/octet-stream', accept-ranges 'bytes', ETag, last-modified, x-amz-server-side-encryption 'AES256' and the recorded checksum headers. Emulator: 403 with Code 'InvalidAccessKeyId' and Message 'The AWS Access Key Id you provided does not exist in our records.' — i.e. the extra header is pulled into the signature computation, the signature no longer matches, and the mismatch is reported as a non-existent access key rather than as a signature failure. Why: any browser-adjacent or XHR-style client sends Origin, so the whole object-read path breaks for them, and the error code sends the caller to rotate credentials that are in fact valid. Fix: the SigV4 verification path's signed-header selection (only headers named in SignedHeaders participate), and the auth layer's error classification for a signature mismatch.

Related open issues: 20261128T022809Z-s3-rejects-signed-requests-whose-header-values-carry.md and 20261128T022809Z-s3-rejects-every-signed-request-that-carries-an.md describe the refused WRITES; the replay reports these two read clusters UNOWNED — their replay keys are not carried by either issue, so a fixer replaying those pointers never exercises the follow-on GETs and would close them unrun.

Traces: s3-object-header-values-sent-as-iso-8859-1-bytes-or-with-an-interior-tab#task#7 (Cause 1), s3-origin-header-on-signed-requests-to-a-bucket-without-cors#task#10 (Cause 2).

## Evidence
Replay of simparity-wire-aws-v1 against the emulator built from this checkout.
Cause 1 — representative s3-object-header-values-sent-as-iso-8859-1-bytes-or-with-an-interior-tab#task#7 (GetObject, presigned): status expected 200, got 404; body type_mismatch — expected the object bytes, got {'Error': {'Code': 'NoSuchKey', 'Message': 'The specified key does not exist.', 'Key': 'presigned.txt', ...}}; $headers.content-type expected 'text/plain', got 'application/xml'; accept-ranges, last-modified, etag, x-amz-checksum-crc64nvme, x-amz-checksum-type, x-amz-meta-note and x-amz-server-side-encryption all missing.
Cause 2 — s3-origin-header-on-signed-requests-to-a-bucket-without-cors#task#10 (GetObject): status expected 200, got 403; body type_mismatch — expected the uploaded part body, got {'Error': {'Code': 'InvalidAccessKeyId', 'Message': 'The AWS Access Key Id you provided does not exist in our records.', ...}}; $headers.content-type expected 'binary/octet-stream', got 'application/xml'; last-modified, etag, x-amz-checksum-crc64nvme, x-amz-checksum-type, x-amz-server-side-encryption, accept-ranges all missing.

## Steps to Reproduce
1. Replay s3-object-header-values-sent-as-iso-8859-1-bytes-or-with-an-interior-tab; assert the PutObject steps (task#2, task#6) with ISO-8859-1 / interior-tab header values are accepted 200, and that the presigned GetObject at task#7 then returns 200 with the object bytes, content-type 'text/plain' and the stored x-amz-meta-note value.
2. Replay s3-origin-header-on-signed-requests-to-a-bucket-without-cors; assert the signed GetObject at task#10, sent with an Origin header to a bucket that has no CORS configuration, returns 200 with the object body and its ETag/checksum/SSE headers rather than 403 InvalidAccessKeyId.
3. In both cases confirm the refusal is not re-classified: a genuine signature mismatch must not be reported as InvalidAccessKeyId.
