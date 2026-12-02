Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: sns__sqs.a-message-filtered-out-at-publish-time-is-never-redelivered-when-the-policy-is-relaxed
Issue-Key: sns__sqs.a-message-filtered-out-at-publish-time-is-never-redelivered-when-the-policy-is-relaxed|_drain#38|Timeout|resp = sqs.receive_message(QueueUrl=url, MaxNumberOfMessages=10, WaitTimeSeconds=5)
Issue-Commit: 816da1061790e9014a4e776652f27c857b23e45c

# sns__sqs: the no-retroactive-filtering check never reaches a verdict — after SetSubscriptionAttributes widens a FilterPolicy, the subject subscription is not observed admitting a freshly published matching message

> _Note: this issue was identified against the code base at commit `816da1061790e9014a4e776652f27c857b23e45c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
SetSubscriptionAttributes

## Description
Cause 1 of 1: the behavioral check that establishes SNS's publish-time (non-retroactive) filter-policy evaluation does not complete against the emulator — it is killed at the harness deadline while waiting, after a widening SetSubscriptionAttributes, for a freshly published matching message to be admitted to the subject queue.

AWS: Smithy (com-amazonaws-sns-amazonsimplenotificationservice) SetSubscriptionAttributes takes SubscriptionArn + AttributeName + AttributeValue (both @required) and answers 200 with an empty body; it models InvalidParameterException (client, HTTP 400, awsQueryError InvalidParameter) and FilterPolicyLimitExceededException for a rejected policy, so a policy AWS accepts must then be in force. Publish is modeled with MessageAttributes and answers 200 with a MessageId. Recorded behavior for the semantics: SNS evaluates a subscription's FilterPolicy against the INCOMING message at publish time — a message the policy rejected is dropped then and there and is never delivered later, and a widened policy (here {"kind":["wanted","unwanted"]} replacing {"kind":["wanted"]}) takes effect for subsequent publishes, with AWS documenting up to 15 minutes of propagation. There is no backlog to flush, and an already-delivered message is not re-delivered.
Emulator: the check reports only 'Error: Check timed out after 60.0s'. Its beats are: (1) the narrow policy admits kind=wanted to the subject queue (positive control), (2) kind=unwanted reaches the unfiltered twin queue but not the subject, (3) SetSubscriptionAttributes widens FilterPolicy, then fresh kind=unwanted probes are published every 10s until one is admitted to the subject queue, (4) the originally withheld nonce must be absent from everything the subject queue ever received. The emulator never gets a verdict recorded for beat 4; the run ends inside the polling, so the widened policy was not observed admitting any probe before the deadline.
Why: a client that relaxes a filter policy and then publishes a now-matching message expects it delivered; a subscription that silently keeps the old policy in force (or stops delivering) drops traffic the customer believes is subscribed, and the complementary guarantee — that previously filtered-out messages are NOT flushed back — cannot be relied on either, since it also holds for a subscription that delivers nothing at all.
Note on grounding (stated plainly so a fixer does not chase a phantom): the only replay evidence is the timeout, with no assertion text. The suspected emulator-side cause is that a FilterPolicy replaced via SetSubscriptionAttributes is not picked up by the publish-time evaluation for subsequent publishes (the subject subscription keeps filtering by the narrow policy). The alternative, non-emulator explanation is that this check's unavoidable wall clock (several 4-6s SQS long-poll drains plus a >=15s absence hold) exceeds the 60s harness budget even against a perfect target — the check itself declares a worst-case budget of 1200s. If a fixer re-replays it with a budget matching that declaration and it passes unchanged, this is the latter and the issue should be closed as a harness-budget artifact, not as an SNS defect.
Fix: the SNS subscription-attribute write path and the publish-time filter evaluation that reads it (the SetSubscriptionAttributes handler's state update for FilterPolicy/FilterPolicyScope and the Publish fan-out's per-subscription match), so a widened policy is in force for subsequent publishes while no already-evaluated message is re-queued.
Traces: sns__sqs.a-message-filtered-out-at-publish-time-is-never-redelivered-when-the-policy-is-relaxed.
No open issue covers this check: the only other open sns__sqs issue, 20261201T200656Z-sns-sqs-settopicattributes-refuses-the-immutable-fifotopic-attribute.md, is about SetTopicAttributes wording and does not cover subscription filter-policy evaluation.

## Evidence
Expected: after sns.set_subscription_attributes(SubscriptionArn=<subject sub>, AttributeName='FilterPolicy', AttributeValue='{"kind": ["wanted", "unwanted"]}') answers 200 and GetSubscriptionAttributes echoes the widened policy, a freshly published message with MessageAttributes {'kind': {'DataType': 'String', 'StringValue': 'unwanted'}} is delivered to the subject queue within AWS's documented propagation ceiling, while the nonce published BEFORE the widening (rejected by the narrow policy at publish time) is absent from everything the queue ever received and the queue ends at depth 0.
Actual: no verdict — the suite reports 'Error: Check timed out after 60.0s' with the run still inside the post-widening poll; the subject queue was not observed receiving any of the probe publishes, so neither the delivery of a newly matching message nor the absence of the withheld one was established.

## Steps to Reproduce
1. Boot the emulator and point botocore at it.
2. sns.create_topic(Name=T); create two SQS queues (subject, twin) and give each a Policy allowing sns.amazonaws.com sqs:SendMessage with aws:SourceArn = the topic ARN.
3. sns.subscribe(TopicArn=T, Protocol='sqs', Endpoint=<subject arn>, Attributes={'FilterPolicy': '{"kind": ["wanted"]}', 'RawMessageDelivery': 'false'}, ReturnSubscriptionArn=True); subscribe the twin with NO FilterPolicy.
4. Publish Message={'nonce': N1} with MessageAttributes kind='wanted' -> subject receives it (control).
5. Publish Message={'nonce': N2} with kind='unwanted' -> the twin receives it; the subject must not.
6. sns.set_subscription_attributes(SubscriptionArn=<subject sub>, AttributeName='FilterPolicy', AttributeValue='{"kind": ["wanted", "unwanted"]}'); confirm via get_subscription_attributes.
7. Publish a FRESH Message={'nonce': N3} with kind='unwanted' and long-poll the subject queue: expect N3 delivered and N2 never delivered. Observed: the probe loop never sees a probe and the check is killed at the 60s harness deadline.
8. Re-replay the check id in trace_ids (with a budget matching the check's declared worst case) to confirm the fix.
