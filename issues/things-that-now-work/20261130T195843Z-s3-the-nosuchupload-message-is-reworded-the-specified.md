Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: s3.directory-bucket-list-parts-tracks-overwritten-part-and-pages-by-marker
Issue-Shape-Id: com.amazonaws.s3#AmazonS3
Issue-Key: s3.directory-bucket-list-parts-tracks-overwritten-part-and-pages-by-marker|run#31|AssertionError|assert got_err == want_err, f"ListParts after completion raised {got_err!r}, want {want_err!r}"
Issue-Commit: 1f60444ea2054abf0b059236db9be52c89080c5e

# s3: the NoSuchUpload message is reworded — "The specified upload does not exist. The upload ID may be invalid..." instead of AWS's "The specified multipart upload does not exist. The upload ID might be invalid..."

> _Note: this issue was identified against the code base at commit `1f60444ea2054abf0b059236db9be52c89080c5e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListParts

## Description
Cause 1 of 1: the NoSuchUpload error message the emulator serves is not AWS's sentence.

AWS: NoSuchUpload is a client error with HTTP status 404 and the message AWS words as (Smithy: com.amazonaws.s3#NoSuchUpload, errorKind client, httpError 404, documentation):

  The specified multipart upload does not exist. The upload ID might be invalid, or the multipart upload might have been aborted or completed.

The whole sentence is fixed text — there are no variable parts taken from the request or from state. It is the body S3 returns for ListParts (and the other multipart operations) against an upload id that has been completed or aborted, including on a directory bucket.

Emulator: the same call is refused with the right code and status, but the message reads:

  The specified upload does not exist. The upload ID may be invalid, or the upload may have been aborted or completed.

The word "multipart" is dropped from both clauses and "might" is replaced by "may" twice.

Why: the error message is part of the contract. A client that logs, matches on, or surfaces the S3 error message (and any SDK/tool that asserts on the documented sentence, e.g. snapshot tests of error bodies) sees text that differs from AWS for every completed or aborted upload id, while the code and status look correct — so the divergence passes code-only handling and only surfaces at the message.

Why this is not already covered: open issue 20261129T083755Z-s3-multipart-completion-and-abort-refusals-diverge-part.md covers other multipart completion/abort refusal divergences but does not carry this check's replay key, so this wording defect would be closed unrun.

Fix: the shared NoSuchUpload error construction used by the multipart operations (ListParts, UploadPart, UploadPartCopy, AbortMultipartUpload, CompleteMultipartUpload) — the message must be AWS's sentence verbatim.

Traces: s3.directory-bucket-list-parts-tracks-overwritten-part-and-pages-by-marker (ListParts issued after CompleteMultipartUpload on a directory bucket).

## Evidence
Expected (AWS): ListParts with the upload id of an already-completed multipart upload -> HTTP 404, Code "NoSuchUpload", Message "The specified multipart upload does not exist. The upload ID might be invalid, or the multipart upload might have been aborted or completed." (exactly as the Smithy model documents the NoSuchUpload shape).

Actual (emulator): HTTP 404, Code "NoSuchUpload", Message "The specified upload does not exist. The upload ID may be invalid, or the upload may have been aborted or completed."

  AssertionError: ListParts after completion raised ('NoSuchUpload', 'The specified upload does not exist. The upload ID may be invalid, or the upload may have been aborted or completed.'), want ('NoSuchUpload', 'The specified multipart upload does not exist. The upload ID might be invalid, or the multipart upload might have been aborted or completed.')

(check_s3_directory_bucket_list_parts_tracks_overwritten_part_and_pages_by_marker.py line 164)

## Steps to Reproduce
1. CreateBucket a directory bucket (…--<zone-id>--x-s3) and CreateMultipartUpload a key in it.
2. UploadPart one or more parts, then CompleteMultipartUpload with those parts.
3. Call ListParts(Bucket=<bucket>, Key=<key>, UploadId=<the completed upload id>).
4. Compare the error Code and Message: the code and 404 status match AWS, the message text does not.
