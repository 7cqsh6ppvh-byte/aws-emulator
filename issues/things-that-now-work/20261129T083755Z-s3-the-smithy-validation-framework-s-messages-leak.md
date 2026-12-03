Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: s3.get-object-checksum-mode-outside-enum-rejected s3.annotation-read-checksum-mode-outside-enabled-rejected s3.complete-multipart-unknown-checksum-type-rejected s3.copy-object-lowercase-sse-algorithm-rejected-and-writes-no-copy s3.create-bucket-unknown-namespace-rejected s3.create-bucket-unknown-location-constraint-rejected s3.lifecycle-expiration-date-not-in-iso-8601-form-rejected s3.lifecycle-expiration-date-not-iso8601-rejected s3.directory-bucket-delete-objects-last-modified-time-mismatch-entry-rejected s3.directory-bucket-delete-objects-with-a-wrong-size-rejected-for-that-key-only s3.update-object-encryption-without-an-encryption-method-rejected s3.list-multipart-uploads-negative-max-uploads-rejected s3.list-parts-rejects-a-non-numeric-part-number-marker
Issue-Shape-Id: com.amazonaws.s3#AmazonS3
Issue-Key: s3.get-object-checksum-mode-outside-enum-rejected|run#16|AssertionError|assert got == want, f"ChecksumMode {_BOGUS_MODE!r} answered {got!r}, expected {want!r}"
Issue-Key: s3.annotation-read-checksum-mode-outside-enabled-rejected|run#14|AssertionError|assert code == "InvalidRequest", f"checksum mode DISABLED answered {code!r} ({msg!r})"
Issue-Key: s3.complete-multipart-unknown-checksum-type-rejected|run#16|AssertionError|assert got == ("InvalidRequest", "Value for x-amz-checksum-type header is invalid."), (
Issue-Key: s3.copy-object-lowercase-sse-algorithm-rejected-and-writes-no-copy|run#9|AssertionError|assert got == ("InvalidArgument",
Issue-Key: s3.create-bucket-unknown-namespace-rejected|run#7|AssertionError|assert got == (
Issue-Key: s3.create-bucket-unknown-location-constraint-rejected|run#5|AssertionError|assert got == (
Issue-Key: s3.lifecycle-expiration-date-not-in-iso-8601-form-rejected|run#12|AssertionError|assert got == _MALFORMED, f"a month/day/year Date gave {got!r}, expected {_MALFORMED!r}"
Issue-Key: s3.lifecycle-expiration-date-not-iso8601-rejected|run#14|AssertionError|assert refused == (
Issue-Key: s3|DeleteObjects|ValidationException
Issue-Key: s3.update-object-encryption-without-an-encryption-method-rejected|run#17|AssertionError|assert answer == (400, "MalformedXML", _MALFORMED), (
Issue-Key: s3.list-multipart-uploads-negative-max-uploads-rejected|run#15|AssertionError|assert got == (
Issue-Key: s3.list-parts-rejects-a-non-numeric-part-number-marker|run#22|AssertionError|assert refused == (
Issue-Commit: 5fadb113d3382ef5635d224aef655ee04999ac19

# s3: the Smithy validation framework's messages leak instead of S3's own refusals (enums, timestamps, unions, numeric query arguments)

> _Note: this issue was identified against the code base at commit `5fadb113d3382ef5635d224aef655ee04999ac19`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetObject

## Description
Four net-new root causes with one shape: the emulator answers with its generic model-validation text where S3 answers with a documented S3 error. The status code and code are sometimes right, but the message never is, and for timestamps the code itself is a framework code S3 never emits.

Cause 1 of 4: a modeled-enum violation is answered with the constraint-violation sentence.
AWS: an out-of-enum header or body value is refused with the S3 error for that member — e.g. x-amz-checksum-mode other than ENABLED is refused 400 InvalidRequest 'Value for x-amz-checksum-mode header is invalid.'; the other members are refused 400 InvalidArgument/InvalidRequest with the message S3 documents for that member. The fixed text belongs to the error class; the variable part is the member name and the rejected value from the request.
Emulator: answers InvalidArgument with "Value '<value>' at '<member>' failed to satisfy constraint: Member must satisfy enum value set: [<members>]" — the Smithy constraint sentence, with the model's member spelling (checksumMode, checksumType, serverSideEncryption, annotationDirective, bucketNamespace).
Why: no AWS client or test recognises the refusal; the message also exposes the emulator's internal member naming.
Fix: the enum-violation error mapping in the shared request-validation layer, so each member maps to its S3 error and message.
Traces: s3.get-object-checksum-mode-outside-enum-rejected, s3.annotation-read-checksum-mode-outside-enabled-rejected, s3.complete-multipart-unknown-checksum-type-rejected, s3.copy-object-lowercase-sse-algorithm-rejected-and-writes-no-copy, s3.create-bucket-unknown-namespace-rejected, s3.create-bucket-unknown-location-constraint-rejected.

Cause 2 of 4: a timestamp the service must reject (or accept) raises a framework ValidationException.
AWS: a Lifecycle Expiration Date that is not ISO-8601 is refused 400 MalformedXML 'The XML you provided was not well-formed or did not validate against our published schema'; a DeleteObjects entry carrying x-amz-if-match-last-modified-time is parsed and compared, and a mismatch is reported per key as a 412 Precondition Failed entry.
Emulator: answers ('ValidationException', 'invalid timestamp: invalid date-time: Smithy does not support timezone offsets in RFC-3339 date times') — a code S3 never returns, raised by the deserializer before the handler runs, so the whole request fails rather than the one rule/key.
Why: a client gets an unknown error code; worse, a valid conditional DeleteObjects batch is refused outright instead of per key.
Fix: timestamp deserialization for the S3 XML/header timestamp formats and its error mapping (lifecycle Date, DeleteObjects per-entry last-modified preconditions).
Traces: s3.lifecycle-expiration-date-not-in-iso-8601-form-rejected, s3.lifecycle-expiration-date-not-iso8601-rejected, s3.directory-bucket-delete-objects-last-modified-time-mismatch-entry-rejected, s3.directory-bucket-delete-objects-with-a-wrong-size-rejected-for-that-key-only.

Cause 3 of 4: an empty union leaks the framework's union message.
AWS: an UpdateObjectEncryption body whose ObjectEncryption element names no encryption method is refused 400 InvalidRequest with S3's message for a missing encryption method (Smithy: UpdateObjectEncryption models InvalidRequest/400 and ObjectEncryption is a required payload).
Emulator: answers (400, 'ValidationException', "union 'ObjectEncryption' had no member set").
Fix: the UpdateObjectEncryption handler's body validation and its error mapping.
Traces: s3.update-object-encryption-without-an-encryption-method-rejected.

Cause 4 of 4: numeric query-argument refusals carry the wrong wording.
AWS: a negative max-uploads, or a non-numeric part-number-marker, is refused 400 InvalidArgument with S3's argument message naming the argument and the value (ArgumentName/ArgumentValue elements accompany it).
Emulator: answers InvalidArgument with 'Argument max-uploads must be an integer between 0 and 2147483647: -1' / 'Argument part-number-marker must be an integer between 0 and 2147483647: second' — its own sentence shape, with the value appended after a colon.
Fix: the query-argument validation for ListMultipartUploads and ListParts.
Traces: s3.list-multipart-uploads-negative-max-uploads-rejected, s3.list-parts-rejects-a-non-numeric-part-number-marker.

## Evidence
GetObject ChecksumMode 'DISABLED': got ('InvalidArgument', "Value 'DISABLED' at 'checksumMode' failed to satisfy constraint: Member must satisfy enum value set: [ENABLED]"), expected ('InvalidRequest', 'Value for x-amz-checksum-mode header is invalid.').
CompleteMultipartUpload ChecksumType 'PER_PART': got the same constraint sentence for 'checksumType'.
CopyObject ServerSideEncryption 'aes256': got the constraint sentence listing [AES256, aws:fsx, aws:backup, aws:kms, aws:kms:dsse].
CreateBucket BucketNamespace 'regional': got the constraint sentence for 'bucketNamespace'.
Lifecycle Expiration Date in month/day/year form: got ('ValidationException', 'invalid timestamp: invalid date-time: Smithy does not support timezone offsets in RFC-3339 date times'), expected ('MalformedXML', 'The XML you provided was not well-formed or did not validate against our published schema').
DeleteObjects with a per-entry last-modified precondition: same ValidationException for the whole request.
UpdateObjectEncryption with an empty ObjectEncryption: got (400, 'ValidationException', "union 'ObjectEncryption' had no member set").
ListMultipartUploads max-uploads=-1: got 'Argument max-uploads must be an integer between 0 and 2147483647: -1'.

## Steps to Reproduce
1. GetObject with x-amz-checksum-mode: DISABLED; CompleteMultipartUpload with x-amz-checksum-type: PER_PART; CopyObject with x-amz-server-side-encryption: aes256; CreateBucket with an unknown BucketNamespace — read each error message.
2. PutBucketLifecycleConfiguration with Expiration/Date = '12/31/2026'.
3. DeleteObjects against a directory bucket with x-amz-if-match-last-modified-time on one entry.
4. UpdateObjectEncryption with an ObjectEncryption element that sets no member.
5. ListMultipartUploads with max-uploads=-1 and ListParts with part-number-marker=second.
