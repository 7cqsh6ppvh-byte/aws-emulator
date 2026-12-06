Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: sns__sqs.a-message-filtered-out-at-publish-time-is-never-redelivered-when-the-policy-is-relaxed
Issue-Key: sns__sqs.a-message-filtered-out-at-publish-time-is-never-redelivered-when-the-policy-is-relaxed|_drain#38|Timeout|resp = sqs.receive_message(QueueUrl=url, MaxNumberOfMessages=10, WaitTimeSeconds=5)
Issue-Commit: 79242e49dfeb1303cb0edfb71a31c1b32f9c23f7

# sns__sqs: the publish-time filter-policy no-retroactive-delivery check reaches no verdict — the narrow FilterPolicy's own positive control never arrives and the check is cut off at the harness cap

> _Note: this issue was identified against the code base at commit `79242e49dfeb1303cb0edfb71a31c1b32f9c23f7`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
Publish

## Description
One net-new root cause under the service heading sns__sqs.

Cause 1 of 1: an SQS subscription carrying a FilterPolicy produces no observable delivery for a message its policy admits, so neither the publish-time filtering nor the no-retroactive-redelivery property can be established; the check is terminated at the harness cap (Error: Check timed out after 60.0s) with no assertion reported.

AWS: recorded/documented behavior only for the filtering semantics; the wire surface is modeled (Smithy sns Subscribe with Attributes FilterPolicy / RawMessageDelivery and ReturnSubscriptionArn, GetSubscriptionAttributes, SetSubscriptionAttributes, Publish with MessageAttributes and a MessageId in the response). AWS's documented behavior is that a subscription's FilterPolicy is evaluated against the INCOMING message at PUBLISH time: a message whose MessageAttributes satisfy the policy is delivered to that subscription; a message they do not satisfy is dropped at publish time and is never queued for that subscription, so widening the policy later does NOT release it — there is no backlog to flush. An unfiltered sibling subscription on the same topic receives every publish, which is what makes the filtered subscription's emptiness attributable to the policy. GetSubscriptionAttributes must report the stored FilterPolicy for the filtered subscription and must NOT report a FilterPolicy key at all for the unfiltered one; a widened policy set with SetSubscriptionAttributes must read back and must begin admitting newly published matching messages.

Emulator: the check is terminated at the 60 s harness cap with no assertion reported. Hypothesis (the replay output reports only the cutoff, not which poll was blocked): the first beat is where it is blocked — the check publishes a message with MessageAttributes {"kind":{"DataType":"String","StringValue":"wanted"}} that the narrow FilterPolicy admits and polls the filtered subscription's queue on a 120 s budget for it, and that poll is the first long-running step after the two Subscribe calls and the two GetSubscriptionAttributes assertions. So either a FilterPolicy-bearing SQS subscription delivers nothing even for a matching publish, or the stored-policy assertions immediately before it did not hold and the check never got that far. Either way the filter-policy subscription path is what is at fault.

Why: a client that uses SNS filter policies to route one topic's traffic to per-concern consumers gets a consumer that receives nothing — the subscription is dead rather than selective — and the stronger guarantee the check exists to pin, that a message rejected at publish time is NEVER released by a later widening, is unverifiable. An emulator that instead queues rejected messages and flushes them when the policy widens would deliver messages the customer was told were dropped, and against this emulator that regression cannot be detected.

Fix: the SNS publish-time fanout path's FilterPolicy evaluation for an sqs-protocol subscription — matching a publish's MessageAttributes against the stored policy and delivering to the admitted subscriptions — together with the subscription-attribute store so GetSubscriptionAttributes reports FilterPolicy exactly for subscriptions that carry one and SetSubscriptionAttributes' widened policy takes effect for subsequent publishes only.

Traces: sns__sqs.a-message-filtered-out-at-publish-time-is-never-redelivered-when-the-policy-is-relaxed.

## Evidence
Replay verdict: [mismatch] sns__sqs.a-message-filtered-out-at-publish-time-is-never-redelivered-when-the-policy-is-relaxed — `Error: Check timed out after 60.0s`. No assertion in the check body was reached.

Expected (AWS), in order, on one topic with two SQS subscriptions — a SUBJECT with a narrow FilterPolicy on the message attribute `kind` and RawMessageDelivery "false", and an unfiltered TWIN:
  1. GetSubscriptionAttributes reports the narrow FilterPolicy on the subject and reports NO FilterPolicy key on the twin;
  2. Publish with MessageAttributes kind="wanted" (admitted by the narrow policy) is delivered to the subject queue and to nothing else; this measures the delivery latency L;
  3. Publish with kind="unwanted" reaches the TWIN but, over a hold of max(3L, 15 s), is absent from the subject queue, whose ApproximateNumberOfMessages is then 0;
  4. SetSubscriptionAttributes widens the subject's FilterPolicy and GetSubscriptionAttributes reads the widened policy back;
  5. fresh kind="unwanted" probe publishes begin reaching the subject queue under the widened policy;
  6. the originally withheld message is absent from everything the subject queue ever received, the already-delivered warm-up message is not delivered a second time, and the subject queue's final depth is 0.

Actual (emulator): the check is terminated at the 60 s cap with none of 1-6 observed. Its own internal budgets are 120 s per positive poll, a 15 s minimum hold, and AWS's documented filter-policy propagation ceiling for the restore beat; the first 120 s poll — the narrow policy's own positive control in step 2 — is where it is blocked.

## Steps to Reproduce
1. sns.CreateTopic; create two SQS queues, each with a Policy allowing Principal {"Service":"sns.amazonaws.com"} sqs:SendMessage on its ARN conditioned on the topic ARN.
2. sns.Subscribe(TopicArn=<t>, Protocol="sqs", Endpoint=<subject queue arn>, Attributes={"FilterPolicy":"{\"kind\":[\"wanted\"]}","RawMessageDelivery":"false"}, ReturnSubscriptionArn=True) and sns.Subscribe(... Endpoint=<twin queue arn>, Attributes={"RawMessageDelivery":"false"} ...).
3. GetSubscriptionAttributes on both: expect the subject to report the stored FilterPolicy and the twin to report no FilterPolicy key.
4. sns.Publish(TopicArn=<t>, Message="{...}", MessageAttributes={"kind":{"DataType":"String","StringValue":"wanted"}}) and poll the SUBJECT queue for up to 120 s. Observe nothing arrives — expected exactly that message. This is where the check hangs.
5. Then Publish with kind="unwanted": expect it on the twin, absent from the subject over a >=15 s hold, subject depth 0; widen the subject's FilterPolicy with SetSubscriptionAttributes, confirm fresh kind="unwanted" publishes are then admitted, and confirm the earlier withheld message is never released and the warm-up message is never redelivered.
