Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: events__s3__sqs.a-post-object-upload-is-withheld-from-a-putobject-scoped-rule
Issue-Key: events__s3__sqs.a-post-object-upload-is-withheld-from-a-putobject-scoped-rule|_drain#36|Timeout|resp = sqs.receive_message(QueueUrl=url, MaxNumberOfMessages=10, WaitTimeSeconds=5)
Issue-Commit: 49bc3bd57de39c2f354ed3ad9b8ba15a011f63d3

# events__s3__sqs: the POST-Object vs PutObject reason-scoped EventBridge routing check reaches no verdict — cut off at the harness cap with no Object Created event observed for either creation API

> _Note: this issue was identified against the code base at commit `49bc3bd57de39c2f354ed3ad9b8ba15a011f63d3`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PostObject

## Description
One net-new root cause under the service heading events__s3__sqs. Cause 1 of 1: a bucket with EventBridge notifications enabled produces no observable `detail.reason` discrimination between a PutObject creation and a browser form-POST (POST Object) creation — the check is cut off at the harness cap (Error: Check timed out after 60.0s) before any of its four beats completes.

AWS: `PutBucketNotificationConfiguration` with `NotificationConfiguration.EventBridgeConfiguration` set (Smithy: com.amazonaws.s3#NotificationConfiguration member `EventBridgeConfiguration` -> com.amazonaws.s3#EventBridgeConfiguration, an empty container, documented "Enables delivery of events to Amazon EventBridge") makes S3 publish an `Object Created` event with `source` = "aws.s3" to the account's default event bus for every object creation on that bucket, and `GetBucketNotificationConfiguration` then reports `EventBridgeConfiguration` back. The event's `detail.reason` names the API that created the object: the fixed literal `PutObject` for a PutObject, and the fixed literal `POST Object` (with the space) for a browser form upload — a `multipart/form-data` HTTP POST to the bucket endpoint carrying a base64 SigV4-signed policy, `x-amz-algorithm`/`x-amz-credential`/`x-amz-date`/`x-amz-signature` form fields, and `file` last. A POST Object whose policy admits `success_action_status=201` answers HTTP 201. `detail.bucket.name` is the bucket from the request and `detail.object.key` the key from the request. Because the two reason literals are disjoint, an EventBridge rule whose pattern is `{"source":["aws.s3"],"detail-type":["Object Created"],"detail":{"bucket":{"name":[<bucket>]},"reason":["PutObject"]}}` receives the PutObject creation and NOT the form-POST creation, and the `"POST Object"`-scoped sibling rule receives the mirror image. POST Object is not expressed in the Smithy model at all (the S3 model binds no PostObject operation), and the EventBridge `reason` vocabulary is not modeled either, so those two parts are recorded behavior only; a bucket created moments earlier may legitimately answer a POST with HTTP 307 and an `<Endpoint>` element to follow.

Emulator: the check produces no verdict whatsoever. It is terminated with `Error: Check timed out after 60.0s`, so neither the PutObject positive control, nor the form-POST upload's HTTP status, nor the `reason` literal on either delivered event, nor the negative (no leak into the PutObject-scoped queue) is observed. Everything the check can report is the cutoff. Hypothesis: the first blocking point is reached before the 60s cap in one of three places the replay cannot distinguish — (a) the PutObject-scoped poll in BEAT 1, if the bucket's EventBridgeConfiguration produces no `Object Created` event on the default bus (its own budget is 180s, well past the cap); (b) the signed `multipart/form-data` POST to the bucket endpoint in BEAT 2, whose single `urllib` attempt already carries a 60s socket timeout, so an endpoint that accepts the connection and never answers the POST consumes the whole harness budget by itself; or (c) the POST-Object-scoped poll, if the emulator does emit a creation event but labels every creation `PutObject`, never `POST Object`. This is explicitly labelled a hypothesis: the replay output reports only the cutoff, not which wait blocked. The already-filed open issue 20261201T040345Z-events-s3-sqs-the-per-event-type-s3.md covers the *bucket-notification QueueConfigurations* per-event-type split and does not carry this check's replay key or touch the EventBridge `reason` field; 20261028T043345Z-events-s3-sqs-s3-notification-payloads-copy-the.md covers ETag quoting and a missing request id. Neither covers this cause.

Why: a client that routes S3 creations by the API that performed them — an antivirus or validation path scoped to untrusted browser uploads (`reason` = "POST Object") and a separate trusted server-side ingest path (`reason` = "PutObject") — gets no separation here. If every creation is reported under one reason, browser uploads bypass the scanner or server uploads are scanned twice; if no creation event is emitted at all, neither path fires and nothing is logged. Against this emulator the property is simply unverifiable, so either defect ships undetected.

Fix: the S3 object-creation notification emitter that publishes `Object Created` to EventBridge when a bucket carries an EventBridgeConfiguration — specifically the code that derives `detail.reason` from the creating API, which must yield the literal `POST Object` for a form upload and `PutObject` for PutObject — and the S3 front door's handling of a `multipart/form-data` POST Object request to the bucket endpoint (signed-policy verification, the `success_action_status` form field, and the HTTP 201 answer). Not the SQS SendMessage leg or the EventBridge rule matcher, which other checks under this heading exercise successfully (39/41 passing).

Traces: events__s3__sqs.a-post-object-upload-is-withheld-from-a-putobject-scoped-rule.

## Evidence
Replay verdict: [mismatch] events__s3__sqs.a-post-object-upload-is-withheld-from-a-putobject-scoped-rule — `Error: Check timed out after 60.0s`. No assertion in the check body was reached, so all four of its observables are unreported.

Expected (AWS), in order:
  1. PutBucketNotificationConfiguration(EventBridgeConfiguration={}) then GetBucketNotificationConfiguration reports `EventBridgeConfiguration` present.
  2. PutObject(key under prefix `nd-post/`) -> the "PutObject"-scoped rule's queue receives one EventBridge envelope with detail.object.key == that key and detail.reason == "PutObject"; the "POST Object"-scoped queue drains to [].
  3. A SigV4-policy-signed multipart/form-data POST of a second key to the bucket endpoint answers HTTP 201 (success_action_status=201), and HeadObject on that key reports ContentLength equal to the posted body length.
  4. The "POST Object"-scoped rule's queue receives one envelope with detail.reason == "POST Object" and detail.bucket.name == the bucket; the "PutObject"-scoped queue stays empty over a hold of 3x the measured S3->EventBridge->SQS latency and reports ApproximateNumberOfMessages* summing to 0.
  5. A further PutObject still reaches the "PutObject"-scoped queue, and carries only that key.

Actual (emulator): the check is terminated at the 60s harness cap with none of 1-5 observed. Its own internal budgets are 180s per positive poll and a 60s socket timeout on the single form POST, i.e. every wait in it is >= the harness cap, so the cutoff is consistent with any one of them blocking. Context: the same heading reports 39/41 passing, so S3->SQS/EventBridge delivery is not broken wholesale; what yields no verdict is the POST-Object creation path and its `reason` label.

## Steps to Reproduce
1. s3.CreateBucket (with CreateBucketConfiguration.LocationConstraint = region outside us-east-1).
2. s3.PutBucketNotificationConfiguration(Bucket=<bucket>, NotificationConfiguration={"EventBridgeConfiguration": {}}); s3.GetBucketNotificationConfiguration(Bucket=<bucket>) and confirm `EventBridgeConfiguration` is reported back.
3. Create two SQS queues PUT and POST; on each set a Policy allowing Principal {"Service":"events.amazonaws.com"} sqs:SendMessage on that queue's ARN with Condition ArnLike aws:SourceArn = arn:*:events:<region>:<account>:rule/*.
4. events.PutRule twice on the default bus: pattern {"source":["aws.s3"],"detail-type":["Object Created"],"detail":{"bucket":{"name":[<bucket>]},"reason":["PutObject"]}} -> target PUT, and the same pattern with reason ["POST Object"] -> target POST. events.PutTargets must report FailedEntryCount 0.
5. s3.PutObject(Bucket=<bucket>, Key="nd-post/via-put.bin", Body=1 KiB). Poll PUT with ReceiveMessage(MaxNumberOfMessages=10, WaitTimeSeconds=5): expect one envelope with detail.object.key == that key and detail.reason == "PutObject". Drain POST: expect []. Record the observed latency L.
6. Build a POST Object form: base64 policy with conditions [{bucket}, ["starts-with","$key","nd-post/"], {x-amz-algorithm: AWS4-HMAC-SHA256}, {x-amz-credential: <ak>/<yyyymmdd>/<region>/s3/aws4_request}, {x-amz-date: <amzdate>}, {success_action_status: "201"}, ["content-length-range",1,65536]] (+ {x-amz-security-token} when the credentials are temporary), signed with the SigV4 signing key; send it as multipart/form-data to the bucket endpoint with `key` before `file`, following any 307 <Endpoint>. Expect HTTP 201, then s3.HeadObject on that key reporting the posted ContentLength.
7. Poll POST: expect one envelope with detail.reason == "POST Object". Then hold max(3L, 15s) on PUT: expect no message and GetQueueAttributes ApproximateNumberOfMessages/NotVisible/Delayed summing to 0.
8. Note which of steps 5, 6 or 7 blocks: that identifies whether no creation event is emitted at all, the form POST is never answered, or every creation is labelled `PutObject`.

## Resolution

Each of the three hypotheses this report names was checked against this checkout rather than
assumed, and none of them holds: a creation IS published, the form POST IS answered, and the
two creation paths carry DIFFERENT reasons.

* `PUT /<bucket>?notification` records the `EventBridgeConfiguration` and the `GET` reports it;
* the `PUT` of an object publishes ONE envelope onto the default bus of the bucket's own Region
  with `source` `aws.s3`, `detail-type` `Object Created`, the raw key and `detail.reason`
  `PutObject`, which the rule pinning that reason receives and the rule pinning `POST Object`
  does not;
* the `multipart/form-data` POST addressed to the bucket — path-style and virtual-hosted, with
  no `Authorization` header and under a `policy` signed for the bucket's Region — answers the
  `success_action_status` the form asked for, stores the object (`HEAD` reports the posted
  length) and publishes ONE envelope whose `detail.reason` is `POST Object`, which only the rule
  pinning that reason receives;
* each drained queue then reports all three depth attributes as 0, and a further `PUT` still
  reaches the `PutObject`-scoped queue carrying only the new key.

What the replayed check diverges on is its OWN wall clock, as the two earlier reports of this
same unit also found. Its `_drain` helper polls with `WaitTimeSeconds=5`, and the polls that are
empty by construction — the queue each positive beat drains before and after its envelope, plus
the two negative windows, which are empty against AWS too — are about 60 s of waiting the
service is obliged to honour ("the duration (in seconds) for which the call waits for a message
to arrive in the queue before returning", `ReceiveMessageRequest$WaitTimeSeconds`) against the
replay harness's 60 s cap, while the check's own declared budget is 900 s. Measured here: the
whole S3 -> EventBridge -> SQS hand-over arrives in about 12 ms, so the FIRST long poll after a
creation is handed the envelope, and an empty `WaitTimeSeconds=5` poll returns in 5.002 s and
not longer. Nothing the emulator answers shortens those windows.

What this fix commits is the coverage that was missing for the configuration this report's own
steps describe: its REGION. Step 1 creates the bucket with
`CreateBucketConfiguration.LocationConstraint` naming a Region outside us-east-1, while every
existing suite of this rule drove it in us-east-1 alone, so nothing pinned that a creation is
published onto the bus of the bucket's OWN Region.
`services/service-com-amazonaws-s3-amazons3/tests/all/object_event_reason_routing_across_regions.rs`
drives both creation paths of one EventBridge-enabled bucket over three ways a create names the
Region it lives in (an absent constraint, the Region named by the constraint itself, and the
legacy `EU` alias), each row waiting on ONE consumer long poll per delivery and carrying a
sentinel — the same reason-scoped rule and queue on ANOTHER Region's bus — which stays empty
throughout.
