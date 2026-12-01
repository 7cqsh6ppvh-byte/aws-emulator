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

## Resolution

**This report's replay unit is still UNGRADED, and no emulator change can grade it.** The unit
`events__s3__sqs.s3-multi-event-type-routing-sqs` still answers `Check timed out after 60.0s`, with
no step, assertion, status or error code, because the check cannot finish inside the replay's 60 s
cap: its own two unconditional 45 s absence windows are 90 s of client-side waiting before anything
is asserted. A reader looking for a replay that passes will not find one here; what is recorded
below is the dispatch's behaviour and its measured latency, which is what the report asks for in
step 6, and the coverage that pins both.

The dispatch this report is about is served, and the per-delivery latency step 6 asks for has now
been MEASURED: it is the delivery's whole budget in
`core/router/tests/all/s3_notification_reaches_the_first_poll_after_the_write.rs`, which performs
each mutation, then issues exactly ONE `ReceiveMessage` and requires that single poll to be handed
the record. Over its five rows (`PutObject`, `CopyObject`, `PutObjectTagging`,
`DeleteObjectTagging`, `DeleteObject`) on a container carrying one entry per event class, the whole
suite runs in 10.65 s, of which 10 s is its own ten 1-second absence polls: the five mutations,
their five deliveries, the container install, the three handshakes and every `DeleteMessage` share
the remaining ~0.65 s, so each record is already on its destination queue when the poll that reads
it is issued. Nothing is withheld and nothing is slow.

What the replay's `Check timed out after 60.0s` measures is the check's OWN client-side waiting, not
a missing delivery: its two unconditional 45 s absence windows alone are 90 s, every
`ReceiveMessage` in them finds the queue empty, and an empty poll is `WaitTimeSeconds` of waiting
the emulator must honour ("the duration (in seconds) for which the call waits for a message to
arrive in the queue before returning", `ReceiveMessageRequest$WaitTimeSeconds`). No answer the
emulator can give shortens those windows below the 60 s replay cap, so this unit stays ungraded
whatever the dispatch does, and the coverage above — plus
`core/router/tests/all/s3_notification_routes_each_event_type_to_its_own_queue.rs` and
`core/router/tests/all/s3_notification_routes_event_types_to_their_own_queues_on_a_started_emulator.rs`,
committed for the two earlier reports carrying this same `Issue-Key` — is what stands in its place.
