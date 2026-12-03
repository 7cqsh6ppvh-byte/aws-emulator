Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: s3.create-bucket-unknown-namespace-rejected s3.delete-objects-conditional-etag-mismatch-survives s3.signed-iso-8859-1-header-bytes-are-signed-as-sent-and-stored
Issue-Shape-Id: com.amazonaws.s3#AmazonS3
Issue-Key: s3.create-bucket-unknown-namespace-rejected|run#7|AssertionError|assert got == (
Issue-Key: s3.delete-objects-conditional-etag-mismatch-survives|run#11|AssertionError|assert errors == want_errors, f"expected {want_errors!r}, got {errors!r}"
Issue-Key: s3.signed-iso-8859-1-header-bytes-are-signed-as-sent-and-stored|run#11|AssertionError|assert status == 200, f"the PutObject signed over the sent bytes answered {status}: {body[:400]!r}"
Issue-Commit: 02684c8ea2dc063947b518bde616b31ef7fb83ff

# s3: 3 net-new causes — the invalid x-amz-bucket-namespace refusal is emulator prose, a DeleteObjects per-key error Code carries the HTTP status line, and a SigV4 signature over ISO-8859-1 header bytes is refused

> _Note: this issue was identified against the code base at commit `02684c8ea2dc063947b518bde616b31ef7fb83ff`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateBucket / DeleteObjects / PutObject

## Description
Three independent S3 defects, each grounded in its own failing behavioral check. Three causes must be closed before this issue is submitted.

Cause 1 of 3: CreateBucket refuses an out-of-enum x-amz-bucket-namespace with the wrong error code and an emulator-authored sentence. Failing check: s3.create-bucket-unknown-namespace-rejected.
AWS: Smithy (com.amazonaws.s3): CreateBucket input member BucketNamespace is bound to the header x-amz-bucket-namespace and targets enum com.amazonaws.s3#BucketNamespace, whose only values are `account-regional` and `global`. Recorded behavior: a header value outside that enum is refused 400 with error code `InvalidNamespaceHeader` and the message "The x-amz-bucket-namespace header value <value> is not valid. Only account-regional or global is supported." — the fixed text is "The x-amz-bucket-namespace header value " … " is not valid. Only account-regional or global is supported.", and the single variable part is the rejected header value taken verbatim from the request (the recording's `regional` only fills that slot). No bucket is created: a following HeadBucket is refused 404.
Emulator: refuses with code `InvalidArgument` and message "Invalid x-amz-bucket-namespace header: <value>" — a different error code and a sentence AWS never writes.
Why: a client that branches on `InvalidNamespaceHeader` (or that surfaces the AWS sentence to an operator) sees a generic `InvalidArgument` and cannot tell an unsupported namespace from any other bad argument; retry/validation logic keyed on the code takes the wrong branch.
Fix: the CreateBucket handler's BucketNamespace header validation and its error mapping — emit the modelled refusal code and AWS's sentence, templating only the request's header value.

Cause 2 of 3: the DeleteObjects per-key <Error><Code> is an HTTP status line instead of an S3 error code. Failing check: s3.delete-objects-conditional-etag-mismatch-survives.
AWS: Smithy: DeleteObjects output member Errors is a flattened list of com.amazonaws.s3#Error, whose Code member is documented as "a string that uniquely identifies an error condition … meant to be read and understood by programs that detect and handle errors by type" and is drawn from the S3 error-code list — never an HTTP status line. Recorded behavior: in a batch DeleteObjects each ObjectIdentifier's ETag precondition is evaluated independently; the matching entry lands in <Deleted> and the object is gone, while the mismatching entry lands in <Errors> with Key = that key, Code = `PreconditionFailed` and Message = "At least one of the pre-conditions you specified did not hold" (fixed text, no variable part), and that object survives with its ETag unchanged.
Emulator: the Deleted list, the deletion and the survivor are all correct, but the error entry is serialized as Code = "412 Precondition Failed" (the HTTP status code plus its reason phrase) with the right Message.
Why: every client, SDK and retry policy dispatches on Error.Code; "412 Precondition Failed" matches no S3 error code, so a per-key precondition failure is seen as an unknown error and conditional-batch-delete callers cannot distinguish it from a transport fault.
Fix: the DeleteObjects handler's per-entry error serializer — map the precondition failure to the S3 error code `PreconditionFailed`, not to the status line.

Cause 3 of 3: a SigV4 signature computed over ISO-8859-1 header bytes as sent is refused, so non-ASCII header values can never be signed. Failing check: s3.signed-iso-8859-1-header-bytes-are-signed-as-sent-and-stored.
AWS: recorded behavior only (SigV4 canonicalisation). Header values travel on the wire as the raw bytes the client wrote; S3 builds the canonical request over those bytes as received. A PutObject carrying non-ASCII Content-Disposition and x-amz-meta-* values as ISO-8859-1 bytes and signed over exactly those bytes is accepted with HTTP 200, stores the object, and reads back Content-Disposition byte-for-byte as sent with the non-ASCII x-amz-meta value RFC 2047 encoded as UTF-8. The same request whose signature is computed over the UTF-8 re-encoding of those values is refused 403 with code `SignatureDoesNotMatch` and message "The request signature we calculated does not match the signature you provided. Check your key and signing method."
Emulator: refuses BOTH forms. The UTF-8-signed variant is correctly refused 403 SignatureDoesNotMatch, but the correctly signed request — signed over the bytes actually sent — is also answered 403 `SignatureDoesNotMatch` with that same message, so the object is never stored and the Content-Disposition / metadata read-back is never reached. Hypothesis: the request path decodes incoming header bytes and re-encodes them as UTF-8 before hashing the canonical request, so the canonical-request digest differs from the one the client computed over the sent bytes.
Why: no client can successfully sign a request that carries a non-ASCII header value (Content-Disposition filenames, x-amz-meta-* author/title fields). Every such upload is refused as a signature failure, which also sends SDKs down a credential-error path rather than reporting a real problem.
Fix: the SigV4 request verifier's canonical-request construction — hash the header values as the raw bytes received, without a UTF-8 round-trip.

## Evidence
Cause 1 — s3.create-bucket-unknown-namespace-rejected
  Expected: ('InvalidNamespaceHeader', 'The x-amz-bucket-namespace header value regional is not valid. Only account-regional or global is supported.')
  Actual:   ('InvalidArgument', 'Invalid x-amz-bucket-namespace header: regional')
  (AssertionError: "BucketNamespace 'regional' was refused with ('InvalidArgument', 'Invalid x-amz-bucket-namespace header: regional')")

Cause 2 — s3.delete-objects-conditional-etag-mismatch-survives
  Expected Errors: [{'Key': 'mismatch.txt', 'Code': 'PreconditionFailed', 'Message': 'At least one of the pre-conditions you specified did not hold'}]
  Actual Errors:   [{'Key': 'mismatch.txt', 'Code': '412 Precondition Failed', 'Message': 'At least one of the pre-conditions you specified did not hold'}]
  (Key names and the ETag value are the check's own fixtures; the requirement is the Code string.)

Cause 3 — s3.signed-iso-8859-1-header-bytes-are-signed-as-sent-and-stored
  Expected: PutObject signed over the sent ISO-8859-1 header bytes -> HTTP 200; HeadObject/GetObject return Content-Disposition 'attachment; filename="résumé.pdf"' and Metadata {'author': '=?UTF-8?Q?Jos=C3=A9_N=C3=BA=C3=B1ez?='}
  Actual:   HTTP 403 <Error><Code>SignatureDoesNotMatch</Code><Message>The request signature we calculated does not match the signature you provided. Check your key and signing method.</Message>...
  (AssertionError: "the PutObject signed over the sent bytes answered 403". The access key id, StringToSign digest and date in the recorded body are per-run values, not requirements.)

## Steps to Reproduce
1. Build and boot the emulator, then replay the behavioral suite.
2. Cause 1: CreateBucket with x-amz-bucket-namespace: regional (BucketNamespace='regional') on an otherwise valid create; observe the refusal code/message, then HeadBucket to confirm nothing was created. Replay check s3.create-bucket-unknown-namespace-rejected.
3. Cause 2: PutObject two keys, then POST /{Bucket}?delete with Delete.Objects = [{Key: match, ETag: <its ETag>}, {Key: mismatch, ETag: '"deadbeefdeadbeefdeadbeefdeadbeef"'}]; read the <Errors><Error><Code> element. Replay check s3.delete-objects-conditional-etag-mismatch-survives.
4. Cause 3: hand-sign a PutObject whose Content-Disposition and x-amz-meta-author carry non-ASCII characters, putting the values on the wire as ISO-8859-1 bytes and hashing the canonical request over those same bytes; observe HTTP 403 SignatureDoesNotMatch instead of 200. Replay check s3.signed-iso-8859-1-header-bytes-are-signed-as-sent-and-stored.
