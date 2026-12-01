Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: events__s3__sqs.s3-multi-event-type-routing-sqs
Issue-Key: events__s3__sqs.s3-multi-event-type-routing-sqs|_drain#18|Timeout|resp = sqs.receive_message(
Issue-Commit: 267739cde098f2e32a9884b7830de1850dc87929

# events__s3__sqs: the per-event-type S3 notification routing-isolation check reaches no verdict — it is cut off at the harness cap with ObjectCreated/ObjectRemoved isolation never observed

> _Note: this issue was identified against the code base at commit `267739cde098f2e32a9884b7830de1850dc87929`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutBucketNotificationConfiguration

## Description
One net-new root cause under the service heading events__s3__sqs. Cause 1 of 1: a bucket carrying two QueueConfigurations that differ only in their Events selector produces no observable routing verdict — the check is cut off at the harness cap (Error: Check timed out after 60.0s) before either leg completes.

AWS: PutBucketNotificationConfiguration with two QueueConfigurations on one bucket — Id "created" with Events ["s3:ObjectCreated:*"] -> queue A, and Id "removed" with Events ["s3:ObjectRemoved:*"] -> queue B — routes each object event to exactly the destination whose Events selector admits it. A PutObject therefore produces one notification on queue A whose Records[0].eventName starts with "ObjectCreated", and NOTHING on queue B; a subsequent DeleteObject produces one notification on queue B whose Records[0].eventName starts with "ObjectRemoved", and NOTHING on queue A. The one-off {"Service":"Amazon S3","Event":"s3:TestEvent"} handshake S3 posts when a queue is first attached is not an object event and is not counted in either direction. Smithy (S3 PutBucketNotificationConfiguration / NotificationConfiguration.QueueConfigurations -> QueueConfiguration{Id, QueueArn, Events, Filter}) models the per-destination Events selector; the delivery/isolation semantics themselves are not expressed in the model, so this is recorded behavior only.

Emulator: the check produces no verdict at all. It is terminated with `Error: Check timed out after 60.0s`, so neither the positive leg (an ObjectCreated notification on queue A, then an ObjectRemoved notification on queue B) nor either negative leg (no leak to the sibling queue) is observed. The sibling service heading is otherwise largely healthy (events__s3__sqs 36/41), so the general S3->SQS notification path does deliver; what is unobservable here is specifically the two-destination, per-event-type split. Hypothesis: one of the two legs never arrives — most plausibly the ObjectRemoved:* destination, since the emulator's ObjectRemoved notification handling is already known to diverge (open issue 20261112T091340Z-s3-sqs-a-versioned-bucket-s-objectremoved-deletemarkercreated.md covers ObjectRemoved:DeleteMarkerCreated for a different check and does not carry this check's replay key) — leaving the check blocked in its 90s per-leg poll. This is labelled a hypothesis: the replay output reports only the cutoff, not which poll was blocked.

Why: a client that fans S3 events out to per-concern consumers (an indexer on creates, a reaper on deletes) cannot establish that each consumer sees only its own event class. Against this emulator the isolation property is simply unverifiable, so an application that would over-deliver a delete to a create-only consumer — double-processing, or deleting state a create was meant to add — ships undetected.

Fix: the S3 notification dispatch path that matches an object event against each QueueConfiguration's Events selector and delivers only to the matching destination(s), and the ObjectRemoved:* event emission it depends on; plus whatever in that path makes the second (removed) destination never produce its notification. Scope is the bucket-notification configuration matcher and emitter, not the SQS SendMessage leg, which other checks in this heading exercise successfully.

Traces: events__s3__sqs.s3-multi-event-type-routing-sqs.

## Evidence
Replay verdict: [mismatch] events__s3__sqs.s3-multi-event-type-routing-sqs — `Error: Check timed out after 60.0s`. No assertion in the check was reached, so every one of its four observables is unreported.

Expected (AWS), in order:
  1. after PutObject(Key="route-me.txt"): one non-TestEvent message on the "created" queue with Records[0].eventName matching ObjectCreated*;
  2. a bounded drain of the "removed" queue returns [] (no leak);
  3. after DeleteObject(Key="route-me.txt"): one non-TestEvent message on the "removed" queue with Records[0].eventName matching ObjectRemoved*;
  4. a bounded drain of the "created" queue returns [] (no leak).

Actual (emulator): the check is terminated at the 60s harness cap with none of 1-4 observed. Its own internal budgets are 90s per positive leg and 45s per negative drain. Context: the same service heading reports 36/41 passing, so S3->SQS notification delivery is working in general; the two-destination per-event-type split is what yields no verdict.

## Steps to Reproduce
1. Create an S3 bucket and two SQS queues A and B; set on each queue a policy allowing Principal {"Service":"s3.amazonaws.com"} sqs:SendMessage on that queue's ARN, conditioned ArnEquals aws:SourceArn = the bucket ARN.
2. s3.PutBucketNotificationConfiguration(Bucket=<bucket>, NotificationConfiguration={"QueueConfigurations":[{"Id":"created","QueueArn":<A arn>,"Events":["s3:ObjectCreated:*"]},{"Id":"removed","QueueArn":<B arn>,"Events":["s3:ObjectRemoved:*"]}]}).
3. s3.PutObject(Bucket=<bucket>, Key="route-me.txt", Body=b"x"). Poll queue A (ReceiveMessage, MaxNumberOfMessages=10, WaitTimeSeconds=5), discarding any body with Event == "s3:TestEvent": expect exactly one record with eventName starting "ObjectCreated". Then drain queue B over a bounded window: expect no non-TestEvent records.
4. s3.DeleteObject(Bucket=<bucket>, Key="route-me.txt"). Poll queue B the same way: expect exactly one record with eventName starting "ObjectRemoved". Then drain queue A: expect no non-TestEvent records.
5. Observe which of steps 3/4 blocks: that identifies the destination whose selector never produces a notification.
