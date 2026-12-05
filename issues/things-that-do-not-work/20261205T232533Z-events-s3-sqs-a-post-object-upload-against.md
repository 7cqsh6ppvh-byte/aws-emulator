Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: events__s3__sqs.a-post-object-upload-is-withheld-from-a-putobject-scoped-rule
Issue-Key: events__s3__sqs.a-post-object-upload-is-withheld-from-a-putobject-scoped-rule|_drain#36|Timeout|resp = sqs.receive_message(QueueUrl=url, MaxNumberOfMessages=10, WaitTimeSeconds=5)
Issue-Commit: 11317d2b98ea2aadb619127d62064d6261538a34

# events__s3__sqs: a POST Object upload against a PutObject-scoped EventBridge rule never completes — the check hangs to its budget

> _Note: this issue was identified against the code base at commit `11317d2b98ea2aadb619127d62064d6261538a34`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PostObject

## Description
Cause 1 of 1: the browser-form POST Object / EventBridge-notification flow does not make progress, so the check is killed by the runner budget instead of producing a verdict.

AWS: recorded behavior only — the model carries no POST Object operation (it is the HTML-form upload to the bucket root, authorised by a base64 SigV4 POST policy). AWS answers a well-formed, in-policy POST Object with the status named by success_action_status (here HTTP 201) and stores the object; with EventBridge notifications enabled on the bucket, the upload is reported as an S3 "Object Created" event whose reason is POST, so an EventBridge rule whose pattern scopes it to the PutObject reason does NOT match it and its SQS target receives nothing, while an ordinary PutObject to the same prefix does match and is delivered.

Emulator: the check never reaches any assertion — it is terminated with "Check timed out after 60.0s" while driving that sequence (CreateBucket + PutBucketTagging, the EventBridge rule and SQS target, the signed multipart/form-data POST to the bucket URL derived from a presigned PutObject URL, then ReceiveMessage drains and GetQueueAttributes polls of the queue). The emulator serves no answer that lets the sequence finish inside the budget; nothing after the timeout is observable, so the step that stalls is not narrowed further by the replay output.

Why: a client that uploads through a browser POST form and relies on EventBridge event-type scoping gets no usable behavior at all here — either the POST upload does not answer, or the event/queue state never converges, so neither the negative (POST withheld from a Put-scoped rule) nor the positive (Put delivered) leg can be relied on.

Fix: the POST Object (HTML form upload) path of the S3 data plane and the reason/detail-type it emits into the EventBridge notification path, plus whatever in that chain blocks progress — the check's own sequential polls are budgeted at 900 s worst case, so a 60 s wall means the first blocking call never answers rather than that a poll merely converged slowly.

Traces: events__s3__sqs.a-post-object-upload-is-withheld-from-a-putobject-scoped-rule.

## Evidence
Expected (AWS): the signed POST Object returns HTTP 201 and stores the object under the nd-post/ prefix; the EventBridge rule scoped to the PutObject reason delivers nothing for it to its SQS target (queue depth stays 0 across the drain window), while a PutObject to the same prefix is delivered.

Actual (emulator): the check produces no assertion at all — "Error: Check timed out after 60.0s". No status, event or queue message was observed.

## Steps to Reproduce
1. CreateBucket a general-purpose bucket, tag it, and enable EventBridge notifications on it.
2. Create an EventBridge rule whose pattern scopes S3 Object Created to the PutObject reason, with an SQS queue as target, and grant the queue policy.
3. Build a SigV4 POST policy (conditions: bucket, starts-with $key nd-post/, x-amz-algorithm, x-amz-credential, x-amz-date, success_action_status 201, content-length-range 1..65536) and POST a browser-shaped multipart/form-data body (key field before file) to the bucket URL.
4. Drain the SQS queue and poll GetQueueAttributes: AWS leaves it empty for the POST upload; the emulator never gets this far within the runner budget.
