Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: s3.unsigned-x-amz-headers-do-not-take-effect s3.put-object-body-altered-after-signing-rejected-and-nothing-stored s3.upload-part-body-altered-after-signing-rejected-and-part-not-listed s3.signed-header-value-interior-tab-is-folded-for-signing-and-stored s3.signed-iso-8859-1-header-bytes-are-signed-as-sent-and-stored s3.presigned-key-climbing-above-url-root-rejected
Issue-Shape-Id: com.amazonaws.s3#AmazonS3
Issue-Key: s3.unsigned-x-amz-headers-do-not-take-effect|run#13|AssertionError|assert (status, code, message) == (403, "AccessDenied", _UNSIGNED_MESSAGE), (
Issue-Key: s3.put-object-body-altered-after-signing-rejected-and-nothing-stored|run#19|AssertionError|assert got == (
Issue-Key: s3.upload-part-body-altered-after-signing-rejected-and-part-not-listed|run#19|AssertionError|assert got == (400, "XAmzContentSHA256Mismatch", _MISMATCH), (
Issue-Key: s3.signed-header-value-interior-tab-is-folded-for-signing-and-stored|run#5|AssertionError|assert status == 403, f"a signature keeping the TAB answered {status}: {body[:400]!r}"
Issue-Key: s3.signed-iso-8859-1-header-bytes-are-signed-as-sent-and-stored|run#11|AssertionError|assert status == 200, f"the PutObject signed over the sent bytes answered {status}: {body[:400]!r}"
Issue-Key: s3.presigned-key-climbing-above-url-root-rejected|run#14|AssertionError|assert (status, body) == (400, b""), (
Issue-Commit: 5fadb113d3382ef5635d224aef655ee04999ac19

# s3: SigV4 verification gaps — unsigned x-amz-* headers take effect, header canonicalisation wrong, presigned path traversal accepted, SigV2 URLs honoured

> _Note: this issue was identified against the code base at commit `5fadb113d3382ef5635d224aef655ee04999ac19`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutObject

## Description
Five net-new root causes in request-signature verification.

Cause 1 of 5: x-amz-* headers that were not signed are honoured.
AWS: a SigV4 request whose SignedHeaders list omits an x-amz-* header that is present on the wire is refused HTTP 403 AccessDenied 'There were headers present in the request which were not signed' and the headers take no effect.
Emulator: answers HTTP 200 and applies the unsigned headers.
Why: an on-path attacker can add or change x-amz-* metadata, storage class, ACL or SSE headers on a signed request; the emulator's signature covers nothing it does not name.
Fix: the SigV4 verification in the request-authentication layer (the signed-headers coverage check).
Traces: s3.unsigned-x-amz-headers-do-not-take-effect.

Cause 2 of 5: a body that differs from the signed payload is refused with the wrong error.
AWS: when the body does not hash to the signed x-amz-content-sha256, the refusal is HTTP 400 XAmzContentSHA256Mismatch 'The provided 'x-amz-content-sha256' header does not match what was computed.' — not a signature error — and nothing is stored.
Emulator: answers 403 SignatureDoesNotMatch 'The request signature we calculated does not match the signature you provided. Check your key and signing method.'
Why: clients retry a SignatureDoesNotMatch as a credential/clock problem; the real cause (a corrupted body) is hidden.
Fix: payload-hash verification in the request-authentication layer, ahead of signature comparison.
Traces: s3.put-object-body-altered-after-signing-rejected-and-nothing-stored, s3.upload-part-body-altered-after-signing-rejected-and-part-not-listed.

Cause 3 of 5: header canonicalisation for signing is wrong in both directions.
AWS: SigV4 canonicalisation trims and folds interior whitespace in header values, so a signature computed over a value that keeps an interior TAB does not match and is refused 403 SignatureDoesNotMatch; conversely a header carrying ISO-8859-1 bytes is signed over the bytes as sent, so a correctly signed request succeeds and the value is stored.
Emulator: accepts the TAB-preserving signature with HTTP 200, and refuses the correctly signed ISO-8859-1 request with 403 SignatureDoesNotMatch.
Fix: the canonical-request builder's header value normalisation.
Traces: s3.signed-header-value-interior-tab-is-folded-for-signing-and-stored, s3.signed-iso-8859-1-header-bytes-are-signed-as-sent-and-stored.

Cause 4 of 5: a presigned URL whose key escapes the signed path is honoured.
AWS: a presigned PUT whose key contains '../' segments climbing above the URL root is refused with a bare HTTP 400 and stores nothing.
Emulator: answers HTTP 200 with an empty body — the write is performed.
Fix: key/path normalisation before signature scope checking in the presigned-request path.
Traces: s3.presigned-key-climbing-above-url-root-rejected.

Cause 5 of 5: a SigV2 presigned URL is served for an SSE-KMS object.
AWS: a SigV2-signed URL for an object encrypted with SSE-KMS is refused HTTP 400 InvalidArgument on the Authorization/query parameter (SSE-KMS requires SigV4).
Emulator: answers HTTP 200 and returns the object body.
Why: a signature scheme AWS refuses for KMS-encrypted data reads the data here.
Fix: the presigned-URL parser's rejection of SigV2 for SSE-KMS objects.
Traces: s3.s3-csv-presigned-sigv2-url-for-an-sse-kms-object-rejected.

## Evidence
PUT carrying unsigned x-amz-* headers: answered 200, expected 403 'AccessDenied' 'There were headers present in the request which were not signed'.
PutObject with the body altered after signing: answered (403, 'SignatureDoesNotMatch', 'The request signature we calculated does not match the signature you provided. Check your key and signing method.'), expected a content-SHA256 mismatch refusal.
Signature computed keeping an interior TAB: answered 200.
PutObject signed over ISO-8859-1 header bytes as sent: answered 403 SignatureDoesNotMatch (with StringToSign echoed), expected 200 and the value stored.
Presigned PUT of 'media/../../../clip.txt': answered 200 with an empty body; expected a bare 400.
SigV2 URL for an SSE-KMS object: answered (200, None, None) with the object body 'Name,Age,City...'; expected 400 InvalidArgument.

## Steps to Reproduce
1. Sign a PutObject with SigV4, then add an x-amz-meta-* (or x-amz-storage-class) header that is not in SignedHeaders and send it.
2. Sign a PutObject, then change one byte of the body before sending; repeat for UploadPart.
3. Send a request whose signature was computed over a header value with an interior TAB; and one correctly signed over ISO-8859-1 header bytes.
4. Presign a PUT and request a key containing '../../..' above the signed root.
5. Build a SigV2 presigned GET for an SSE-KMS object and fetch it.
