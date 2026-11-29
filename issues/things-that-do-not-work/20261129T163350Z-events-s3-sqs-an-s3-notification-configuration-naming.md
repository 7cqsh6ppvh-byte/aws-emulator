Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: events__s3__sqs.s3-multi-event-type-routing-sqs
Issue-Key: events__s3__sqs.s3-multi-event-type-routing-sqs|_drain#18|Timeout|resp = sqs.receive_message(
Issue-Commit: aa52de8489007bacfd71d450e4477d34e82cdde5

# events__s3__sqs: an S3 notification configuration naming two queues (one per event type) never completes its ObjectCreated/ObjectRemoved routing round — the check makes no progress and is ended at the replay budget

> _Note: this issue was identified against the code base at commit `aa52de8489007bacfd71d450e4477d34e82cdde5`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutBucketNotificationConfiguration

## Description
One root cause, grounded in 1 failing behavioral check. The replay marked neither OWNED nor ALREADY FILED for it. The open 20261127T115057Z-events-s3-sqs-3-causes-no-object-restore.md and 20261128T135342Z-events-s3-sqs-a-browser-form-post-object.md issues cover other event classes (restore/retention events, a POST-Object upload withheld from a PutObject-scoped rule) and carry no replay key for this check.

Cause 1 of 1 — the two-destination, event-type-split notification configuration does not complete its round trip.
AWS: recorded behavior only (the S3 Smithy model describes NotificationConfiguration.QueueConfigurations[].Events but not delivery timing). Recorded: one PutBucketNotificationConfiguration carrying two QueueConfigurations — Id "created" with Events ['s3:ObjectCreated:*'] to queue A, Id "removed" with Events ['s3:ObjectRemoved:*'] to queue B, each queue's policy allowing sqs:SendMessage from s3.amazonaws.com for the bucket ARN — routes each event only to the queue whose configuration names its event type: a PutObject lands exactly one message on A whose Records[0].eventName starts with "ObjectCreated", and nothing but the one-off {"Service":"Amazon S3","Event":"s3:TestEvent"} handshake on B; the following DeleteObject lands exactly one message on B whose Records[0].eventName starts with "ObjectRemoved", and nothing on A. Deliveries arrive within seconds, well inside the check's 90s per-wait budget.
Emulator: the check produces no response and no assertion — the suite ends it with "Check timed out after 60.0s", so the scenario never reaches its conclusion against this emulator. Hypothesis: the per-configuration event-type match for a bucket carrying TWO QueueConfigurations does not dispatch, so the first wait (ObjectCreated on queue A) blocks until the budget is gone; the suite reports no partial result that would name the step, and the check's own two unconditional 45s absence windows mean a fixer must confirm by re-replay rather than by reading this timeout alone.
Why: a client that splits S3 notifications across destinations by event type — the documented way to fan ObjectCreated and ObjectRemoved to different consumers — gets neither delivery nor an error. The wiring call succeeds, so the break is silent: the consumer simply never sees its events, and nothing distinguishes "correctly isolated" from "nothing is wired at all".
Fix: the S3 notification dispatch path in the s3 crate (the matcher that selects which of a bucket's QueueConfigurations a given object event belongs to, and the SQS SendMessage delivery it drives) — it must evaluate every configuration of the bucket independently and deliver each event to each configuration whose Events list matches it, and only to those.
Traces: events__s3__sqs.s3-multi-event-type-routing-sqs.

## Evidence
Suite simparity-behavioral-aws-v1, replayed against the emulator booted from this checkout. bootstrap_signal false — s3, sqs and events answered the suite's other checks in this group. Service heading events__s3__sqs: 4 failed, 3 of them marked OWNED and skipped.

[mismatch] events__s3__sqs.s3-multi-event-type-routing-sqs
  Error: Check timed out after 60.0s
  No API response, exception or assertion was produced — the check had created the bucket and both queues, set both queue policies (Principal Service s3.amazonaws.com, Action sqs:SendMessage, Condition ArnEquals aws:SourceArn=<bucket arn>), called PutBucketNotificationConfiguration with the two QueueConfigurations, and PutObject'ed one key.
  Expected: exactly one non-TestEvent message on the 'created' queue with Records[0].eventName starting 'ObjectCreated', no real record on the 'removed' queue; then after DeleteObject, exactly one message on the 'removed' queue with eventName starting 'ObjectRemoved' and no real record on the 'created' queue.
  Actual: the check never got past its waits inside the replay budget.

## Steps to Reproduce
1. Build and boot the emulator from this checkout and replay the simparity-behavioral-aws-v1 suite, events__s3__sqs group.
2. By hand: create a bucket and two queues A and B; set each queue's Policy to allow sqs:SendMessage for Principal {"Service":"s3.amazonaws.com"} on that queue's ARN with Condition ArnEquals aws:SourceArn = the bucket ARN.
3. Call PutBucketNotificationConfiguration once with QueueConfigurations [{QueueArn: A, Events: ['s3:ObjectCreated:*'], Id: 'created'}, {QueueArn: B, Events: ['s3:ObjectRemoved:*'], Id: 'removed'}].
4. PutObject a key, then ReceiveMessage from A: require exactly one non-TestEvent message whose Records[0].eventName starts with 'ObjectCreated', and drain B to require no real record. Measure how long the delivery takes.
5. DeleteObject the key, then ReceiveMessage from B: require one message whose Records[0].eventName starts with 'ObjectRemoved', and drain A to require no real record.
6. After the fix, re-replay events__s3__sqs.s3-multi-event-type-routing-sqs and require it to pass end to end; if delivery is already prompt but the check still times out, report the measured per-delivery latency so the budget side can be separated from the dispatch side.
