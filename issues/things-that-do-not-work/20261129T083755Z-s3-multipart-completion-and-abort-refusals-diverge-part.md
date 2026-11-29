Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: s3.complete-multipart-part-entry-without-etag-rejected s3.complete-multipart-part-entry-without-part-number-rejected s3.complete-multipart-upload-copied-part-without-etag-rejected s3.complete-multipart-without-a-request-body-rejected s3.complete-multipart-upload-mpu-object-size-mismatch-rejected s3.complete-multipart-upload-with-a-mismatched-mpu-object-size-rejected s3.complete-multipart-with-an-mpu-object-size-one-byte-over-rejected s3.complete-multipart-upload-sha512-undeclared-at-create-rejected s3.complete-multipart-upload-location-names-the-assembled-object s3.complete-multipart-part-subset-discards-the-omitted-part s3.part-number-reads-of-a-sparsely-numbered-multipart-object s3.part-number-get-of-a-full-object-crc32-upload-returns-no-checksum s3.abort-multipart-upload-empty-key-rejected s3.abort-multipart-upload-initiated-time-mismatch-rejected
Issue-Shape-Id: com.amazonaws.s3#AmazonS3
Issue-Key: s3.complete-multipart-part-entry-without-etag-rejected|run#16|AssertionError|assert got == ("MalformedXML", _SCHEMA_MESSAGE, 400), (
Issue-Key: s3.complete-multipart-part-entry-without-part-number-rejected|run#16|AssertionError|assert refused == ("MalformedXML", _NOT_SCHEMA_VALID, 400), (
Issue-Key: s3.complete-multipart-upload-copied-part-without-etag-rejected|run#14|AssertionError|assert got == ("MalformedXML", _MALFORMED), (
Issue-Key: s3.complete-multipart-without-a-request-body-rejected|run#15|AssertionError|assert result == ("InvalidRequest", _NEEDS_A_PART, 400), (
Issue-Key: s3.complete-multipart-upload-mpu-object-size-mismatch-rejected|run#15|AssertionError|assert got == (
Issue-Key: s3.complete-multipart-upload-with-a-mismatched-mpu-object-size-rejected|run#16|AssertionError|assert got == want, f"MpuObjectSize one over the parts' total: expected {want!r}, got {got!r}"
Issue-Key: s3.complete-multipart-with-an-mpu-object-size-one-byte-over-rejected|run#19|AssertionError|assert got == want, f"a declared size one byte over the parts' total gave {got!r}, expected {want!r}"
Issue-Key: s3.complete-multipart-upload-sha512-undeclared-at-create-rejected|run#20|AssertionError|assert got == want, f"CompleteMultipartUpload with an undeclared SHA512: expected {want!r}, got {got!r}"
Issue-Key: s3.complete-multipart-upload-location-names-the-assembled-object|run#16|AssertionError|assert problem is None, f"Location {location!r} does not name the object: {problem}"
Issue-Key: s3|GetObject|InvalidPartNumber
Issue-Key: s3|HeadObject|416
Issue-Key: s3.part-number-get-of-a-full-object-crc32-upload-returns-no-checksum|run#23|AssertionError|assert sums == {}, f"GET PartNumber=2 returned checksum fields {sums!r}; expected none"
Issue-Key: s3.abort-multipart-upload-empty-key-rejected|run#12|AssertionError|assert got == ("InvalidRequest", "A key must be specified"), (
Issue-Key: s3.abort-multipart-upload-initiated-time-mismatch-rejected|run#12|AssertionError|assert got == ("PreconditionFailed", _NOT_HELD), (
Issue-Commit: 5fadb113d3382ef5635d224aef655ee04999ac19

# s3: multipart completion and abort refusals diverge (part-list schema, MpuObjectSize, checksum type, Location, part-number reads, empty key)

> _Note: this issue was identified against the code base at commit `5fadb113d3382ef5635d224aef655ee04999ac19`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CompleteMultipartUpload

## Description
Seven net-new root causes in the general-purpose multipart surface.

Cause 1 of 7: a part entry missing ETag or PartNumber is answered InvalidPart instead of MalformedXML.
AWS: the CompleteMultipartUpload payload must validate against S3's schema, so a Part element with no ETag, no PartNumber, or a copied part with no ETag is refused HTTP 400 MalformedXML 'The XML you provided was not well-formed or did not validate against our published schema'.
Emulator: answers 400 InvalidPart "One or more of the specified parts could not be found.  The part may not have been uploaded, or the specified entity tag may not match the part's entity tag." — a lookup failure instead of a schema refusal (note also the doubled space and the 'may' wording, where S3 writes 'might').
Fix: the CompleteMultipartUpload handler's payload validation, before part lookup.
Traces: s3.complete-multipart-part-entry-without-etag-rejected, s3.complete-multipart-part-entry-without-part-number-rejected, s3.complete-multipart-upload-copied-part-without-etag-rejected.

Cause 2 of 7: a completion with no part list is answered MalformedXML instead of InvalidRequest.
AWS: a completion whose body carries no Part is refused HTTP 400 InvalidRequest 'You must specify at least one part'.
Emulator: answers ('MalformedXML', 'The XML you provided was not well-formed or did not validate against our published schema', 400).
Fix: the empty-part-list branch of the same handler.
Traces: s3.complete-multipart-without-a-request-body-rejected.

Cause 3 of 7: an x-amz-mp-object-size mismatch is answered with a generic message.
AWS: refused HTTP 400 InvalidRequest "The provided 'x-amz-mp-object-size' header value <declared> does not match what was computed: <computed>" — fixed text with the declared and computed byte counts from the request and the parts.
Emulator: answers InvalidRequest "A parameter or header in your request isn't valid. For details, see the description of this API operation."
Fix: the MpuObjectSize check's message.
Traces: s3.complete-multipart-upload-mpu-object-size-mismatch-rejected, s3.complete-multipart-upload-with-a-mismatched-mpu-object-size-rejected, s3.complete-multipart-with-an-mpu-object-size-one-byte-over-rejected.

Cause 4 of 7: a checksum not declared at CreateMultipartUpload is answered BadDigest.
AWS: refused HTTP 400 InvalidRequest 'Checksum Type mismatch occurred, expected checksum Type: null, actual checksum Type: sha512' — the completion names a checksum type the upload was not created with.
Emulator: answers ('BadDigest', 'The sha512 you specified did not match the calculated checksum.', 400), reporting a digest mismatch that did not happen.
Fix: the checksum-type reconciliation in CompleteMultipartUpload.
Traces: s3.complete-multipart-upload-sha512-undeclared-at-create-rejected.

Cause 5 of 7: the Location of the assembled object is not the object's URL.
AWS: Location is the object's URL with the key percent-encoded segment by segment (e.g. .../archive%2Ftwo+parts%2Fassembled.bin form expected by the recording).
Emulator: returns 'https://<host>/<bucket>/archive/two%20parts/assembled.bin' — the key is not encoded the way S3 encodes it, so a client that parses Location cannot recover the key.
Fix: the Location serializer in the CompleteMultipartUpload response.
Traces: s3.complete-multipart-upload-location-names-the-assembled-object.

Cause 6 of 7: part-number reads of an assembled object are wrong.
AWS: completing with a subset of parts discards the omitted part, and a later GetObject/HeadObject with PartNumber addresses the parts of the assembled object (a sparsely numbered object answers its parts; a FULL_OBJECT upload returns no per-part checksum).
Emulator: GetObject with PartNumber raises InvalidPartNumber 'The requested partnumber is not satisfiable', HeadObject answers 416 Requested Range Not Satisfiable, and a FULL_OBJECT upload returns ChecksumCRC32/ChecksumType on a part read.
Fix: the PartNumber branch of GetObject/HeadObject and the part bookkeeping written at completion.
Traces: s3.complete-multipart-part-subset-discards-the-omitted-part, s3.part-number-reads-of-a-sparsely-numbered-multipart-object, s3.part-number-get-of-a-full-object-crc32-upload-returns-no-checksum.

Cause 7 of 7: AbortMultipartUpload with an empty key answers BucketNotEmpty, and IfMatchInitiatedTime is a scaffold.
AWS: Smithy: AbortMultipartUpload.Key has @length min 1, so an empty key is refused HTTP 400 InvalidRequest 'A key must be specified' and the upload keeps its parts; an IfMatchInitiatedTime that does not match is refused 412 PreconditionFailed 'At least one of the pre-conditions you specified did not hold'.
Emulator: the empty key is answered ('BucketNotEmpty', 'The bucket you tried to delete is not empty') — the request is routed to DeleteBucket — and the conditional abort answers 501 NotImplemented 'operation AbortMultipartUpload with IfMatchInitiatedTime is scaffolded but not implemented in this emulator'.
Why: an empty-key abort is mis-routed to a bucket delete, which is a different operation entirely.
Fix: the request router's empty-key handling for DELETE /{Bucket}/{Key+} and the IfMatchInitiatedTime branch of the abort handler.
Traces: s3.abort-multipart-upload-empty-key-rejected, s3.abort-multipart-upload-initiated-time-mismatch-rejected.

## Evidence
Part entry without ETag: got ('InvalidPart', "One or more of the specified parts could not be found.  The part may not have been uploaded, or the specified entity tag may not match the part's entity tag.", 400), expected MalformedXML/400 with the schema message.
No part list: got ('MalformedXML', ..., 400), expected ('InvalidRequest', 'You must specify at least one part', 400).
MpuObjectSize one byte over: got InvalidRequest "A parameter or header in your request isn't valid...", expected InvalidRequest "The provided 'x-amz-mp-object-size' header value 5244418 does not match what was computed: 5244417".
Undeclared SHA512: got ('BadDigest', 'The sha512 you specified did not match the calculated checksum.', 400), expected ('InvalidRequest', 'Checksum Type mismatch occurred, expected checksum Type: null, actual checksum Type: sha512', 400).
Location: 'https://<host>/<bucket>/archive/two%20parts/assembled.bin' has no run of segments matching '/archive%2Ftwo\\+parts%2Fassembled\\.bin'.
GetObject PartNumber after a subset completion: InvalidPartNumber 'The requested partnumber is not satisfiable'; HeadObject: 416 'Requested Range Not Satisfiable'.
Abort with an empty key: got ('BucketNotEmpty', 'The bucket you tried to delete is not empty'), expected ('InvalidRequest', 'A key must be specified').

## Steps to Reproduce
1. Start an upload, upload two parts, then complete with a Part element missing ETag, and again missing PartNumber.
2. Complete with an empty MultipartUpload body.
3. Complete with x-amz-mp-object-size one byte over the parts' total.
4. Create an upload without a checksum algorithm and complete with x-amz-checksum-sha512.
5. Complete an upload for key 'archive/two parts/assembled.bin' and inspect Location.
6. Complete with a subset of parts, then GetObject/HeadObject with PartNumber.
7. AbortMultipartUpload with Key='' (parameter validation disabled), and with x-amz-if-match-initiated-time one hour off.
