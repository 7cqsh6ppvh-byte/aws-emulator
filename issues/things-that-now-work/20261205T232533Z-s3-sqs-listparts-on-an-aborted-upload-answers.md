Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: s3__sqs.an-aborted-multipart-upload-emits-no-object-created-notification
Issue-Key: s3__sqs.an-aborted-multipart-upload-emits-no-object-created-notification|run#28|AssertionError|assert parts_message == (
Issue-Commit: 11317d2b98ea2aadb619127d62064d6261538a34

# s3__sqs: ListParts on an aborted upload answers the directory-bucket NoSuchUpload sentence on a general-purpose bucket

> _Note: this issue was identified against the code base at commit `11317d2b98ea2aadb619127d62064d6261538a34`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListParts

## Description
REOPENS 20261130T195843Z-s3-the-nosuchupload-message-is-reworded-the-specified.md: its fix left the call refused.

Cause 1 of 1: in the S3-to-SQS event-notification flow, the post-abort ListParts refusal carries the S3 Express (directory-bucket) NoSuchUpload sentence on a general-purpose bucket.

AWS: Smithy: com.amazonaws.s3#NoSuchUpload, errorKind client, httpError 404, no members. Its documentation sentence ("The specified multipart upload does not exist. The upload ID might be invalid, or the multipart upload might have been aborted or completed.") is the directory-bucket wording. On a general-purpose bucket (recorded behavior only) ListParts against an aborted UploadId is refused HTTP 404, Code "NoSuchUpload", Message "The specified upload does not exist. The upload ID may be invalid, or the upload may have been aborted or completed." The whole sentence is fixed text — the bucket, key and upload id are not interpolated into it, so no value from one run belongs in the template.

Emulator: answers HTTP 404 and Code "NoSuchUpload" (both correct) with the directory-bucket sentence "The specified multipart upload does not exist. The upload ID might be invalid, or the multipart upload might have been aborted or completed.", so the check's remaining assertions (that an aborted multipart upload emits no s3:ObjectCreated notification onto the subscribed SQS queue) are never reached.

Why: a client that surfaces or matches the S3 error message gets wording that is not AWS's for every aborted upload id, and in this flow the wrong message masks whether the notification suppression itself is correct.

Fix: the shared NoSuchUpload error construction used by the multipart handlers — it must select the sentence by bucket type instead of emitting the directory-bucket sentence for general-purpose buckets. Same root cause as the s3-service issue filed in this sweep for the 15 general-purpose multipart checks; this one is listed separately because it is reported under the s3__sqs service heading.

Traces: s3__sqs.an-aborted-multipart-upload-emits-no-object-created-notification.

## Evidence
Expected (AWS, general-purpose bucket): ListParts(Bucket, Key, UploadId=<aborted>) -> HTTP 404, Code "NoSuchUpload", Message "The specified upload does not exist. The upload ID may be invalid, or the upload may have been aborted or completed."

Actual (emulator): HTTP 404, Code "NoSuchUpload", Message "The specified multipart upload does not exist. The upload ID might be invalid, or the multipart upload might have been aborted or completed."

Replay detail (check_s3__sqs_an_aborted_multipart_upload_emits_no_object_created_notification.py line 261):
AssertionError: ListParts on the aborted upload <upload-id> answered message 'The specified multipart upload does not exist. The upload ID might be invalid, or the multipart upload might have been aborted or completed.'
(the upload id in that line is a per-run value, not part of the message template)

## Steps to Reproduce
1. CreateBucket a general-purpose bucket and configure an s3:ObjectCreated:* notification to an SQS queue.
2. CreateMultipartUpload a key and UploadPart one part.
3. AbortMultipartUpload that UploadId.
4. Call ListParts with the aborted UploadId and read the error body: the 404 and Code "NoSuchUpload" match AWS, the Message is the directory-bucket sentence.
5. With the message fixed, the check goes on to assert the queue received no ObjectCreated message for the aborted upload.
