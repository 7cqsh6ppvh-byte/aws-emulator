Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: events__s3__sqs.a-post-object-upload-is-withheld-from-a-putobject-scoped-rule
Issue-Key: events__s3__sqs.a-post-object-upload-is-withheld-from-a-putobject-scoped-rule|_drain#36|Timeout|resp = sqs.receive_message(QueueUrl=url, MaxNumberOfMessages=10, WaitTimeSeconds=5)
Issue-Commit: 79242e49dfeb1303cb0edfb71a31c1b32f9c23f7

# events__s3__sqs: a POST-Object form upload produces no 'Object Created' event with reason 'POST Object', so the POST-vs-PutObject reason-isolation check reaches no verdict

> _Note: this issue was identified against the code base at commit `79242e49dfeb1303cb0edfb71a31c1b32f9c23f7`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PostObject

## Description
One net-new root cause under the service heading events__s3__sqs.

Cause 1 of 1: a browser form-POST upload to an EventBridge-enabled bucket does not produce an 'Object Created' event whose detail.reason is "POST Object", so a rule scoped to that reason never fires and the reason-based isolation between POST Object and PutObject cannot be observed; the check is cut off at the harness cap (Error: Check timed out after 60.0s).

AWS: recorded/documented behavior only — the S3->EventBridge event body is not expressed in any Smithy model (the model covers PutBucketNotificationConfiguration / NotificationConfiguration.EventBridgeConfiguration and the POST Object endpoint form). AWS documents (https://docs.aws.amazon.com/AmazonS3/latest/userguide/EventBridge.html, https://docs.aws.amazon.com/AmazonS3/latest/API/API_PostObject.html) that with EventBridgeConfiguration set on a bucket, every object creation emits one event with source "aws.s3", detail-type "Object Created", detail.bucket.name == the bucket, detail.object.key == the created key, and detail.reason naming the API that created the object — "PutObject" for a PutObject and the distinct literal "POST Object" for a form POST upload. A rule whose pattern is {"source":["aws.s3"],"detail-type":["Object Created"],"detail":{"bucket":{"name":[<bucket>]},"reason":["POST Object"]}} therefore matches only form uploads, and the PutObject-scoped twin matches only PutObjects; the two are disjoint. A signed form POST with success_action_status=201 answers HTTP 201 (after following any 307 redirect to the regional endpoint) and the object is then readable by HeadObject with the posted ContentLength.

Emulator: the check is terminated at the 60 s harness cap with no assertion reported. Hypothesis (the replay output reports only the cutoff, not which poll was blocked): the form-POST leg's 180 s poll for the POST-Object-scoped rule's delivery never sees an event — either because the POST Object upload emits no 'Object Created' event at all, or because it emits one whose detail.reason is "PutObject" rather than "POST Object", which would also leave the POST-scoped rule's pattern unmatched. The earlier legs of the check (the PutObject-scoped control's 6 s drain and the 10 s stray-drain on the POST queue) are short and are not plausibly where a 60 s cap lands. Open issue 20261201T040345Z-events-s3-sqs-the-per-event-type-s3.md covers the two-destination QueueConfiguration Events split for a different check and does not carry this check's replay key; this cause is the EventBridge detail.reason literal for a form POST, not the SQS-notification Events selector.

Why: a client that fans S3 creations out by API — an upload-moderation path on browser form POSTs, a separate ingestion path on server-side PutObjects — gets the POST path silently dead, or, if the reason is rendered as "PutObject", gets browser uploads routed into the server-side consumer. Either way the reason field stops being a usable discriminator and an application that trusts it mis-routes customer uploads undetected.

Fix: the S3 object-creation EventBridge emission path — specifically the derivation of detail.reason for an object created through the POST Object (form upload) endpoint, and the emission of the event for that endpoint at all; plus the EventBridge rule matcher's handling of a nested detail.reason pattern element if the event is emitted but unmatched.

Traces: events__s3__sqs.a-post-object-upload-is-withheld-from-a-putobject-scoped-rule.

## Evidence
Replay verdict: [mismatch] events__s3__sqs.a-post-object-upload-is-withheld-from-a-putobject-scoped-rule — `Error: Check timed out after 60.0s`. No assertion in the check body was reached.

Expected (AWS), in order, on one bucket with EventBridgeConfiguration set and two default-bus rules differing only in detail.reason ("PutObject" -> queue P, "POST Object" -> queue Q), each with its own SQS target:
  1. PutObject(Key=<k1>) delivers one event to queue P with detail.reason == "PutObject" and detail.object.key == <k1>; a bounded drain of queue Q returns [];
  2. a signed multipart form POST to the bucket endpoint (success_action_status=201) answers HTTP 201 and HeadObject reports the posted ContentLength for <k2>;
  3. queue Q receives one event for <k2> with detail.reason == "POST Object" and detail.bucket.name == the bucket;
  4. a hold of max(3x measured latency, 15 s) on queue P yields nothing for <k2>, and GetQueueAttributes reports ApproximateNumberOfMessages 0 on P;
  5. a second PutObject(Key=<k3>) still reaches queue P and queue P carries exactly [<k3>].

Actual (emulator): the check is terminated at the 60 s cap with none of 1-5 observed. Its own internal budgets are 180 s for each of the three positive polls plus a 15 s hold, so it reports only the cutoff; the POST-Object-scoped poll in step 3 is where it is blocked.

## Steps to Reproduce
1. s3.CreateBucket; s3.PutBucketNotificationConfiguration(Bucket=<b>, NotificationConfiguration={"EventBridgeConfiguration":{}}) and confirm GetBucketNotificationConfiguration reports EventBridgeConfiguration.
2. Create two SQS queues P and Q, each with a Policy allowing Principal {"Service":"events.amazonaws.com"} sqs:SendMessage.
3. events.PutRule(EventPattern={"source":["aws.s3"],"detail-type":["Object Created"],"detail":{"bucket":{"name":[<b>]},"reason":["PutObject"]}}) -> target P; events.PutRule(... "reason":["POST Object"] ...) -> target Q.
4. s3.PutObject(Bucket=<b>, Key="via-put.bin", Body=b"x"*1024). Confirm queue P receives one event with detail.reason == "PutObject", and that queue Q receives nothing.
5. Build a signed browser POST policy form for the bucket (success_action_status=201) and POST a multipart body with key="via-post.bin" to the bucket endpoint, following a 307 <Endpoint> redirect if answered. Confirm HTTP 201 and that HeadObject reports the posted ContentLength.
6. Poll queue Q for up to 180 s. Observe no event arrives — expected one with detail.reason == "POST Object", detail.object.key == "via-post.bin", detail.bucket.name == <b>. This is where the check hangs. Also inspect queue P: an event there for "via-post.bin" (i.e. reason rendered as "PutObject") is the alternate form of the same defect.
