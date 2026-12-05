Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: s3.copy-object-customer-key-destination-with-server-side-encryption-header-rejected s3.signed-header-value-interior-tab-is-folded-for-signing-and-stored s3.signed-iso-8859-1-header-bytes-are-signed-as-sent-and-stored
Issue-Shape-Id: com.amazonaws.s3#AmazonS3
Issue-Key: s3.copy-object-customer-key-destination-with-server-side-encryption-header-rejected|run#20|AssertionError|assert (code, message) == _CONFLICT, (
Issue-Key: s3.signed-header-value-interior-tab-is-folded-for-signing-and-stored|run#5|AssertionError|assert status == 403, f"a signature keeping the TAB answered {status}: {body[:400]!r}"
Issue-Key: s3.signed-iso-8859-1-header-bytes-are-signed-as-sent-and-stored|run#5|AssertionError|assert status == 403, f"a signature over the UTF-8 form answered {status}: {body[:400]!r}"
Issue-Commit: d544ec30a1291e626a8167bbf3849a479e75a10c

# s3: 3 net-new causes — the SSE-C + x-amz-server-side-encryption CopyObject refusal is reworded, and SigV4 verification accepts a PutObject signature over a canonical request S3 would not have built (interior TAB kept, canonical request hashed as UTF-8)

> _Note: this issue was identified against the code base at commit `d544ec30a1291e626a8167bbf3849a479e75a10c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutObject

## Description
Three net-new root causes in the s3 emulator, all surfaced by behavioral checks the suite lists under `### s3`. None is marked ALREADY FILED or OWNED in the replay report.

Cause 1 of 3: CopyObject that asks for an SSE-C destination AND carries x-amz-server-side-encryption is refused with the wrong error message.
  AWS: Smithy (services/service-com-amazonaws-s3-amazons3/smithy-model/com-amazonaws-s3-amazons3.json) models CopyObject with BOTH SSECustomerAlgorithm (x-amz-server-side-encryption-customer-algorithm) / SSECustomerKey (x-amz-server-side-encryption-customer-key) and ServerSideEncryption (x-amz-server-side-encryption) as input members, and models no InvalidArgument shape for the operation — so the refusal is recorded behavior only. The recording shows HTTP 400 with Code `InvalidArgument` and the message `Server Side Encryption with Customer provided key is incompatible with the encryption method specified`. That whole sentence is FIXED text for this error class: it interpolates nothing from the request or from emulator state.
  Emulator: same HTTP 400 and same Code `InvalidArgument`, but the message is `Requests specifying Server Side Encryption with Customer provided keys must not specify the x-amz-server-side-encryption header.` — a different sentence (and it names the header, which AWS's sentence does not).
  Why: a client that branches on, logs, or asserts the refusal sentence for an incompatible-encryption CopyObject sees text AWS never sends; any SDK/tooling or test that matches S3's documented wording treats the refusal as an unknown InvalidArgument. The code and status are right, so only the human/matchable part is wrong — which is exactly the part callers key SSE-C error handling on.
  Fix: the CopyObject handler's SSE/SSE-C header-combination validation (the place that already detects the SSE-C-plus-SSE conflict and chooses the InvalidArgument message). Note the open issue `20261129T083755Z-s3-server-side-encryption-writes-never-check-the.md` covers the SSE-C refusal code/message for PutObject and CreateMultipartUpload; it does NOT carry this CopyObject check's replay key, so this cause is net-new and must be closed here.
  Traces: s3.copy-object-customer-key-destination-with-server-side-encryption-header-rejected

Cause 2 of 3: a SigV4 PutObject whose signature was computed over a canonical request that KEEPS an interior TAB in a signed header value is accepted (HTTP 200) instead of refused.
  AWS: recorded behavior only for the status/code pairing; the rule is AWS's documented SigV4 canonicalization (Task 1: canonical headers trim leading/trailing whitespace from each value and convert sequential interior whitespace — space and TAB included — to a single space). A signature computed WITHOUT that folding therefore does not match the signature S3 calculates, and the recording shows HTTP 403 with an XML error body whose Code is `SignatureDoesNotMatch` and whose Message is the fixed sentence `The request signature we calculated does not match the signature you provided. Check your key and signing method.` (fixed text; no request- or state-derived values). The refused PUT must store nothing, so a following HeadObject on that key answers 404. The same request signed WITH the folding applied is accepted 200 and stores the header value with the TAB preserved, readable back through HeadObject/GetObject user metadata.
  Emulator: the unfolded-signature PUT answers HTTP 200 with an empty body — the signature mismatch is not detected at all, and the object is created.
  Why: a client relying on AWS's behavior gets no signal that its signer canonicalized header values incorrectly. Code that is wrong against real S3 passes here and then fails in production with 403 SignatureDoesNotMatch; conversely, nothing in the emulator can be used to verify a signer, and a request whose signature does not cover the bytes actually sent is honoured, so the auth boundary is not enforced for S3 writes.
  Fix: the S3 request-authentication component — the SigV4 verifier's canonical-request construction (header-value trim + interior-whitespace folding) and the comparison that must answer 403 SignatureDoesNotMatch when the recomputed signature differs, before the PutObject handler mutates state. Related but NOT covering: open issue `20261028T105230Z-s3-8-net-new-root-causes-in-the.md` (clock-skew and credential-scope checks missing) — it does not carry this check.
  Traces: s3.signed-header-value-interior-tab-is-folded-for-signing-and-stored

Cause 3 of 3: a SigV4 PutObject whose string-to-sign hashes the canonical request as UTF-8 while the header bytes went on the wire as ISO-8859-1 is accepted (HTTP 200) instead of refused.
  AWS: recorded behavior only. S3 hashes the canonical request over the header BYTES as received; when non-ASCII header values (e.g. a Content-Disposition filename and an x-amz-meta-* value carrying ISO-8859-1 bytes) are signed over their UTF-8 re-encoding instead, the signature does not match and the recording shows HTTP 403, Code `SignatureDoesNotMatch`, Message `The request signature we calculated does not match the signature you provided. Check your key and signing method.` (fixed sentence, no interpolation), and the key must not exist afterwards (HeadObject 404). Signed over the bytes as sent, the same PUT is accepted 200, Content-Disposition reads back exactly as sent, and the non-ASCII user-metadata value reads back RFC 2047 encoded as UTF-8.
  Emulator: the UTF-8-signed variant answers HTTP 200 with an empty body; the mismatch is not detected and the object is stored.
  Why: the emulator accepts a signature that does not authenticate the bytes it received, so byte-exactness of header canonicalization is unverifiable against it, and clients whose signers mis-encode non-ASCII header values only discover the 403 against real S3.
  Fix: same component as Cause 2 — the S3 SigV4 verifier must build and hash the canonical request from the received header bytes (not a re-decoded/re-encoded string) and refuse a mismatch with 403 SignatureDoesNotMatch before the write is applied.
  Traces: s3.signed-iso-8859-1-header-bytes-are-signed-as-sent-and-stored

## Evidence
Cause 1 — s3.copy-object-customer-key-destination-with-server-side-encryption-header-rejected [mismatch]:
  AssertionError: SSE-C with an SSE header was refused with ('InvalidArgument', 'Requests specifying Server Side Encryption with Customer provided keys must not specify the x-amz-server-side-encryption header.'), expected ('InvalidArgument', 'Server Side Encryption with Customer provided key is incompatible with the encryption method specified')
  Expected: HTTP 400, Code InvalidArgument, Message 'Server Side Encryption with Customer provided key is incompatible with the encryption method specified'.
  Actual:   HTTP 400, Code InvalidArgument, Message 'Requests specifying Server Side Encryption with Customer provided keys must not specify the x-amz-server-side-encryption header.'

Cause 2 — s3.signed-header-value-interior-tab-is-folded-for-signing-and-stored [mismatch]:
  AssertionError: a signature keeping the TAB answered 200: b''
  Expected: HTTP 403 with XML body Code=SignatureDoesNotMatch, Message='The request signature we calculated does not match the signature you provided. Check your key and signing method.', and HeadObject on the key answering 404 Not Found.
  Actual:   HTTP 200 with an empty body; the object was created by a request whose signature does not match S3's canonicalization.

Cause 3 — s3.signed-iso-8859-1-header-bytes-are-signed-as-sent-and-stored [mismatch]:
  AssertionError: a signature over the UTF-8 form answered 200: b''
  Expected: HTTP 403 with XML body Code=SignatureDoesNotMatch, Message='The request signature we calculated does not match the signature you provided. Check your key and signing method.', and HeadObject on the key answering 404 Not Found.
  Actual:   HTTP 200 with an empty body; the object was stored.

## Steps to Reproduce
Cause 1:
1. CreateBucket in the run's region; PutBucketEncryption with Rules=[{ApplyServerSideEncryptionByDefault:{SSEAlgorithm:AES256}, BlockedEncryptionTypes:{EncryptionType:[NONE]}}].
2. PutObject a small body at src/original.txt.
3. CopyObject to dst/accepted.txt with SSECustomerAlgorithm=AES256 + a 32-byte SSECustomerKey — succeeds, HeadObject/GetObject with the same key return the bytes.
4. CopyObject to dst/refused.txt with the SAME SSE-C headers AND ServerSideEncryption=AES256. Observe the refusal's Code and Message: expected HTTP 400 InvalidArgument 'Server Side Encryption with Customer provided key is incompatible with the encryption method specified'; the emulator returns the 'must not specify the x-amz-server-side-encryption header.' sentence instead.

Cause 2:
1. CreateBucket in the run's region.
2. Hand-sign a SigV4 PUT of /{bucket}/notes/kept.txt carrying Content-Type: text/plain and x-amz-meta-label: "alpha<TAB>beta", building the canonical request with each signed header value only .strip()ed (interior TAB KEPT, i.e. not folded to one space).
3. Send it. Expected HTTP 403 SignatureDoesNotMatch and no object; the emulator answers HTTP 200 and stores the object.
4. Re-sign the same request with interior whitespace runs folded to a single space — accepted 200, and HeadObject/GetObject report Metadata {label: 'alpha<TAB>beta'}.

Cause 3:
1. CreateBucket in the run's region.
2. Hand-sign a SigV4 PUT of /{bucket}/docs/utf8.pdf carrying Content-Type: application/pdf, Content-Disposition: attachment; filename="résumé.pdf" and x-amz-meta-author: José Núñez, writing the header values on the wire as ISO-8859-1 bytes but hashing the canonical request encoded as UTF-8.
3. Send it. Expected HTTP 403 SignatureDoesNotMatch and HeadObject 404; the emulator answers HTTP 200 and stores the object.
4. Re-sign hashing the canonical request as the latin-1 bytes actually sent — accepted 200, Content-Disposition reads back as sent and the metadata value reads back RFC 2047 encoded ('=?UTF-8?Q?Jos=C3=A9_N=C3=BA=C3=B1ez?=').
