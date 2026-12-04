Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: s3.annotation-delete-by-invalid-character-name-rejected s3.annotation-get-and-delete-with-empty-name-rejected s3.put-object-annotation-empty-name-rejected s3.annotation-name-with-non-decimal-number-rejected s3.annotation-names-reserved-prefix-any-case-and-byte-length-rejected s3.object-annotation-empty-payload-rejected s3.object-annotation-payload-over-one-mib-rejected s3.object-annotation-invalid-utf8-payload-rejected s3.put-object-annotation-invalid-utf8-payload-rejected s3.annotation-put-rejected-for-a-payload-that-is-not-utf8 s3.annotation-on-sse-c-object-rejected s3.put-object-annotation-on-sse-c-object-rejected s3.put-object-annotation-on-delete-marker-version-rejected s3.annotation-stale-if-match-rejected-before-the-annotation-name-is-resolved s3.copy-object-unknown-annotation-directive-rejected s3.copy-annotated-object-into-directory-bucket-rejected-unless-excluded s3.copy-object-into-a-directory-bucket-with-the-copy-annotation-directive-rejected s3.copy-object-onto-itself-changing-only-the-annotation-directive-rejected s3.annotation-table-disable-with-encryption-rejected s3.metadata-annotation-table-update-unknown-state-rejected s3.directory-bucket-object-annotations-rejected
Issue-Shape-Id: com.amazonaws.s3#AmazonS3
Issue-Key: s3.annotation-delete-by-invalid-character-name-rejected|run#10|AssertionError|assert got == _BAD_CHARS, f"DeleteObjectAnnotation of {bad!r} answered {got!r}, expected {_BAD_CHARS!r}"
Issue-Key: s3.annotation-get-and-delete-with-empty-name-rejected|run#11|AssertionError|assert got == _NAME_REQUIRED, f"GetObjectAnnotation with an empty name answered {got!r}"
Issue-Key: s3.put-object-annotation-empty-name-rejected|run#12|AssertionError|assert got == (*_NAME_REQUIRED, 400), (
Issue-Key: s3.annotation-name-with-non-decimal-number-rejected|_refusal#9|AssertionError|raise AssertionError(f"the call was expected to be refused but returned {result!r}")
Issue-Key: s3.annotation-names-reserved-prefix-any-case-and-byte-length-rejected|run#23|AssertionError|assert sizes == ("514", "512"), f"the refusal reported Size/MaxSizeAllowed {sizes!r}, not bytes"
Issue-Key: s3.object-annotation-empty-payload-rejected|run#12|AssertionError|assert fresh == _EMPTY_REFUSED, f"empty payload on a new name: expected {_EMPTY_REFUSED!r}, got {fresh!r}"
Issue-Key: s3.object-annotation-payload-over-one-mib-rejected|run#15|AssertionError|assert fresh == _OVERSIZE_REFUSED, (
Issue-Key: s3.object-annotation-invalid-utf8-payload-rejected|run#11|AssertionError|assert got == _NOT_UTF8, f"invalid UTF-8 payload: expected {_NOT_UTF8!r}, got {got!r}"
Issue-Key: s3.put-object-annotation-invalid-utf8-payload-rejected|run#17|AssertionError|assert message == _REFUSED_MESSAGE, f"UnsupportedMediaType carried message {message!r}"
Issue-Key: s3.annotation-put-rejected-for-a-payload-that-is-not-utf8|run#9|AssertionError|assert got == (415, "UnsupportedMediaType",
Issue-Key: s3.annotation-on-sse-c-object-rejected|_refusal#17|AssertionError|raise AssertionError(f"expected the annotation to be refused, but it was stored: {result!r}")
Issue-Key: s3.put-object-annotation-on-sse-c-object-rejected|_refusal#21|AssertionError|raise AssertionError(f"the call was expected to be refused but returned {result!r}")
Issue-Key: s3.put-object-annotation-on-delete-marker-version-rejected|run#15|AssertionError|assert got == _MARKER_REFUSAL, (
Issue-Key: s3|DeleteObjectAnnotation|NoSuchAnnotation
Issue-Key: s3.copy-object-unknown-annotation-directive-rejected|run#17|AssertionError|assert message == _REFUSED_MESSAGE, f"InvalidArgument carried message {message!r}"
Issue-Key: s3.copy-annotated-object-into-directory-bucket-rejected-unless-excluded|_refusal#18|AssertionError|raise AssertionError(f"the copy was expected to be refused but returned {out!r}")
Issue-Key: s3.copy-object-into-a-directory-bucket-with-the-copy-annotation-directive-rejected|_refused#20|AssertionError|raise AssertionError(f"S3 accepted a request it should refuse: {answer!r}")
Issue-Key: s3.copy-object-onto-itself-changing-only-the-annotation-directive-rejected|_refused#13|AssertionError|raise AssertionError(f"S3 accepted a request it should refuse: {answer!r}")
Issue-Key: s3.annotation-table-disable-with-encryption-rejected|_refusal#16|AssertionError|raise AssertionError(f"the call was accepted, answering {out!r}")
Issue-Key: s3.metadata-annotation-table-update-unknown-state-rejected|run#7|AssertionError|assert bad == _BAD_STATE, f"ConfigurationState PAUSED gave {bad!r}, expected {_BAD_STATE!r}"
Issue-Key: s3.directory-bucket-object-annotations-rejected|_refusal#21|AssertionError|raise AssertionError(f"the call was expected to be refused but returned {out!r}")
Issue-Commit: 5fadb113d3382ef5635d224aef655ee04999ac19

# s3: object-annotation surface diverges — name/payload validation, SSE-C and delete-marker handling, If-Match precedence, copy directive

> _Note: this issue was identified against the code base at commit `5fadb113d3382ef5635d224aef655ee04999ac19`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutObjectAnnotation

## Description
Seven net-new root causes in the S3 object-annotation surface (PutObjectAnnotation / GetObjectAnnotation / DeleteObjectAnnotation and the CopyObject annotation directive).

Cause 1 of 7: annotation-name validation answers the wrong error, or none at all.
AWS: Smithy: PutObjectAnnotation models InvalidAnnotationName (400), AnnotationNameTooLong (400) and AnnotationLimitExceeded (400). A name containing characters outside the allowed set is refused 400 InvalidAnnotation 'Your annotation name contains invalid characters.'; an empty name is refused 400 UserAnnotationNameMustBeSpecified 'You must specify a user annotation name.'; a name using a reserved prefix or over the byte limit is refused with a message that carries the Size and MaxSizeAllowed of the name from the request.
Emulator: an invalid-character name on DeleteObjectAnnotation answers ('NoSuchAnnotation', 'The specified annotation does not exist.', 404); an empty name answers ('InvalidAnnotation', 'The annotation name you provided is invalid.', 400) for both Get and Put; a non-decimal-number name is accepted and stored (HTTP 200 with AnnotationName echoed); the reserved-prefix/byte-length refusal reports Size/MaxSizeAllowed as (None, None).
Why: a client cannot distinguish 'bad name' from 'no such annotation', and a name AWS never accepts is persisted.
Fix: the annotation-name validation shared by the PutObjectAnnotation/GetObjectAnnotation/DeleteObjectAnnotation handlers.
Traces: s3.annotation-delete-by-invalid-character-name-rejected, s3.annotation-get-and-delete-with-empty-name-rejected, s3.put-object-annotation-empty-name-rejected, s3.annotation-name-with-non-decimal-number-rejected, s3.annotation-names-reserved-prefix-any-case-and-byte-length-rejected.

Cause 2 of 7: annotation-payload size and encoding refusals carry the wrong code/message.
AWS: an empty payload is refused 400 EntityTooSmall 'Your proposed upload is smaller than the minimum allowed size'; a payload over 1 MiB is refused 400 EntityTooLarge 'Your proposed upload exceeds the maximum allowed size'; a payload that is not valid UTF-8 is refused 415 UnsupportedMediaType 'The request payload contains an unsupported media type.' (all fixed text).
Emulator: the empty and oversized payloads answer ('InvalidRequest', "A parameter or header in your request isn't valid. For details, see the description of this API operation."); the non-UTF-8 payload answers UnsupportedMediaType with the invented message 'The annotation payload is not valid UTF-8 encoded text.'
Fix: the PutObjectAnnotation handler's payload validation and its error messages.
Traces: s3.object-annotation-empty-payload-rejected, s3.object-annotation-payload-over-one-mib-rejected, s3.object-annotation-invalid-utf8-payload-rejected, s3.put-object-annotation-invalid-utf8-payload-rejected, s3.annotation-put-rejected-for-a-payload-that-is-not-utf8.

Cause 3 of 7: annotations are accepted on SSE-C objects.
AWS: an annotation write against an object stored with SSE-C is refused (the annotation surface does not support customer-provided-key objects); nothing is stored.
Emulator: the annotation is stored, answering HTTP 200 with ETag, checksum and AnnotationName.
Fix: the annotation write path's object-encryption precondition.
Traces: s3.annotation-on-sse-c-object-rejected, s3.put-object-annotation-on-sse-c-object-rejected.

Cause 4 of 7: annotating a delete-marker version answers 404 instead of 405.
AWS: a version id that names a delete marker is refused HTTP 405 MethodNotAllowed 'The specified method is not allowed against this resource.'
Emulator: answers ('NoSuchVersion', 'The specified version does not exist.', 404).
Fix: the delete-marker branch of the annotation handler.
Traces: s3.put-object-annotation-on-delete-marker-version-rejected.

Cause 5 of 7: a stale x-amz-object-if-match is evaluated after the annotation name is resolved.
AWS: the object precondition is evaluated first, so a stale If-Match is refused 412 PreconditionFailed whether or not the annotation exists.
Emulator: raises NoSuchAnnotation ('The specified annotation does not exist.') — the name is resolved before the precondition.
Fix: the ordering of precondition evaluation in the DeleteObjectAnnotation/PutObjectAnnotation handlers.
Traces: s3.annotation-stale-if-match-rejected-before-the-annotation-name-is-resolved.

Cause 6 of 7: the CopyObject annotation directive is unvalidated and annotations copy into directory buckets.
AWS: x-amz-annotation-directive outside {COPY, EXCLUDE} is refused 400 InvalidArgument with S3's own message; a copy of an annotated object into an S3 Express One Zone bucket is refused unless the directive excludes annotations; a self-copy that changes only the annotation directive is refused 400 InvalidRequest (this copy request does not change anything).
Emulator: the out-of-enum directive is refused with the modeled-constraint text "Value 'copy' at 'annotationDirective' failed to satisfy constraint: Member must satisfy enum value set: [COPY, EXCLUDE]", and all three copies that AWS refuses succeed HTTP 200 with a CopyObjectResult.
Fix: the CopyObject handler's annotation-directive validation and its directory-bucket destination checks.
Traces: s3.copy-object-unknown-annotation-directive-rejected, s3.copy-annotated-object-into-directory-bucket-rejected-unless-excluded, s3.copy-object-into-a-directory-bucket-with-the-copy-annotation-directive-rejected, s3.copy-object-onto-itself-changing-only-the-annotation-directive-rejected.

Cause 7 of 7: annotation-table configuration validation.
AWS: disabling the annotation table while an encryption configuration is supplied is refused; an unknown ConfigurationState is refused 400 InvalidRequest 'Request invalid'; a directory bucket refuses the annotation surface outright.
Emulator: the disable-with-encryption call is accepted (answers {}); the unknown state answers ('MalformedXML', 'The XML you provided was not well-formed or did not validate against our published schema'); the directory-bucket refusal does not match S3's.
Fix: the metadata/annotation-table configuration handler's validation.
Traces: s3.annotation-table-disable-with-encryption-rejected, s3.metadata-annotation-table-update-unknown-state-rejected, s3.directory-bucket-object-annotations-rejected.

## Evidence
DeleteObjectAnnotation of 'draft/notes': got ('NoSuchAnnotation', 'The specified annotation does not exist.', 404), expected ('InvalidAnnotation', 'Your annotation name contains invalid characters.', 400).
PutObjectAnnotation with an empty name: got ('InvalidAnnotation', 'The annotation name you provided is invalid.', 400), expected ('UserAnnotationNameMustBeSpecified', 'You must specify a user annotation name.', 400).
PutObjectAnnotation name 'page½': accepted, HTTP 200 with 'AnnotationName': 'page½'.
Empty payload: got ('InvalidRequest', "A parameter or header in your request isn't valid..."), expected ('EntityTooSmall', 'Your proposed upload is smaller than the minimum allowed size').
1 MiB + 1 byte: same InvalidRequest, expected ('EntityTooLarge', 'Your proposed upload exceeds the maximum allowed size').
Invalid UTF-8: got UnsupportedMediaType 'The annotation payload is not valid UTF-8 encoded text.', expected 'The request payload contains an unsupported media type.'
Annotation on an SSE-C object: stored, HTTP 200 'AnnotationName': 'review'.
Annotation on a delete marker: got ('NoSuchVersion', ..., 404), expected ('MethodNotAllowed', 'The specified method is not allowed against this resource.', 405).
Stale x-amz-object-if-match: raised NoSuchAnnotation instead of 412 PreconditionFailed.
Copy directive 'copy': got "Value 'copy' at 'annotationDirective' failed to satisfy constraint: Member must satisfy enum value set: [COPY, EXCLUDE]".
Unknown annotation-table ConfigurationState PAUSED: got MalformedXML, expected ('InvalidRequest', 'Request invalid').

## Steps to Reproduce
1. Put an object, then DeleteObjectAnnotation with a name containing '/' — observe NoSuchAnnotation/404.
2. PutObjectAnnotation with annotationName='' and with annotationName='page½'.
3. PutObjectAnnotation with an empty body, with a 1 MiB+1 body, and with bytes that are not valid UTF-8.
4. Put an object with SSE-C headers, then annotate it.
5. Annotate a key whose current version is a delete marker, by that version id.
6. DeleteObjectAnnotation with a stale x-amz-object-if-match for a name that does not exist.
7. CopyObject with x-amz-annotation-directive: copy; copy an annotated object into a --x-s3 bucket; self-copy changing only the directive.
8. Update the annotation-table configuration with ConfigurationState=PAUSED, and disable it while supplying encryption.
