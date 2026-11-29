Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: s3.browser-form-post-sent-url-encoded-rejected s3.post-object-url-encoded-form-rejected-and-stores-nothing s3.post-object-requires-valid-policy-signature s3.post-object-without-x-amz-date-rejected s3.post-object-rejects-wrong-key-and-stripped-algorithm s3.post-form-with-two-file-parts-rejected s3.post-object-form-without-or-with-two-files-rejected s3.post-object-file-one-byte-under-the-policy-minimum-rejected s3.presigned-post-below-content-length-range-minimum-rejected s3.post-form-fields-before-the-file-over-20-kb-rejected
Issue-Shape-Id: com.amazonaws.s3#AmazonS3
Issue-Key: s3.browser-form-post-sent-url-encoded-rejected|run#19|AssertionError|assert (status, error) == (
Issue-Key: s3.post-object-url-encoded-form-rejected-and-stores-nothing|run#18|AssertionError|assert status == 405, f"the url-encoded form must be refused with 405; got {status} {raw[:300]!r}"
Issue-Key: s3.post-object-requires-valid-policy-signature|_assert_refused#6|AssertionError|assert (status, got) == (403, expected), (
Issue-Key: s3.post-object-without-x-amz-date-rejected|run#15|AssertionError|assert observed[variant] == want, (
Issue-Key: s3.post-object-rejects-wrong-key-and-stripped-algorithm|_assert_refused#9|AssertionError|assert (status, got_code, got_message) == (want_status, code, message), (
Issue-Key: s3.post-form-with-two-file-parts-rejected|run#15|AssertionError|assert code == "InvalidArgument", f"code was {code!r} ({message!r})"
Issue-Key: s3.post-object-form-without-or-with-two-files-rejected|run#12|AssertionError|assert got == want, f"a form with no file part answered {got!r}, expected {want!r}"
Issue-Key: s3.post-object-file-one-byte-under-the-policy-minimum-rejected|run#21|AssertionError|assert got == want, f"an under-minimum upload answered {got!r}, expected {want!r}"
Issue-Key: s3.presigned-post-below-content-length-range-minimum-rejected|run#16|AssertionError|assert got == ("EntityTooSmall", "Your proposed upload is smaller than the minimum allowed size"), (
Issue-Key: s3.post-form-fields-before-the-file-over-20-kb-rejected|run#18|AssertionError|assert status == 400, f"a form with {pre} pre-file bytes answered {status}: {payload[:300]!r}"
Issue-Commit: 5fadb113d3382ef5635d224aef655ee04999ac19

# s3: browser POST uploads — url-encoded forms answered 501, policy/signature not enforced, and refusal codes/messages wrong

> _Note: this issue was identified against the code base at commit `5fadb113d3382ef5635d224aef655ee04999ac19`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PostObject

## Description
Six net-new root causes in the browser form-POST (POST Object) path. An open issue (20261117T213222Z-s3-3-net-new-browser-edge-refusal-causes.md) covers CORS-header behaviour on presigned requests; it does not carry these POST checks.

Cause 1 of 6: a POST whose body is not multipart/form-data is answered 501 NotImplemented.
AWS: POST / on a bucket with Content-Type application/x-www-form-urlencoded is refused HTTP 405 MethodNotAllowed (the bucket POST endpoint accepts only multipart/form-data); nothing is stored.
Emulator: answers HTTP 501 with code NotImplemented and the message 'operation POST /<bucket> is not implemented in this emulator'.
Why: 501 tells a client the service lacks the operation; a browser or SDK that distinguishes 405 from 501 retries or reports the wrong failure, and the message names the emulator.
Fix: the bucket-level POST route's content-type handling in the POST Object handler.
Traces: s3.browser-form-post-sent-url-encoded-rejected, s3.post-object-url-encoded-form-rejected-and-stores-nothing.

Cause 2 of 6: a form POST with no policy/signature, or with no X-Amz-Date, is accepted.
AWS: a POST form that carries no policy and no signature is refused HTTP 403 AccessDenied 'Access Denied'; a form with no X-Amz-Date field is refused HTTP 400 InvalidArgument "Bucket POST must contain a field named 'X-Amz-Date'.  If it is specified, please check the order of the fields."
Emulator: both are accepted — 204 and 201 respectively — and the object is stored.
Why: anyone can upload to any bucket through the POST endpoint without credentials; the policy is not a gate at all.
Fix: the POST Object handler's policy/signature verification and required-field checks.
Traces: s3.post-object-requires-valid-policy-signature, s3.post-object-without-x-amz-date-rejected.

Cause 3 of 6: a POST naming an unknown access key is answered as a policy-condition failure.
AWS: an x-amz-credential whose access key does not exist is refused HTTP 403 InvalidAccessKeyId 'The AWS Access Key Id you provided does not exist in our records.'
Emulator: answers 403 AccessDenied 'Invalid according to Policy: Policy Condition failed: ["eq", "$x-amz-credential", "<credential>"]' — the credential is compared as a policy condition instead of being resolved.
Fix: credential resolution before policy evaluation in the POST Object handler.
Traces: s3.post-object-rejects-wrong-key-and-stripped-algorithm.

Cause 4 of 6: the file-part count refusal uses the wrong code/message.
AWS: a form with no file part, or with two, is refused HTTP 400 InvalidArgument 'POST requires exactly one file upload per request.'
Emulator: answers code IncorrectNumberOfFilesInPostRequest with that same message.
Fix: the error code chosen by the POST Object handler's file-part check.
Traces: s3.post-form-with-two-file-parts-rejected, s3.post-object-form-without-or-with-two-files-rejected.

Cause 5 of 6: the EntityTooSmall message is reworded.
AWS: an upload below the policy's content-length-range minimum is refused HTTP 400 EntityTooSmall 'Your proposed upload is smaller than the minimum allowed size' (fixed text).
Emulator: answers 'Your proposed upload is smaller than the minimum allowed object size.'
Fix: the EntityTooSmall message in the POST Object and presigned-POST paths.
Traces: s3.post-object-file-one-byte-under-the-policy-minimum-rejected, s3.presigned-post-below-content-length-range-minimum-rejected.

Cause 6 of 6: the 20 KB limit on fields before the file part is not enforced.
AWS: a form whose fields before the file part exceed 20 KB is refused HTTP 400 (MaxPostPreDataLengthExceededError); nothing is stored.
Emulator: answers 204 and stores the object.
Fix: the POST Object handler's pre-file field accounting.
Traces: s3.post-form-fields-before-the-file-over-20-kb-rejected.

## Evidence
url-encoded form POST: got 501 b'<Error><Code>NotImplemented</Code><Message>operation POST /<bucket> is not implemented in this emulator</Message>...', expected 405.
POST with no policy/signature: answered 204 (None, None), expected 403 ('AccessDenied', 'Access Denied').
POST with no X-Amz-Date field: answered 201, expected (400, ('InvalidArgument', "Bucket POST must contain a field named 'X-Amz-Date'.  If it is specified, please check the order of the fields.")).
POST naming an unknown key: got 403 'AccessDenied' 'Invalid according to Policy: Policy Condition failed: ["eq", "$x-amz-credential", ...]', expected 403 'InvalidAccessKeyId' 'The AWS Access Key Id you provided does not exist in our records.'
Two file parts: got code 'IncorrectNumberOfFilesInPostRequest', expected 'InvalidArgument' with the same message.
Under-minimum upload: got (400, 'EntityTooSmall', 'Your proposed upload is smaller than the minimum allowed object size.'), expected 'Your proposed upload is smaller than the minimum allowed size'.
20481 pre-file bytes: answered 204.

## Steps to Reproduce
1. POST to the bucket endpoint with Content-Type application/x-www-form-urlencoded — observe 501 NotImplemented.
2. POST a multipart form with a file part and no policy/signature fields; then one with every field except X-Amz-Date.
3. POST a signed form whose x-amz-credential names a non-existent access key.
4. POST a form with zero file parts and one with two.
5. POST a file one byte under the policy's content-length-range minimum.
6. POST a form with >20 KB of fields before the file part.
