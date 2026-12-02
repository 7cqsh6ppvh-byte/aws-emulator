Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: sns__sqs.an-invalid-message-attribute-type-prefix-rejects-publish-and-publish-batch-alike sns__sqs.publish-batch-entry-reserved-attribute-name-prefix-rejects-the-whole-batch sns__sqs.publish-batch-fifo-entry-missing-dedup-id-rejects-the-whole-batch sns__sqs.fifo-missing-dedup-id-rejected-until-content-based-dedup-enabled sns__sqs.a-message-filtered-out-at-publish-time-is-never-redelivered-when-the-policy-is-relaxed
Issue-Key: sns__sqs.an-invalid-message-attribute-type-prefix-rejects-publish-and-publish-batch-alike|_expect_error#14|AssertionError|raise AssertionError(f"expected {code} ({message!r}), but the call SUCCEEDED: {result!r}")
Issue-Key: sns__sqs.publish-batch-entry-reserved-attribute-name-prefix-rejects-the-whole-batch|_error#11|AssertionError|raise AssertionError(f"expected the call to be refused, but it succeeded: {result!r}")
Issue-Key: sns__sqs.publish-batch-fifo-entry-missing-dedup-id-rejects-the-whole-batch|_error#9|AssertionError|raise AssertionError(f"expected the call to be refused, but it succeeded and returned {result!r}")
Issue-Key: sns__sqs.fifo-missing-dedup-id-rejected-until-content-based-dedup-enabled|expect_error#10|AssertionError|raise AssertionError(
Issue-Key: sns__sqs.a-message-filtered-out-at-publish-time-is-never-redelivered-when-the-policy-is-relaxed|_drain#38|Timeout|resp = sqs.receive_message(QueueUrl=url, MaxNumberOfMessages=10, WaitTimeSeconds=5)
Issue-Commit: 1f919f2c030811cb872c41bdb99b3ca406bfb203

# sns__sqs: 2 net-new causes — PublishBatch demotes request-level message-attribute and FIFO-dedup refusals to per-entry Failed rows (and delivers the siblings), and the publish-time-filtering retroactivity scenario reaches no verdict

> _Note: this issue was identified against the code base at commit `1f919f2c030811cb872c41bdb99b3ca406bfb203`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PublishBatch

## Description
Two independent root causes, both grounded in failing behavioral checks of this service pairing.

Cause 1 of 2: PublishBatch answers HTTP 200 with a per-entry `Failed` row for the message-attribute and FIFO-deduplication fault classes AWS refuses at the request level, and publishes the batch's other entries.
  AWS: Smithy: PublishBatch answers `PublishBatchResponse{Successful, Failed}` and models InvalidParameterException (awsQueryError code `InvalidParameter`, HTTP 400) and InvalidParameterValueException (awsQueryError code `ParameterValueInvalid`, HTTP 400) as CALL-level errors; Publish models the same two. Recorded behavior: these three fault classes are validated before the batch is split, so the call is refused HTTP 400 and nothing in the batch is published — (a) a message attribute whose `DataType` does not start with a supported prefix -> `ParameterValueInvalid`, message "The message attribute 'category' has an invalid message attribute type, the set of supported type prefixes is Binary, Number, and String." (fixed text apart from the quoted attribute name, which comes from the request), and Publish and PublishBatch answer this identically; (b) a message attribute name beginning `AWS.` or `Amazon.` -> `ParameterValueInvalid`, message "Message attribute names starting with 'AWS.' or 'Amazon.' are reserved for use by Amazon." (entirely fixed text); (c) a FIFO-topic entry with no `MessageDeduplicationId` on a topic whose ContentBasedDeduplication is false -> `InvalidParameter`, message "Invalid parameter: The topic should either have ContentBasedDeduplication enabled or MessageDeduplicationId provided explicitly" (entirely fixed text), which starts succeeding only once ContentBasedDeduplication is enabled on the topic.
  Emulator: all three are answered HTTP 200 with the fault demoted into `Failed` — e.g. `Failed=[{Id:'tainted', Code:'ParameterValueInvalid', Message:"Message attribute names starting with 'AWS.' or 'Amazon.' are reserved for use by Amazon.", SenderFault:true}]` beside a `Successful` row for the clean entry, and for a single-entry batch `Successful=[]` with one `Failed` row instead of a raised error. The message texts match AWS; the refusal LEVEL does not, so no call-level error is raised and the well-formed siblings are really delivered to the subscribed queue.
  Why: the batch is not atomic where AWS makes it atomic, so a client gets messages into the topic (and the subscriber queue) that AWS would have rejected outright, and code that catches `InvalidParameterException`/`InvalidParameterValueException` from PublishBatch — or that asserts Publish and PublishBatch refuse an attribute identically — never sees the error. A FIFO stream can be published with a hole where the refused entry was.
  Fix: PublishBatch's handler and its entry validation — run message-attribute validation (type prefix, reserved name prefix, value cast) and the FIFO dedup-id requirement as request-level pre-checks that abort the call with the modeled error before any entry is published, sharing the validator with Publish; keep per-entry `Failed` rows only for the body-level fault classes. Context for the fixer, not a duplicate: fixed issue 20261127T235209Z-sns-5-net-new-causes-publishbatch-faults-the.md moved PublishBatch to per-entry rows for every fault class, regressing the request-level classes fixed issue 20261025T025317Z-sns-fifo-deduplication-does-not-deduplicate-publishbatch-validates.md had established, and fixed issue 20261117T142140Z-sns-sqs-the-fifo-missing-messagededuplicationid-refusal-message.md fixed only the wording of (c); none of them carries the check ids below.
  Traces: sns__sqs.an-invalid-message-attribute-type-prefix-rejects-publish-and-publish-batch-alike, sns__sqs.publish-batch-entry-reserved-attribute-name-prefix-rejects-the-whole-batch, sns__sqs.publish-batch-fifo-entry-missing-dedup-id-rejects-the-whole-batch, sns__sqs.fifo-missing-dedup-id-rejected-until-content-based-dedup-enabled.

Cause 2 of 2: the publish-time-filtering retroactivity scenario never reaches a gradable observation — it is killed at the 60 s replay bound.
  AWS: recorded behavior only. SNS evaluates a subscription's FilterPolicy against the INCOMING message at publish time; a message the policy rejected is dropped and is never delivered later, even after SetSubscriptionAttributes widens the policy to admit an identical message, while the widened policy demonstrably begins admitting newly published messages (AWS documents up to 15 minutes for a filter-policy change to take effect, and the check re-publishes a fresh nonce on every attempt inside that ceiling). Smithy: SetSubscriptionAttributes/GetSubscriptionAttributes carry `FilterPolicy` as a subscription attribute.
  Emulator: the check produces no verdict at all: it is killed at the suite's 60 s bound. Its own observation windows (a 4 s warm-up drain, a 15 s absence hold, a 6 s probe drain) sum to well under that bound when every step settles, so the bound expires only because one poll does not settle. Hypothesis: after the widened policy is stored, the subject subscription never admits a newly published kind='unwanted' message, so the restore-beat poll (10 s interval, 900 s ceiling) runs until the harness kills the run — i.e. a FilterPolicy change written by SetSubscriptionAttributes is not applied to subsequent publishes.
  Why: nothing about SNS's publish-time filtering can be graded on this emulator: neither 'a filtered-out message is never resurrected' nor 'a widened policy starts admitting messages' is observable, so a client relying on a filter-policy update taking effect has no evidence it does, and a target that later flushes withheld messages would go unnoticed.
  Fix: the subscription-filtering path in the SNS service — re-read the subscription's stored FilterPolicy on each publish so a SetSubscriptionAttributes update takes effect for subsequent messages (and keep publish-time rejection terminal, with no backlog to re-evaluate).
  Traces: sns__sqs.a-message-filtered-out-at-publish-time-is-never-redelivered-when-the-policy-is-relaxed.

## Evidence
Cause 1: sns__sqs.an-invalid-message-attribute-type-prefix-rejects-publish-and-publish-batch-alike — expected ParameterValueInvalid ("The message attribute 'category' has an invalid message attribute type, the set of supported type prefixes is Binary, Number, and String."), but the call SUCCEEDED: {'Successful': [{'Id': 'a', ...}, {'Id': 'c', ...}], 'Failed': [{'Id': 'b', 'Code': 'ParameterValueInvalid', 'Message': "The message attribute 'category' has an invalid message attribute type, the set of supported type prefixes is Binary, Number, and String.", 'SenderFault': True}]} at HTTP 200.
sns__sqs.publish-batch-entry-reserved-attribute-name-prefix-rejects-the-whole-batch — expected the call refused; got HTTP 200 {'Successful': [{'Id': 'clean', ...}], 'Failed': [{'Id': 'tainted', 'Code': 'ParameterValueInvalid', 'Message': "Message attribute names starting with 'AWS.' or 'Amazon.' are reserved for use by Amazon.", 'SenderFault': True}]}.
sns__sqs.publish-batch-fifo-entry-missing-dedup-id-rejects-the-whole-batch — expected the call refused 400 InvalidParameter 'Invalid parameter: The topic should either have ContentBasedDeduplication enabled or MessageDeduplicationId provided explicitly'; got HTTP 200 {'Successful': [{'Id': 'good', 'MessageId': ..., 'SequenceNumber': ...}], 'Failed': [{'Id': 'broken', 'Code': 'InvalidParameter', 'Message': 'Invalid parameter: The topic should either have ContentBasedDeduplication enabled or MessageDeduplicationId provided explicitly', 'SenderFault': True}]}.
sns__sqs.fifo-missing-dedup-id-rejected-until-content-based-dedup-enabled — expected refusal with ('InvalidParameter', 'Invalid parameter: The topic should either have ContentBasedDeduplication enabled or MessageDeduplicationId provided explicitly'); got HTTP 200 {'Successful': [], 'Failed': [{'Id': 'entry', 'Code': 'InvalidParameter', 'Message': <same sentence>, 'SenderFault': True}]}.
Cause 2: sns__sqs.a-message-filtered-out-at-publish-time-is-never-redelivered-when-the-policy-is-relaxed — no assertion was ever reached: 'Check timed out after 60.0s'. Expected: the narrow policy {"kind":["wanted"]} admits kind=wanted; a kind=unwanted publish reaches the unfiltered twin queue but not the subject queue; after SetSubscriptionAttributes stores {"kind":["wanted","unwanted"]}, a freshly published kind=unwanted message IS admitted while the earlier withheld message never arrives.

## Steps to Reproduce
1. Cause 1a: create a standard topic with an SQS subscriber; Publish and then PublishBatch a message carrying MessageAttributes {'category': {'DataType': 'Custom.Type', 'StringValue': 'x'}} beside two clean entries. Both calls must be refused 400 ParameterValueInvalid with the invalid-type-prefix sentence naming 'category'; observe PublishBatch answering 200 with the clean entries Successful and delivered.
2. Cause 1b: PublishBatch two entries where one carries a message attribute named 'AWS.Something'. Expect 400 ParameterValueInvalid "Message attribute names starting with 'AWS.' or 'Amazon.' are reserved for use by Amazon." and no delivery; observe 200 with the clean entry delivered.
3. Cause 1c: create a FIFO topic with ContentBasedDeduplication=false and a FIFO queue subscriber; PublishBatch with an entry that omits MessageDeduplicationId (alone, and beside a well-formed entry). Expect 400 InvalidParameter 'Invalid parameter: The topic should either have ContentBasedDeduplication enabled or MessageDeduplicationId provided explicitly'; observe 200 with a Failed row. Then enable ContentBasedDeduplication and confirm the same call succeeds.
4. Cause 2: create a topic, two queue subscriptions (subject with FilterPolicy {"kind":["wanted"]}, unfiltered twin); publish kind=wanted (must arrive at the subject), publish kind=unwanted (must arrive only at the twin), then SetSubscriptionAttributes FilterPolicy={"kind":["wanted","unwanted"]} on the subject and publish a fresh kind=unwanted message — it must be admitted, while the earlier withheld message must never appear. Observe the run producing no verdict inside the replay bound; check whether the subject subscription ever admits kind=unwanted after the update.

## Resolution note

Cause 1 is FIXED: `PublishBatch` now judges a batch at two levels — the parameters of the CALL
(every entry's message attributes, and on a FIFO topic the ordering parameters that topic
sequences and deduplicates by) refuse the whole request with the status, the code and the
sentence a single `Publish` of that entry answers, while what the service makes of the MESSAGE an
entry carries (its body, its declared structure, its subject, and an ordering id the topic does
not order by) is that entry's own `Failed` row at HTTP 200 beside its published siblings. Pinned
by `tests/all/publish_batch_fault_levels.rs`, `tests/all/publish_batch.rs`,
`tests/all/publish_batch_request_level_validation.rs` and
`tests/all/fifo_message_deduplication.rs`. Its four replay keys pass.

Cause 2 is DECLINED as not a defect, and its replay key still reaches no verdict ("Check timed
out after 60.0s"). Every beat of that scenario is SERVED with the recorded outcomes — the narrow
policy admits the one class and withholds the other, the withheld publish reaches the unfiltered
twin alone while the filtered queue reports zero for all three depth members, the widening is
stored and reported, it releases no backlog, and the next publish of the withheld class is
admitted while nothing already published arrives again. Nothing on that path is refused or
unimplemented. The check reaches no verdict because its own negative observations are loops of
five-second long polls (a warm-up drain, an absence hold, a probe drain), and `WaitTimeSeconds`
is a wait the caller asked for, which the emulator may not cut short: driven end to end on the
started binary the same walk takes about 31 s for two rows, of which 30 s is six empty five-second
receives, every other call being answered in milliseconds. The rule is pinned by
`tests/all/publish_time_filtering_long_poll_walk.rs`, `tests/all/filter_policy_relaxation.rs`,
`core/router/tests/all/sns_widened_filter_policy_admits_the_publishes_that_follow.rs` and
`core/router/tests/all/sns_filtered_sqs_fan_out_on_a_started_emulator.rs`.
