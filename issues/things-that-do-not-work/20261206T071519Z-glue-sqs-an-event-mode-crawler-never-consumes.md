Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: glue__sqs.deploy-glue-crawler-sqs-dlq-configured-positive glue__sqs.glue-crawler-sqs-dlq-receives-malformed-event-rejected
Issue-Key: glue__sqs.deploy-glue-crawler-sqs-dlq-configured-positive|run#27|Timeout|dlq_messages = sqs.receive_message(
Issue-Key: glue__sqs.glue-crawler-sqs-dlq-receives-malformed-event-rejected|_receive_from_dlq#30|Timeout|resp = sqs.receive_message(QueueUrl=dlq_url, MaxNumberOfMessages=1, WaitTimeSeconds=wait)
Issue-Commit: 45443fc86238feb7c1b3a26651f5d3ea34f611b0

# glue__sqs: an event-mode crawler never consumes its configured EventQueueArn, so both DLQ/malformed-event scenarios hang to the harness cap and reach no verdict

> _Note: this issue was identified against the code base at commit `45443fc86238feb7c1b3a26651f5d3ea34f611b0`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StartCrawler

## Description
One net-new root cause (Cause 1 of 1) reached through the two still-failing glue__sqs checks. Failing checks: glue__sqs.deploy-glue-crawler-sqs-dlq-configured-positive, glue__sqs.glue-crawler-sqs-dlq-receives-malformed-event-rejected.

Cause 1 of 1 — a crawler whose S3 target carries EventQueueArn (+ DlqEventQueueArn) and RecrawlPolicy.RecrawlBehavior = CRAWL_EVENT_MODE never receives or deletes anything from that event queue during a crawl, so the queue is never drained and no incremental event is ever applied to the catalog.

AWS: Smithy models the wiring but not the runtime: Glue S3Target.EventQueueArn is documented "A valid Amazon SQS ARN" and S3Target.DlqEventQueueArn "A valid Amazon dead-letter SQS ARN"; RecrawlPolicy.RecrawlBehavior value CRAWL_EVENT_MODE is documented as "crawling only the changes identified by Amazon S3 events". The per-message behavior is recorded behavior only: on each run of an event-mode crawler, Glue receives the messages sitting on the configured event queue and deletes them. A message that is not a parseable S3 event notification is deleted on the FIRST receive and discarded — it does not fail the crawl, it produces no catalog change, and it is never routed through DlqEventQueueArn (so its receive count never reaches the source queue's maxReceiveCount and the DLQ stays empty). A message that IS a well-formed S3 ObjectCreated notification for a new key under the include path is consumed the same way and produces exactly one new partition on the table that key belongs to. So after such a run: ApproximateNumberOfMessages on the event queue is 0, the DLQ holds nothing, and the crawl reports LastCrawl.Status = SUCCEEDED with the crawler back in State READY.

Emulator: neither check ever observes any of that. Both end with 'Error: Check timed out after 60.0s' — they are cut off at the harness ceiling while polling, and no draining of the event queue is ever seen. The message put on the event queue stays there (ApproximateNumberOfMessages never returns to 0), so the poll 'main queue drained of the malformed event by the crawl' never becomes true, and in the hand-wired check the follow-on assertions (no partition from the malformed event, nothing on the DLQ, exactly one extra partition from the well-formed event) are never reached at all. The crawl path evidently ignores the configured SQS event queue entirely: it neither ReceiveMessage's from it nor DeleteMessage's off it.

Why: a client that uses S3-event-driven incremental crawls (the documented CRAWL_EVENT_MODE pattern) gets a crawler that reports healthy and SUCCEEDED while its event backlog grows without bound — no partition is ever added for a new object, no event is ever discarded, and the discard-vs-DLQ contract (malformed events are dropped on first receive, never dead-lettered) cannot be relied on. There is no refusal or error to debug against: the queue simply fills.

Fix: the Glue crawler worker's event-mode stage — the crawl run must, when the S3 target carries EventQueueArn, receive from that queue, delete each message it took (including one it cannot parse as an S3 event, on first receive), apply the well-formed ones as partition additions on the matching table, and leave the DlqEventQueueArn queue untouched. This belongs in the crawler run/state machine in the Glue service, not in StartCrawler's request validation (which accepts the configuration already).

Related but NOT covering these checks: open issue 20261111T052620Z-glue-sqs-3-net-new-causes-an-event.md describes an overlapping event-queue-draining cause, but the replay did not attribute either of these two failures to it (neither is reported as OWNED), and it is not grounded in glue__sqs.glue-crawler-sqs-dlq-receives-malformed-event-rejected at all.

Traces: the two failing checks named above.

## Evidence
Expected (AWS), after starting an event-mode crawler whose S3 target carries EventQueueArn + DlqEventQueueArn with one unparseable message queued:
  - glue.get_crawler(Name=<crawler>)['Crawler']['LastCrawl']['Status'] == 'SUCCEEDED', State back to 'READY'
  - sqs.get_queue_attributes(QueueUrl=<event queue>, AttributeNames=['ApproximateNumberOfMessages'])['Attributes']['ApproximateNumberOfMessages'] == '0'  (the message was deleted on first receive)
  - sqs.receive_message(QueueUrl=<dlq>) returns no message carrying that body
  - glue.get_partitions(...) unchanged by the malformed event; +1 partition after a well-formed s3:ObjectCreated event for a new dt= key

Actual (emulator), from the behavioral replay:
  [mismatch] glue__sqs.deploy-glue-crawler-sqs-dlq-configured-positive
  Error: Check timed out after 60.0s
      (cut off inside _poll_until(description='main queue drained of the malformed event by the crawl'); the queue depth never reaches 0)
  [mismatch] glue__sqs.glue-crawler-sqs-dlq-receives-malformed-event-rejected
  Error: Check timed out after 60.0s
      (cut off before the 'malformed message should have been drained from the event queue' / DLQ-absence / +1-partition assertions are ever evaluated)

No error code or status diverges here — the divergence is an absence: the crawl performs no ReceiveMessage/DeleteMessage against the configured EventQueueArn, so no observable state ever changes.

## Steps to Reproduce
1. Create an S3 bucket and put an object under data/table1/dt=2024-01-01/data.csv.
2. Create two SQS queues: an event queue and a DLQ; read the event queue's QueueArn and the DLQ's QueueArn.
3. Create an IAM role trusted by glue.amazonaws.com with s3:GetObject/s3:ListBucket on the bucket and sqs:ReceiveMessage/DeleteMessage/GetQueueAttributes/PurgeQueue etc. on both queue ARNs.
4. Create a Glue database, then glue.create_crawler(Name=<crawler>, Role=<role arn>, DatabaseName=<db>, Targets={'S3Targets':[{'Path':'s3://<bucket>/data/','EventQueueArn':<event queue arn>,'DlqEventQueueArn':<dlq arn>}]}, RecrawlPolicy={'RecrawlBehavior':'CRAWL_EVENT_MODE'}, SchemaChangePolicy={'UpdateBehavior':'UPDATE_IN_DATABASE','DeleteBehavior':'LOG'}).
5. glue.start_crawler(Name=<crawler>) and poll get_crawler until State == 'READY' (first, full-listing crawl).
6. sqs.send_message(QueueUrl=<event queue url>, MessageBody='{"not_an_s3_event": true, "marker": "probe"}'), confirm ApproximateNumberOfMessages >= 1.
7. glue.start_crawler(Name=<crawler>) again and wait for READY, then poll ApproximateNumberOfMessages on the event queue — observe it never returns to 0 (AWS: the crawl deletes the message on first receive).
8. sqs.receive_message on the DLQ — AWS: nothing; the emulator never reaches this state because the message is still on the source queue.
9. Repeat with the same wiring deployed as a CloudFormation stack (AWS::SQS::Queue + RedrivePolicy, AWS::S3::Bucket NotificationConfiguration, AWS::Glue::Crawler with the two queue ARNs) for the deploy-path variant.
