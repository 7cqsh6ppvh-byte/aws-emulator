Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: glue__sqs.deploy-glue-crawler-sqs-dlq-configured-positive glue__sqs.glue-crawler-sqs-dlq-receives-malformed-event-rejected
Issue-Key: glue__sqs.deploy-glue-crawler-sqs-dlq-configured-positive|run#27|Timeout|dlq_messages = sqs.receive_message(
Issue-Key: glue__sqs.glue-crawler-sqs-dlq-receives-malformed-event-rejected|_receive_from_dlq#30|Timeout|resp = sqs.receive_message(QueueUrl=dlq_url, MaxNumberOfMessages=1, WaitTimeSeconds=wait)
Issue-Commit: 35621bf67a22284a0d10fa78865009c21a25c4ab

# glue__sqs: an event-mode crawler with an EventQueueArn/DlqEventQueueArn never consumes its SQS event queue, so both DLQ-vs-discard checks reach no verdict

> _Note: this issue was identified against the code base at commit `35621bf67a22284a0d10fa78865009c21a25c4ab`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StartCrawler

## Description
One net-new root cause (Cause 1 of 1) reached through the two glue__sqs crawler event-queue/DLQ checks; both fail the same way and share the cause.

Cause 1 of 1 — a crawler whose S3 target carries EventQueueArn and DlqEventQueueArn, with RecrawlPolicy.RecrawlBehavior=CRAWL_EVENT_MODE, never consumes the messages on its event queue during a crawl, so neither the discard contract nor the incremental catalog update ever becomes observable. Failing checks: glue__sqs.deploy-glue-crawler-sqs-dlq-configured-positive, glue__sqs.glue-crawler-sqs-dlq-receives-malformed-event-rejected.

AWS: Smithy models the inputs — S3Target.EventQueueArn ('A valid Amazon SQS ARN') and S3Target.DlqEventQueueArn ('A valid Amazon dead-letter SQS ARN'), and RecrawlPolicy.RecrawlBehavior enum value CRAWL_EVENT_MODE ('crawling only the changes identified by Amazon S3 events') — but models no runtime behavior, so the rest is recorded behavior only (see Glue Developer Guide, "Accelerating crawls using Amazon S3 event notifications"). A started crawl in CRAWL_EVENT_MODE receives from the configured event queue: a message that does not parse as an S3 event notification is deleted on its FIRST receive and discarded — it does not fail the crawl (LastCrawl.Status stays SUCCEEDED), it creates no table or partition, it never exhausts maxReceiveCount and therefore never appears on the DlqEventQueueArn queue. After the crawl the event queue's ApproximateNumberOfMessages is 0 and the DLQ is empty. A well-formed S3 event queued afterwards is still consumed by the next crawl and adds exactly the partition for the key it names. This holds both for a hand-created crawler and for the same crawler deployed by CloudFormation.

Emulator: neither check reaches any of those observations — each ends 'Error: Check timed out after 60.0s' while polling, the only detail the replay carries. Nothing is observed draining the event queue and nothing is observed on the DLQ. Hypothesis: the crawl has no event-queue consumer at all, so the queued message stays visible forever and every poll for 'queue drained' / 'crawler back to READY after an event-mode run' loops to the harness budget; the status/queue reads themselves answer normally, so the client sees a healthy crawler and a queue that never empties.

Why: a client that wires S3 event notifications into a crawler to drive incremental crawls gets messages that accumulate on the event queue, a DLQ that never fills, and a catalog that never picks up the new prefixes — with no refusal or error anywhere to diagnose. The DLQ-vs-discard distinction (unparseable events are discarded, not dead-lettered) cannot be relied on in either direction.

Fix: the Glue crawler worker's event-mode stage in services/service-com-amazonaws-glue-awsglue — during a CRAWL_EVENT_MODE crawl, receive from the S3 target's EventQueueArn queue, delete a message that cannot be parsed as an S3 event notification on first receive without failing the crawl and without sending it to DlqEventQueueArn, apply the well-formed events to the catalog (table/partition updates), and return the crawler to READY with LastCrawl.Status SUCCEEDED.

Related but NOT attributed to these failures by the replay: open issue 20261111T052620Z-glue-sqs-3-net-new-causes-an-event.md (its Cause 3 describes the same event-queue drain for deploy-glue-crawler-sqs-dlq-configured-positive, and its Cause 1 the event-mode table naming); the replay did not mark either check as owned by it, and glue__sqs.glue-crawler-sqs-dlq-receives-malformed-event-rejected is not covered there at all.

Traces: the two checks above.

## Evidence
Cause 1 — expected (AWS):
  * after the crawl, sqs.get_queue_attributes(event queue, ApproximateNumberOfMessages) == 0 (the unparseable message was deleted on first receive);
  * the DLQ named by DlqEventQueueArn receives nothing containing that message;
  * get_crawler(...).Crawler.LastCrawl.Status == 'SUCCEEDED' and the crawl adds no partition for the malformed event;
  * a well-formed S3 event queued afterwards is consumed by the next crawl and raises the table's partition count by exactly one.

Actual (emulator) — both checks produce only a timeout, with no drain and no DLQ observation:
  [mismatch] glue__sqs.deploy-glue-crawler-sqs-dlq-configured-positive
  Error: Check timed out after 60.0s
  [mismatch] glue__sqs.glue-crawler-sqs-dlq-receives-malformed-event-rejected
  Error: Check timed out after 60.0s

## Steps to Reproduce
A. Hand-wired (glue-crawler-sqs-dlq-receives-malformed-event-rejected):
1. Create a bucket and put data/table1/dt=2024-01-01/data.csv.
2. Create two SQS queues (event queue, DLQ) and a role trusting glue.amazonaws.com with s3 read plus sqs Receive/Delete/GetQueueAttributes/GetQueueUrl/ListQueueTags/SendMessage/PurgeQueue/ListDeadLetterSourceQueues/SetQueueAttributes on both queue ARNs.
3. glue.create_database; glue.create_crawler(Targets={'S3Targets':[{'Path':'s3://<bucket>/data/','EventQueueArn':<evq arn>,'DlqEventQueueArn':<dlq arn>}]}, RecrawlPolicy={'RecrawlBehavior':'CRAWL_EVENT_MODE'}).
4. start_crawler, wait for State READY, assert LastCrawl.Status SUCCEEDED, one table, one partition.
5. sqs.send_message(event queue, '{"not_an_s3_event": true, ...}'); start_crawler again and wait for READY.
6. Observe: ApproximateNumberOfMessages on the event queue never returns to 0, the crawler never completes the event-mode run within budget, and the DLQ stays empty — the check cannot reach its assertions.
7. Send a well-formed S3 ObjectCreated:Put event for a new key and crawl again: the partition count never becomes 2.

B. CloudFormation-deployed (deploy-glue-crawler-sqs-dlq-configured-positive): deploy a stack with the bucket (with a QueueConfigurations notification to the event queue), the event queue (RedrivePolicy maxReceiveCount 1 to the DLQ), the DLQ, the queue policy, the Glue role, the database and an AWS::Glue::Crawler whose S3 target carries EventQueueArn and DlqEventQueueArn with RecrawlBehavior CRAWL_EVENT_MODE; put an object, crawl once, then send the malformed message and crawl again — the event queue is never drained.

## Resolution

Cause 1 of 1 is DECLINED as not a defect, and the behaviour it asks for is now pinned by
`core/router/tests/all/glue_event_mode_crawl_discards_an_unreadable_event.rs`. The hypothesis in
the Description above — that the crawl has no event-queue consumer — does not reproduce: the
event-mode stage in `services/service-com-amazonaws-glue-awsglue/src/state/crawl_event_source.rs`
receives from every `EventQueueArn` a target names, deletes each message it received, reads no
change out of a body that is no object-change notification, publishes nothing to the
`DlqEventQueueArn` queue, and the crawl still comes to rest `SUCCEEDED`.

How that was established, so a later reader can re-verify it:

1. Making the crawl publish the unreadable body to the target's `DlqEventQueueArn` queue (an
   experiment, reverted) stopped both checks timing out and carried them straight to their FINAL
   assertions, which the replay then quoted: "the crawler discards an unparseable event; it must
   not reach the DLQ" (`deploy-glue-crawler-sqs-dlq-configured-positive`, `run#27`) and "a
   malformed event must not be routed to the DLQ" (`glue-crawler-sqs-dlq-receives-malformed-event-
   rejected`, `run#31`). Reaching those lines means every earlier observation of both flows — the
   stack reaching CREATE_COMPLETE, the first crawl's table and partition, the queued malformed body,
   the drain back to `ApproximateNumberOfMessages` 0, the crawler back to READY/SUCCEEDED, the
   partition counts — already passes against this emulator, and that the recorded contract is the
   discard the emulator implements.
2. Shortening the owed `RUNNING` -> `READY` crawl transition to ~0 s (also reverted), so the
   emulator contributed almost no wall clock, left the verdict byte-for-byte unchanged: both checks
   still spend the harness's 60 s cap inside their own dead-letter `ReceiveMessage` window, which
   only ends early when a message appears on a queue a correct crawl never publishes to. Making
   every `ReceiveMessage` return immediately regardless of `WaitTimeSeconds` (reverted) did not
   change it either, so that window is bounded by the client's wall clock and cannot be shortened
   from the server side.
