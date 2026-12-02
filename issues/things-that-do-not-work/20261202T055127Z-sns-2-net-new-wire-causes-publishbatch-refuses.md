Issue-Source: trace-sweep-divergence
Issue-Trace: publish-batch-every-entry-refused-answers-200
Issue-Step: task#2
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: publish-batch-every-entry-refused-answers-200 publish-batch-refused-entries-beside-accepted sns-cnt-topic-subscription-counters-settle
Issue-Shape-Id: com.amazonaws.sns#AmazonSimpleNotificationService
Issue-Key: sns|PublishBatch|2xx->4xx|$.PublishBatchResponse
Issue-Key: sns|PublishBatch|2xx->4xx|status
Issue-Key: sns|GetTopicAttributes|2xx->2xx|$.GetTopicAttributesResponse.GetTopicAttributesResult.Attributes.entry[*].value
Issue-Commit: 4c1e7bc2cf305f6e085e38a00e686bb7a861d42f

# sns: 2 net-new wire causes — PublishBatch refuses an all-entries-invalid batch instead of 200 with per-entry Failed rows, and a topic subscription counter never settles to 0

> _Note: this issue was identified against the code base at commit `4c1e7bc2cf305f6e085e38a00e686bb7a861d42f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PublishBatch

## Description
Two net-new root causes found by replaying the wire fixture corpus against the SNS query-protocol surface. Both are sns; neither is owned by an open issue's replay key.

Cause 1 of 2: PublishBatch refuses the whole call with HTTP 400 InvalidParameter when a batch's entries carry per-entry parameter faults, instead of answering HTTP 200 with a PublishBatchResponse whose Failed list holds one row per refused entry — including the case where NO entry is accepted and the case where accepted entries travel beside refused ones.
  AWS: Smithy: PublishBatch(TopicArn: topicARN required, PublishBatchRequestEntries: PublishBatchRequestEntryList required) -> PublishBatchResponse{Successful: PublishBatchResultEntryList, Failed: BatchResultErrorEntryList}. The modeled call-level errors are the batch-WIDE classes — EmptyBatchRequestException (EmptyBatchRequest, 400), BatchEntryIdsNotDistinctException (BatchEntryIdsNotDistinct, 400), TooManyEntriesInBatchRequestException (TooManyEntriesInBatchRequest, 400), BatchRequestTooLongException (BatchRequestTooLong, 400), InvalidBatchEntryIdException (400), NotFoundException (NotFound, 404), AuthorizationErrorException (AuthorizationError, 403) — while InvalidParameterException (awsQueryError code InvalidParameter, 400) is reserved for request-level parameter faults. The recordings show the per-ENTRY parameter classes answered at HTTP 200 with a BatchResultErrorEntry per offending entry: {Id: <the entry's own Id, echoed from the request>, Code: 'InvalidParameter', SenderFault: 'true', Message: <the same sentence single-entry Publish uses for that parameter>}, with Successful empty when every entry is refused and carrying the accepted entries (each with its own MessageId) otherwise. The Message strings are FIXED text per fault class — 'Invalid parameter: Empty message' (empty Message), 'Invalid parameter: Subject' (Subject rejected), 'Invalid parameter: Message Structure - No default entry in JSON message body' (MessageStructure=json without a 'default' key); the only variable part of a row is Id, taken from the request entry. The ResponseMetadata.RequestId is per-call and not a requirement.
  Emulator: the call is refused HTTP 400 and no PublishBatchResponse body is produced at all ($.PublishBatchResponse missing), so neither Failed nor Successful ever exists; the per-entry sentence is hoisted to the call level as a request-level InvalidParameter refusal. This holds both when every entry is invalid and when valid entries accompany invalid ones, so the accepted entries are never published either.
  Why: a client that batches publishes loses every well-formed message in the batch as soon as one entry is malformed, and never sees the Successful/Failed partition the batch contract is built on. Code that reads response['Failed'] to retry only the bad entries takes an exception path instead, and partial-failure handling can never be exercised; PublishBatch becomes indistinguishable from Publish in failure semantics.
  Fix: PublishBatch's handler and its entry validation — move these parameter checks inside the per-entry loop and append a BatchResultErrorEntry (the entry's Id, Code=InvalidParameter, SenderFault=true, the Publish-equivalent sentence) instead of raising InvalidParameterException for the call; the response serializer must emit both Successful and Failed at HTTP 200, including with Successful empty. Only the batch-wide classes listed above may abort the call. Do NOT swing the whole surface to per-entry: open issues 20261129T214620Z-sns-4-net-new-causes-publishbatch-answers-200.md and 20261129T214620Z-sns-sqs-2-net-new-causes-publishbatch-demotes.md record the classes AWS genuinely refuses request-level (FIFO MessageGroupId presence, over-128-character group/dedup ids, un-castable Number message attributes), and 20261130T002103Z-sns-publishbatch-does-not-refuse-a-fifo-batch-whose.md records the FIFO required-id refusal; those must keep aborting the call. Related open issue 20261130T204659Z-sns-publishbatch-still-refuses-the-whole-call-for.md describes the same defect from the BEHAVIORAL corpus and carries no wire replay key, so it does not cover these fixture steps; closing it does not close this one unless these fixtures replay clean.
  Traces: publish-batch-every-entry-refused-answers-200#task#2 (every entry refused; expected 200 with three Failed rows and Successful empty) and publish-batch-refused-entries-beside-accepted#task#2 (refused entries beside accepted ones).

Cause 2 of 2: a topic's subscription counter reported by GetTopicAttributes never settles back to 0 after the subscription lifecycle completes — the emulator keeps serving '1'.
  AWS: Smithy: GetTopicAttributes(TopicArn required) -> GetTopicAttributesResponse{Attributes: TopicAttributesMap}, serialized in the query protocol as Attributes.entry[] key/value pairs; Unsubscribe(SubscriptionArn required) -> Unit. The model does not state the counters' settling rule, so: recorded behavior only. The recording shows that once the topic's subscriptions have been unsubscribed and the lifecycle has settled, every subscription counter the topic reports is '0' — the counters are not monotonic tallies of past events but a current census of the topic's subscriptions. In the recorded Attributes ordering (Policy, Owner, SubscriptionsPending, TopicArn, EffectiveDeliveryPolicy, SubscriptionsConfirmed, DisplayName, SubscriptionsDeleted) the diverging entry is index 7, i.e. SubscriptionsDeleted; Hypothesis: the emulator increments that counter on Unsubscribe and never clears it once the deletion settles (the same defect shape would apply if the asserted member is the other subscription tally at that index in this fixture's ordering — the requirement either way is that the counter the fixture polls reaches '0').
  Emulator: HTTP 200 with the right shape, but Attributes.entry[7].value is '1' where AWS reports '0' — a stale counter that is never reconciled against the topic's live subscription set.
  Why: a client that polls GetTopicAttributes to wait for a topic's subscriptions to drain (before deleting the topic, or to assert teardown finished) waits forever or concludes a subscription still exists; dashboards and reconciliation loops built on these counters report phantom subscriptions.
  Fix: SNS topic state and GetTopicAttributes' attribute projection — derive the subscription counters from the topic's current subscription records at read time (or clear the deleted/pending tally when the subscription record is removed) rather than carrying an increment-only count.
  Traces: sns-cnt-topic-subscription-counters-settle#task#7.

## Evidence
Replay of trace set simparity-wire-aws-v1 (emulator up, 435/452 steps passed, 15 mismatched).

Cause 1 — fixture publish-batch-every-entry-refused-answers-200, step task#2, operation PublishBatch (cluster also covers publish-batch-refused-entries-beside-accepted#task#2):
  expected status 200, got 400.
  expected body $.PublishBatchResponse = {'PublishBatchResult': {'Failed': {'member': [{'Code': 'InvalidParameter', 'SenderFault': 'true', 'Id': 'blank-body', 'Message': 'Invalid parameter: Empty message'}, {'Code': 'InvalidParameter', 'SenderFault': 'true', 'Id': 'subject-linebreak', 'Message': 'Invalid parameter: Subject'}, {'Code': 'InvalidParameter', 'SenderFault': 'true', 'Id': 'structure-without-default', 'Message': 'Invalid parameter: Message Structure - No default entry in JSON message body'}]}, 'Successful': ''}, 'ResponseMetadata': {'RequestId': '<shaped-not-asserted>'}}
  actual: $.PublishBatchResponse missing entirely (the 400 carries an ErrorResponse instead). Fixed text per row: the three Message sentences; variable per row: Id, echoed from the request entry ('blank-body', 'subject-linebreak', 'structure-without-default' are this recording's ids, not part of the requirement). RequestId is per-run and not asserted.

Cause 2 — fixture sns-cnt-topic-subscription-counters-settle, step task#7, operation GetTopicAttributes:
  status 200 as expected; $.GetTopicAttributesResponse.GetTopicAttributesResult.Attributes.entry[7].value: expected '0', got '1'. Index 7 of the recorded Attributes ordering is SubscriptionsDeleted. No other member of the response diverged.

## Steps to Reproduce
Cause 1 (PublishBatch):
1. CreateTopic (standard).
2. PublishBatch with EVERY entry invalid — one entry with Message='' (empty), one with a rejected Subject, one with MessageStructure='json' and a body lacking the 'default' key. Expect HTTP 200 with Successful empty and three Failed rows, each {Id: <that entry's Id>, Code: 'InvalidParameter', SenderFault: 'true', Message: the fixed sentence for that fault class}. Observe HTTP 400 InvalidParameter and no PublishBatchResponse body.
3. Repeat with a batch mixing valid and invalid entries: expect HTTP 200, the valid entries in Successful each with a MessageId, the invalid ones as Failed rows keyed to their Ids. Observe the same call-level 400 with nothing published.
4. Confirm no regression: single-entry Publish with the same bad parameter must still be refused 400 InvalidParameter with the identical sentence, and the batch-wide classes (empty batch, duplicate entry ids, too many entries, batch too long, FIFO required-id faults) must still abort the call.
Replay: publish-batch-every-entry-refused-answers-200#task#2 and publish-batch-refused-entries-beside-accepted#task#2.

Cause 2 (subscription counters):
1. CreateTopic, Subscribe a subscriber to it, then Unsubscribe it.
2. Poll GetTopicAttributes on the topic until the subscription counters settle. Expect every subscription counter (SubscriptionsPending / SubscriptionsConfirmed / SubscriptionsDeleted) to read '0' once the topic holds no subscriptions. Observe the eighth Attributes entry (SubscriptionsDeleted) stuck at '1'.
Replay: sns-cnt-topic-subscription-counters-settle#task#7.
