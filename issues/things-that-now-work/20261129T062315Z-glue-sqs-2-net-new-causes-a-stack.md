Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: glue__sqs.deploy-stack-update-changes-sqs-queue-arn-positive glue__sqs.deploy-glue-crawler-sqs-dlq-configured-positive glue__sqs.glue-crawler-sqs-dlq-receives-malformed-event-rejected
Issue-Key: glue__sqs.deploy-stack-update-changes-sqs-queue-arn-positive|_update_stack_and_wait#33|AssertionError|raise AssertionError(f"Stack update {stack_name} ended in {status}")
Issue-Key: glue__sqs.deploy-glue-crawler-sqs-dlq-configured-positive|run#27|Timeout|dlq_messages = sqs.receive_message(
Issue-Key: glue__sqs.glue-crawler-sqs-dlq-receives-malformed-event-rejected|_receive_from_dlq#30|Timeout|resp = sqs.receive_message(QueueUrl=dlq_url, MaxNumberOfMessages=1, WaitTimeSeconds=wait)
Issue-Commit: 798f67ffb775183b97b658c218b191e883662a98

# glue__sqs: 2 net-new causes — a stack UPDATE that repoints the S3 notification and the crawler's EventQueueArn at a second queue ends UPDATE_ROLLBACK_COMPLETE, and an event-mode crawler with a DlqEventQueueArn never settles when an unparseable message sits on its event queue

> _Note: this issue was identified against the code base at commit `798f67ffb775183b97b658c218b191e883662a98`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
UpdateStack, StartCrawler

## Description
Two net-new root causes in the glue__sqs CloudFormation + event-mode-crawler path. Neither of the three failing checks below is marked ALREADY FILED, and none is marked OWNED by an open issue in this replay, so they are bundled here. A fixer must close BOTH causes before submitting.

=== Cause 1 of 2: a CloudFormation stack UPDATE that repoints an S3 bucket NotificationConfiguration and an AWS::Glue::Crawler S3Target.EventQueueArn from one SQS queue to a second one is rejected and rolled back instead of applied. ===

AWS: Smithy (cloudformation) — StackStatus is the enum CREATE_IN_PROGRESS|CREATE_FAILED|CREATE_COMPLETE|ROLLBACK_IN_PROGRESS|ROLLBACK_FAILED|ROLLBACK_COMPLETE|DELETE_*|UPDATE_IN_PROGRESS|UPDATE_COMPLETE_CLEANUP_IN_PROGRESS|UPDATE_COMPLETE|UPDATE_FAILED|UPDATE_ROLLBACK_IN_PROGRESS|UPDATE_ROLLBACK_FAILED|UPDATE_ROLLBACK_COMPLETE_CLEANUP_IN_PROGRESS|UPDATE_ROLLBACK_COMPLETE|REVIEW_IN_PROGRESS|IMPORT_*; UpdateStack accepts the revised template and drives a stack whose every changed resource updates successfully to UPDATE_COMPLETE (via UPDATE_IN_PROGRESS and UPDATE_COMPLETE_CLEANUP_IN_PROGRESS), and only reaches UPDATE_ROLLBACK_COMPLETE when at least one resource update was itself refused. Smithy (glue) — S3Target{Path, Exclusions, ConnectionName, SampleSize, EventQueueArn, DlqEventQueueArn}, where EventQueueArn is documented as 'A valid Amazon SQS ARN. For example, arn:aws:sqs:region:account:sqs'; RecrawlPolicy.RecrawlBehavior CRAWL_EVENT_MODE 'specifies crawling only the changes identified by Amazon S3 events'. Beyond those shapes this is recorded behavior only: on AWS the two changed properties in this template — the bucket's single QueueConfiguration Queue ARN and the crawler's Targets.S3Targets[0].EventQueueArn — are both in-place updates of existing resources (AWS::S3::Bucket and AWS::Glue::Crawler), both succeed, the stack settles at UPDATE_COMPLETE, and the rewire takes effect so a post-update s3:ObjectCreated event is delivered only to the second queue and consumed by the next event-mode crawl.

Emulator: this replay gets markedly further than it used to — CreateStack reaches CREATE_COMPLETE, the first full crawl returns the crawler to State READY with LastCrawl.Status SUCCEEDED and one partition, and the second (event-mode) crawl consumes the pre-update event from queue 1, raises the partition count to 2 and drains ApproximateNumberOfMessages back to 0 — and then UpdateStack with the rewired template settles at StackStatus 'UPDATE_ROLLBACK_COMPLETE'. The check's own assertion reports it verbatim: 'AssertionError: Stack update <stack-name> ended in UPDATE_ROLLBACK_COMPLETE'. The stack name in that message is a per-run generated value and is not part of the requirement; the requirement is the terminal status. No API call returned an error code, so the replay output does not name which resource update was refused; the only two resources whose properties change between the two templates are the AWS::S3::Bucket NotificationConfiguration QueueConfigurations[0].Queue and the AWS::Glue::Crawler Targets.S3Targets[0].EventQueueArn. Hypothesis: one or both of those resource types has no in-place UPDATE path (or rejects the changed property), so the change set fails and the stack rolls back. NOTE: the open issue 20261118T221152Z-glue-sqs-a-cloudformation-stack-update-that-repoints.md records the SAME check from an earlier replay, where it hung with no verdict at all ('Check timed out after 60.0s'); its Issue-Key binds that timeout signature and this replay did not mark the check as owned by it. The failure signature is now a settled, refused UpdateStack, which is net-new and recorded here.

Why: a client that redirects an S3 -> SQS -> Glue crawler pipeline onto a new queue by updating its CloudFormation stack gets the update refused and silently reverted. Infrastructure-as-code callers treat UPDATE_ROLLBACK_COMPLETE as 'my change was rejected, the old wiring is still live', so the pipeline keeps publishing to and crawling from the retired queue; post-update objects are never catalogued (GetPartitions keeps answering the pre-update count) and the retired queue keeps accumulating. Worse, no error code or message says which property was unacceptable, so the caller has nothing to correct.

Fix: the CloudFormation UpdateStack resource-update path — specifically the AWS::S3::Bucket provider's handling of a changed NotificationConfiguration.QueueConfigurations[].Queue and the AWS::Glue::Crawler provider's handling of a changed Targets.S3Targets[].EventQueueArn — must apply both as successful in-place updates to live state and settle the stack at UPDATE_COMPLETE. The glue crawler state must end up carrying the new EventQueueArn, and the bucket's notification state the new queue ARN, so the subsequent event-mode crawl reads from the newly named queue.

Traces: glue__sqs.deploy-stack-update-changes-sqs-queue-arn-positive.

=== Cause 2 of 2: an event-mode crawler configured with a DlqEventQueueArn never settles when an unparseable, non-S3-event message is sitting on its event queue — the flow reaches no verdict at all. ===

AWS: Smithy (glue) — S3Target.DlqEventQueueArn is documented as 'A valid Amazon dead-letter SQS ARN. For example, arn:aws:sqs:region:account:deadLetterQueue'; RecrawlPolicy.RecrawlBehavior CRAWL_EVENT_MODE 'specifies crawling only the changes identified by Amazon S3 events'; Crawler.State is the enum READY|RUNNING|STOPPING and LastCrawlInfo.Status the enum SUCCEEDED|CANCELLED|FAILED. Beyond those shapes this is recorded behavior only: on AWS a CRAWL_EVENT_MODE crawl that finds a message on its EventQueueArn which is not a parseable S3 event notification receives and DELETES that message on the first receive and discards it — it does not fail the crawl (the crawler returns to State READY with LastCrawl.Status SUCCEEDED), it creates no partition from it, it does not leave it on the source queue as a poison message (GetQueueAttributes ApproximateNumberOfMessages returns to 0), and because it is deleted on first receive it never exhausts a receive count and so is never routed to the DlqEventQueueArn queue. A well-formed S3 event queued afterwards is still processed normally and adds its partition, leaving the DLQ empty. Every assertion in both flows is therefore evaluated and each check reaches a pass/fail decision.

Emulator: both checks produce no AWS error, no non-2xx and no assertion failure — they make no progress to a verdict and are cut off at the harness cap with 'Error: Check timed out after 60.0s'. Because nothing was ever refused, the replay output does not pin which poll stalls. For glue__sqs.deploy-glue-crawler-sqs-dlq-configured-positive the flow polls, in order: CFN DescribeStacks for CREATE_COMPLETE, glue GetCrawler for Crawler.State READY after StartCrawler (first full crawl), SQS GetQueueAttributes ApproximateNumberOfMessages >= 1 for the malformed message, GetCrawler for READY after the second StartCrawler, GetQueueAttributes for ApproximateNumberOfMessages == 0 (the crawl draining the malformed event), then a bounded ReceiveMessage window on the DLQ asserting the malformed body never appears. For glue__sqs.glue-crawler-sqs-dlq-receives-malformed-event-rejected the same shape is driven through the plain APIs (CreateBucket/CreateQueue x2/IAM role/CreateDatabase/CreateCrawler with S3Targets[0].EventQueueArn + DlqEventQueueArn) across three StartCrawler/GetCrawler-to-READY cycles, with GetPartitions counts 1, 1 and 2 and two ReceiveMessage probes on the DLQ. The shared, emulator-side requirement neither check can get past is that an event-mode crawl which encounters an unparseable message on its event queue still settles: the crawler returns to READY with LastCrawl.Status SUCCEEDED and the message is gone from the event queue. Related context: the open issues 20261113T104338Z-glue-sqs-2-net-new-causes-an-event.md and 20261111T052620Z-glue-sqs-3-net-new-causes-an-event.md describe other event-mode-crawl defects (events not deleted, tables mis-named) and the fixed issue 20261122T104827Z-glue-sqs-an-event-mode-crawler-fed-two.md covered a well-formed two-event crawl that reached no verdict; none of them covers the unparseable-message path, and this replay marked none of these two checks as owned.

Why: a client that puts a DlqEventQueueArn on an event-mode crawler is buying a defined answer to one question — what happens to a message the crawler cannot parse. Against this emulator it gets no answer at all: the flow hangs rather than returning a crawl status, so the caller cannot tell whether the bad message was discarded, left on the queue as a permanent poison pill that breaks every future crawl, or shunted to the DLQ. A hang is the one outcome a caller cannot program against, and it also hides whether the DLQ wiring does anything.

Fix: the glue crawler run executor's CRAWL_EVENT_MODE path — the stage that receives from S3Targets[].EventQueueArn and parses each body as an S3 event notification — must tolerate a body that is not a parseable S3 event: delete it from the source queue on first receive, discard it without creating a partition, never republish it to S3Targets[].DlqEventQueueArn, and finish the run so the crawler returns to State READY with LastCrawl.Status SUCCEEDED; a subsequent well-formed event must still be processed. This must hold both for a crawler created directly through CreateCrawler and for one materialised by the AWS::Glue::Crawler CloudFormation provider.

Traces: glue__sqs.deploy-glue-crawler-sqs-dlq-configured-positive, glue__sqs.glue-crawler-sqs-dlq-receives-malformed-event-rejected.

## Evidence
Replay output (behavioral suite, section ### glue__sqs — 49/52 passed, 3 failed):

  [mismatch] glue__sqs.deploy-stack-update-changes-sqs-queue-arn-positive
    Error: File "check_glue__sqs_deploy_stack_update_changes_sqs_queue_arn_positive.py", line 70, in run
      _update_stack_and_wait(ctx, stack["stack_name"], json.dumps(template_v2))
    File "check_glue__sqs_deploy_stack_update_changes_sqs_queue_arn_positive.py", line 346, in _update_stack_and_wait
      raise AssertionError(f"Stack update {stack_name} ended in {status}")
    AssertionError: Stack update sim2real-xsvc-stk-769ff32ef012 ended in UPDATE_ROLLBACK_COMPLETE

  [mismatch] glue__sqs.deploy-glue-crawler-sqs-dlq-configured-positive
    Error: Check timed out after 60.0s

  [mismatch] glue__sqs.glue-crawler-sqs-dlq-receives-malformed-event-rejected
    Error: Check timed out after 60.0s

CAUSE 1 — expected (AWS):
  - CreateStack -> DescribeStacks StackStatus 'CREATE_COMPLETE'. (Observed: reached.)
  - First full crawl -> GetCrawler Crawler.State 'READY', Crawler.LastCrawl.Status 'SUCCEEDED', GetPartitions returns 1 partition. (Observed: reached.)
  - Pre-update event lands on queue 1, next CRAWL_EVENT_MODE crawl consumes it -> 2 partitions, GetQueueAttributes ApproximateNumberOfMessages back to '0'. (Observed: reached.)
  - UpdateStack with the template whose bucket NotificationConfiguration QueueConfigurations[0].Queue AND crawler Targets.S3Targets[0].EventQueueArn both resolve to queue 2's Arn -> DescribeStacks StackStatus 'UPDATE_COMPLETE'.
  - A post-update object's s3:ObjectCreated event appears ONLY on queue 2 while queue 1 stays at '0'; the next crawl raises the partition count to 3 and drains queue 2.
CAUSE 1 — actual (emulator):
  - DescribeStacks StackStatus settles at 'UPDATE_ROLLBACK_COMPLETE' (a member of the modelled StackStatus enum, but the terminal status AWS uses only when a resource update was refused). The update is reverted, so steps after it are never evaluated.
  - No operation returned an error code or non-2xx, so nothing names the refused resource. The only properties that differ between template v1 and v2 are AWS::S3::Bucket NotificationConfiguration.QueueConfigurations[0].Queue and AWS::Glue::Crawler Targets.S3Targets[0].EventQueueArn (both Fn::GetAtt [Queue1|Queue2, 'Arn']).
  - The stack name 'sim2real-xsvc-stk-769ff32ef012' is a per-run generated value, not a requirement.

CAUSE 2 — expected (AWS), both checks:
  - A crawler with Targets.S3Targets[0] = {Path: s3://<bucket>/data/, EventQueueArn: <event queue arn>, DlqEventQueueArn: <dlq arn>} and RecrawlPolicy.RecrawlBehavior 'CRAWL_EVENT_MODE' runs a first full crawl: GetCrawler Crawler.State 'READY', Crawler.LastCrawl.Status 'SUCCEEDED', one table and one partition.
  - SendMessage puts an unparseable body ('{"not_an_s3_event": true, "marker": ...}') on the event queue; GetQueueAttributes ApproximateNumberOfMessages >= 1.
  - The next crawl SETTLES: Crawler.State returns to 'READY' with LastCrawl.Status 'SUCCEEDED', GetPartitions is unchanged (no partition from a malformed event), and GetQueueAttributes ApproximateNumberOfMessages returns to '0' — the message was deleted on first receive.
  - ReceiveMessage on the DlqEventQueueArn queue never yields a body containing that marker, during the malformed run and during the later well-formed run.
  - A well-formed S3 event notification queued afterwards is still processed: the next crawl succeeds and GetPartitions returns 2.
CAUSE 2 — actual (emulator), both checks:
  - No verdict at all. No API call returned an error code or a non-2xx status; neither check made progress and both were cut at the harness cap after 60.0s, so not one of the assertions above was ever evaluated.
  - The timeout value (60.0s) and the harness cap are per-run properties of the runner, not requirements; the requirement being violated is that an event-mode crawl which meets an unparseable message on its event queue still settles — crawler back to State READY with LastCrawl.Status SUCCEEDED, the message drained from the event queue, nothing on the DLQ.

## Steps to Reproduce
Build and boot the emulator from this checkout (cloudformation, glue, s3, iam, sts and sqs all serve), then:

CAUSE 1 — UpdateStack rewire rolled back:
1. CreateStack (Capabilities CAPABILITY_IAM, CAPABILITY_NAMED_IAM) with a template containing: two AWS::SQS::Queue resources (Queue1, Queue2); one AWS::SQS::QueuePolicy per queue allowing Principal Service s3.amazonaws.com Action sqs:SendMessage on that queue's Fn::GetAtt Arn, conditioned ArnLike aws:SourceArn = the bucket arn; an AWS::S3::Bucket (DependsOn both queue policies) whose NotificationConfiguration has one QueueConfiguration {Event 's3:ObjectCreated:*', Queue: Fn::GetAtt [Queue1, Arn]}; an AWS::IAM::Role trusted by glue.amazonaws.com with the AWSGlueServiceRole managed policy plus an inline policy granting sqs:ReceiveMessage/DeleteMessage/GetQueueAttributes/GetQueueUrl/SetQueueAttributes/PurgeQueue on both queue Arns and s3:GetObject/s3:ListBucket on the bucket; an AWS::Glue::Database; and an AWS::Glue::Crawler (DependsOn the database) with Targets.S3Targets[0] = {Path: s3://<bucket>/data/, EventQueueArn: Fn::GetAtt [Queue1, Arn]}, RecrawlPolicy.RecrawlBehavior 'CRAWL_EVENT_MODE', SchemaChangePolicy {UpdateBehavior UPDATE_IN_DATABASE, DeleteBehavior LOG}. Outputs expose both queue URLs. Poll DescribeStacks to CREATE_COMPLETE.
2. PutObject data/dt=2023-01-01/file1.csv; StartCrawler; poll GetCrawler to Crawler.State 'READY'; assert LastCrawl.Status 'SUCCEEDED' and GetPartitions returns 1.
3. PutObject data/dt=2023-01-02/file2.csv; poll SQS GetQueueAttributes ApproximateNumberOfMessages on Queue1 until >= 1; StartCrawler; wait READY; assert 2 partitions; poll Queue1 until ApproximateNumberOfMessages == 0.
4. UpdateStack with the SAME template except that BOTH the bucket's NotificationConfiguration Queue and the crawler's S3Target.EventQueueArn resolve to Fn::GetAtt [Queue2, Arn]; poll DescribeStacks until the status is terminal.
   Expected: StackStatus 'UPDATE_COMPLETE'. Observed: StackStatus 'UPDATE_ROLLBACK_COMPLETE' — the rewire is refused and reverted, with no error code naming the resource.
5. (Would then follow on AWS: PutObject data/dt=2023-01-03/file3.csv is delivered only to Queue2, Queue1 stays at 0, and the next crawl reaches 3 partitions.)

CAUSE 2 — unparseable event-queue message never settles:
6. CloudFormation form: deploy a stack with one AWS::SQS::Queue event queue, one AWS::SQS::Queue DLQ, their queue policies, a notifying AWS::S3::Bucket, a glue-trusted AWS::IAM::Role, an AWS::Glue::Database and an AWS::Glue::Crawler whose Targets.S3Targets[0] carries Path, EventQueueArn (the event queue) and DlqEventQueueArn (the DLQ), with RecrawlPolicy.RecrawlBehavior 'CRAWL_EVENT_MODE'. PutObject data/dt=2023-01-01/file1.csv, StartCrawler, wait READY, assert LastCrawl.Status 'SUCCEEDED'.
7. SendMessage on the event queue with MessageBody '{"not_an_s3_event": true, "marker": "sim2real-malformed-probe"}'; poll GetQueueAttributes until ApproximateNumberOfMessages >= 1.
8. StartCrawler; poll GetCrawler for Crawler.State 'READY'.
   Expected: it returns to READY with LastCrawl.Status 'SUCCEEDED', GetQueueAttributes ApproximateNumberOfMessages returns to '0', GetPartitions is unchanged, and repeated ReceiveMessage on the DLQ never yields a body containing that marker. Observed: the flow never advances to a verdict and is cut off at the harness cap with no error returned by any call.
9. API-only form: CreateBucket, PutObject data/table1/dt=2024-01-01/data.csv, CreateQueue x2 (event queue + DLQ), create a glue-trusted role with SQS and S3 access, CreateDatabase, CreateCrawler with S3Targets[0] = {Path, EventQueueArn, DlqEventQueueArn} and CRAWL_EVENT_MODE; StartCrawler/wait READY (1 table, 1 partition); SendMessage the malformed body; StartCrawler/wait READY (still 1 partition, event queue drained to 0, DLQ empty); PutObject data/table1/dt=2024-01-02/data.csv and SendMessage a well-formed S3 event notification for it; StartCrawler/wait READY (2 partitions, DLQ still empty). Observed: same hang, no verdict.
10. Or re-replay: glue__sqs.deploy-stack-update-changes-sqs-queue-arn-positive, glue__sqs.deploy-glue-crawler-sqs-dlq-configured-positive, glue__sqs.glue-crawler-sqs-dlq-receives-malformed-event-rejected.
