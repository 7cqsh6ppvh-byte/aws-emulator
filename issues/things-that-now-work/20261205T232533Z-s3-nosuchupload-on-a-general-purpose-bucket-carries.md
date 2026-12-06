Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: s3.complete-multipart-upload-assembles-only-listed-parts-at-their-latest-bytes s3.complete-multipart-with-a-subset-of-parts-assembles-only-the-listed-ones s3.concurrent-multipart-completion-race s3.deep-s3-storage-class-multipart-class-complete-after-abort-rejected s3.list-parts-orders-a-later-lower-numbered-part-first-and-shows-its-overwrite s3.multipart-abort s3.multipart-abort-no-such-upload-rejected s3.multipart-complete-invalid-part-etag-rejected s3.multipart-list-parts-after-abort-rejected s3.multipart-list-uploads-then-abort-nonexistent s3.multipart-upload-and-presigned-get-round-trip s3.multipart-upload-complete s3.op-contract-uploadPartCopy s3.s3-abort-uploads-initiated-before-a-cutoff-spares-newer-ones s3.upload-id-open-when-its-bucket-was-deleted-rejected-in-the-recreated-bucket
Issue-Shape-Id: com.amazonaws.s3#AmazonS3
Issue-Key: s3.complete-multipart-upload-assembles-only-listed-parts-at-their-latest-bytes|run#33|AssertionError|assert got == ("NoSuchUpload", "The specified upload does not exist. The upload ID may be "
Issue-Key: s3.complete-multipart-with-a-subset-of-parts-assembles-only-the-listed-ones|run#27|AssertionError|assert gone == ("NoSuchUpload", _UPLOAD_ABSENT, 404), (
Issue-Key: s3.concurrent-multipart-completion-race|run#11|AssertionError|assert successes == 1 and errors == [_UPLOAD_CONSUMED], (
Issue-Key: s3.deep-s3-storage-class-multipart-class-complete-after-abort-rejected|run#27|AssertionError|assert lp_message == "The specified upload does not exist. The upload ID may be invalid, or the upload may have been aborted or completed.", lp_message
Issue-Key: s3.list-parts-orders-a-later-lower-numbered-part-first-and-shows-its-overwrite|run#21|AssertionError|assert gone == (
Issue-Key: s3.multipart-abort|run#10|AssertionError|assert message == "The specified upload does not exist. The upload ID may be invalid, or the upload may have been aborted or completed.", message
Issue-Key: s3.multipart-abort-no-such-upload-rejected|run#11|AssertionError|assert message == "The specified upload does not exist. The upload ID may be invalid, or the upload may have been aborted or completed.", message
Issue-Key: s3.multipart-complete-invalid-part-etag-rejected|run#14|AssertionError|assert gone_message == "The specified upload does not exist. The upload ID may be invalid, or the upload may have been aborted or completed.", gone_message
Issue-Key: s3.multipart-list-parts-after-abort-rejected|run#14|AssertionError|assert message == "The specified upload does not exist. The upload ID may be invalid, or the upload may have been aborted or completed.", message
Issue-Key: s3.multipart-list-uploads-then-abort-nonexistent|run#12|AssertionError|assert message == "The specified upload does not exist. The upload ID may be invalid, or the upload may have been aborted or completed.", message
Issue-Key: s3.multipart-upload-and-presigned-get-round-trip|run#34|AssertionError|assert msg == "The specified upload does not exist. The upload ID may be invalid, or the upload may have been aborted or completed.", (
Issue-Key: s3.multipart-upload-complete|run#19|AssertionError|assert refused.get("Error", {}).get("Message") == expected_message, f'expected the message {expected_message!r}, got {refused.get("Error", {}).get("Message")!r}
Issue-Key: s3.op-contract-uploadPartCopy|run#27|AssertionError|assert code == _NO_SUCH_UPLOAD, f"expected NoSuchUpload after completion, got {code}"
Issue-Key: s3.s3-abort-uploads-initiated-before-a-cutoff-spares-newer-ones|run#17|AssertionError|assert got == _GONE, f"a part sent to the aborted upload answered {got!r}"
Issue-Key: s3.upload-id-open-when-its-bucket-was-deleted-rejected-in-the-recreated-bucket|run#16|AssertionError|assert got == (
Issue-Commit: 11317d2b98ea2aadb619127d62064d6261538a34

# s3: NoSuchUpload on a general-purpose bucket carries the directory-bucket sentence, so every multipart refusal message diverges

> _Note: this issue was identified against the code base at commit `11317d2b98ea2aadb619127d62064d6261538a34`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListParts

## Description
REOPENS 20261130T195843Z-s3-the-nosuchupload-message-is-reworded-the-specified.md: its fix left the call refused.

Cause 1 of 1: the NoSuchUpload message served for general-purpose buckets is the S3 Express (directory-bucket) sentence, not the general-purpose one.

AWS: Smithy: com.amazonaws.s3#NoSuchUpload, errorKind client, httpError 404, no members. Its documentation sentence is "The specified multipart upload does not exist. The upload ID might be invalid, or the multipart upload might have been aborted or completed." — that is the sentence the DIRECTORY-bucket (…--<zone-id>--x-s3) surface returns, and the check s3.directory-bucket-list-parts-tracks-overwritten-part-and-pages-by-marker requires it there. On a GENERAL-PURPOSE bucket (recorded behavior only; the model states only the code and 404) every multipart operation addressed to an upload id that is not in progress — AbortMultipartUpload, UploadPart, UploadPartCopy, ListParts, CompleteMultipartUpload — is refused HTTP 404 with Code "NoSuchUpload" and Message "The specified upload does not exist. The upload ID may be invalid, or the upload may have been aborted or completed." The whole sentence is fixed text: there are no variable parts taken from the request (no bucket, key or upload id is interpolated), so no value from any single run belongs in it.

Emulator: the same calls answer Code "NoSuchUpload" and HTTP 404 (both correct) with Message "The specified multipart upload does not exist. The upload ID might be invalid, or the multipart upload might have been aborted or completed." — the directory-bucket wording, served for general-purpose buckets as well. The earlier fix (issue 20261130T195843Z, now marked fixed) generalised the directory-bucket sentence to every bucket type instead of keeping the two sentences apart, so the general-purpose message regressed while the directory-bucket one became correct.

Why: the message is part of the error contract. A client, SDK tool or snapshot test that logs, matches on or surfaces S3's NoSuchUpload message sees text that differs from AWS for every completed, aborted or fabricated upload id on a general-purpose bucket, while the code and status look right — so the divergence passes code-only handling and only surfaces at the message. It is also now self-inconsistent across the two bucket types in the opposite direction from AWS.

Fix: the shared NoSuchUpload error construction used by the multipart handlers (AbortMultipartUpload, UploadPart, UploadPartCopy, ListParts, CompleteMultipartUpload) must select the sentence by bucket type — keep the "multipart … might" sentence for directory buckets and restore the general-purpose sentence for general-purpose buckets — rather than emitting one sentence for both.

Not covered elsewhere: open issue 20261129T083755Z-s3-multipart-completion-and-abort-refusals-diverge-part.md covers other multipart completion/abort refusal divergences (part-list schema, MpuObjectSize, checksum type, Location, part-number reads, empty key) but does not carry any of the replay keys below, so this wording defect would otherwise be closed unrun.

Traces: the 15 failing checks listed in trace_ids; each asserts the general-purpose NoSuchUpload sentence after a completed, aborted or never-existing upload id on ListParts, UploadPart, UploadPartCopy, AbortMultipartUpload or CompleteMultipartUpload.

## Evidence
Expected (AWS, general-purpose bucket): HTTP 404, Code "NoSuchUpload", Message "The specified upload does not exist. The upload ID may be invalid, or the upload may have been aborted or completed."

Actual (emulator): HTTP 404, Code "NoSuchUpload", Message "The specified multipart upload does not exist. The upload ID might be invalid, or the multipart upload might have been aborted or completed."

Replay details:
- s3.multipart-abort (check_s3_multipart_abort.py:78) AssertionError: The specified multipart upload does not exist. The upload ID might be invalid, or the multipart upload might have been aborted or completed.
- s3.multipart-upload-complete (check_s3_multipart_upload_complete.py:103) AssertionError: expected the message 'The specified upload does not exist. The upload ID may be invalid, or the upload may have been aborted or completed.', got 'The specified multipart upload does not exist. The upload ID might be invalid, or the multipart upload might have been aborted or completed.'
- s3.op-contract-uploadPartCopy (check_s3_op_contract_uploadPartCopy.py:93) AssertionError: expected NoSuchUpload after completion, got ('NoSuchUpload', 'The specified multipart upload does not exist. …')
- s3.concurrent-multipart-completion-race (check_s3_concurrent_multipart_completion_race.py:146) AssertionError: expected one racer to complete the upload and the other to get ('NoSuchUpload', 'The specified upload does not exist. The upload ID may be invalid, or the upload may have been aborted or completed.'), got 1 successes and errors [('NoSuchUpload', 'The specified multipart upload does not exist. …')]
- s3.upload-id-open-when-its-bucket-was-deleted-rejected-in-the-recreated-bucket (…:130) AssertionError: UploadPart under the discarded upload id gave ('NoSuchUpload', 'The specified multipart upload does not exist. …')
- s3.s3-abort-uploads-initiated-before-a-cutoff-spares-newer-ones (…:138) AssertionError: a part sent to the aborted upload answered ('NoSuchUpload', 'The specified multipart upload does not exist. …')
- s3.list-parts-orders-a-later-lower-numbered-part-first-and-shows-its-overwrite (…:71), s3.multipart-list-parts-after-abort-rejected (…:82), s3.multipart-list-uploads-then-abort-nonexistent (…:36), s3.multipart-complete-invalid-part-etag-rejected (…:96), s3.multipart-abort-no-such-upload-rejected (…:93), s3.multipart-upload-and-presigned-get-round-trip (…:93), s3.complete-multipart-upload-assembles-only-listed-parts-at-their-latest-bytes (…:128), s3.complete-multipart-with-a-subset-of-parts-assembles-only-the-listed-ones (…:105), s3.deep-s3-storage-class-multipart-class-complete-after-abort-rejected (…:70): all report the same single substitution of the directory-bucket sentence.

Contrast: s3.directory-bucket-list-parts-tracks-overwritten-part-and-pages-by-marker (a directory bucket) now PASSES with the "multipart … might" sentence, which is why the two bucket types need different text rather than one.

## Steps to Reproduce
1. CreateBucket a general-purpose bucket in the run Region.
2. CreateMultipartUpload a key, UploadPart one 5 MiB part, then CompleteMultipartUpload (or AbortMultipartUpload).
3. Call ListParts / UploadPart / UploadPartCopy / AbortMultipartUpload / CompleteMultipartUpload with that same UploadId, or with a fabricated UploadId.
4. Read the error body: HTTP 404 and Code "NoSuchUpload" match AWS; the Message is the directory-bucket sentence instead of "The specified upload does not exist. The upload ID may be invalid, or the upload may have been aborted or completed."
5. Repeat step 2-4 against a directory bucket (…--<zone-id>--x-s3): there the "multipart … might" sentence is the correct one, so both sentences must coexist.
