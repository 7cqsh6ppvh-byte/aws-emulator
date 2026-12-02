Issue-Source: trace-sweep-divergence
Issue-Trace: eventbridgev2-subscriber-delivers-published-event-to-sqs
Issue-Step: task#9
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: eventbridgev2-subscriber-delivers-published-event-to-sqs
Issue-Shape-Id: com.amazonaws.eventbridgev2#AWSEventsV2
Issue-Key: sqs|GetQueueAttributes|2xx->2xx|$
Issue-Related: 20261124T235503Z-sqs-a-queue-subscribed-to-an-ses-configuration.md
Issue-Commit: a6cbcbff877f28179d9717d749dc1c1c75d727a6

# sqs ApproximateNumberOfMessages stays 0 forever on a queue targeted by an EventBridge v2 subscriber

> _Note: this issue was identified against the code base at commit `a6cbcbff877f28179d9717d749dc1c1c75d727a6`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetQueueAttributes

## Description
ONE cause on service token sqs (fixture eventbridgev2-subscriber-delivers-published-event-to-sqs).

Cause 1 of 1: GetQueueAttributes reports ApproximateNumberOfMessages '0' for the whole poll window on a queue that is the target of an EventBridge v2 subscriber, where the recording settles on a non-zero count once the published event has been delivered (step task#9, operation GetQueueAttributes).

AWS: Smithy (com.amazonaws.sqs#GetQueueAttributes) takes QueueUrl (required) and AttributeNames (AttributeNameList, xmlName AttributeName, flattened) and returns Attributes (QueueAttributeMap, xmlName Attribute, flattened); its modeled refusals are InvalidAddress (404), InvalidAttributeName (400), InvalidSecurity (403), QueueDoesNotExist (400, AWS.SimpleQueueService.NonExistentQueue), RequestThrottled (403) and UnsupportedOperation (400). The delivery itself is recorded behavior only: after an event is published to the event bus and the subscriber forwards it to this queue, HTTP 200 carries Attributes.ApproximateNumberOfMessages counting the messages currently available on the queue, and the recording settles on '1' — one delivered event. The requirement is that the counter reflects the messages actually enqueued (a delivered event makes it non-zero); the literal '1' is just the number of events this scenario produces, not part of the requirement.

Emulator: answers HTTP 200 with ApproximateNumberOfMessages '0' and keeps answering '0' for the entire poll window — replay: "$.Attributes.ApproximateNumberOfMessages: value_mismatch (expected '1', got '0')" and "poll: not in ['1'] after 37 attempt(s)", poll capped at 180s. Nothing is ever enqueued on the queue.

Why: a client that polls the queue depth to learn whether an event reached its target waits out the whole window and concludes no event was produced. Every event-driven fan-out into SQS is unobservable, and any backlog, autoscaling or queue-depth logic keyed on the counter reads an empty queue that should hold work.

Fix: the delivery path that must enqueue the forwarded event onto the target queue, plus the queue's message state and the attribute computation that derives ApproximateNumberOfMessages from the queue's actual available-message set (services/service-com-amazonaws-sqs-amazonsqs/src/ops/get_queue_attributes.rs reading the queue state the cross-service delivery writes) — the attribute must be computed from stored messages, never from a constant.

Hypothesis (neither the model nor the recording states it): this is downstream of the eventbridgev2 defect filed alongside this issue — the same fixture's step task#4 (CreateEventBus) is refused HTTP 400, so the bus, its subscriber and the publish never happen and nothing can be delivered. Replay nonetheless reports this cluster as UNOWNED (owned_by empty, stub_path empty): no open issue carries its replay key, so it must be re-replayed in its own right, and if the queue is still empty after the eventbridgev2 create is fixed the fault is in the subscriber-to-SQS delivery and the attribute read.

Related issues, named because they look similar and do NOT cover this step: open 20261124T235503Z-sqs-a-queue-subscribed-to-an-ses-configuration.md reports the same symptom on the SES/SNS fixture (sesv2-configuration-set-publishes-delivery-event-to-sns#task#9) and owns the sibling ReceiveMessage step of THIS fixture (task#10) but not this GetQueueAttributes step; open 20261113T094431Z-eventbridgev2-iam-sns-sqs-an-eventbridge-v2-subscriber.md covers an EventBridge v2 subscriber with an SNS-topic target, not the direct SQS target used here.

Traces: eventbridgev2-subscriber-delivers-published-event-to-sqs#task#9.

## Evidence
Replay of wire corpus simparity-wire-aws-v1 against the emulator built from this checkout (emulator_up=true, /__admin/health 200 and the data listener accepting): 19 fixtures replayed, 212 steps — 201 passed, 3 mismatched, 8 blocked, 0 errored, score 94.8%, 3 divergence clusters.

[mismatch] sqs GetQueueAttributes, fixture eventbridgev2-subscriber-delivers-published-event-to-sqs, step task#9, cluster of 1 (affected: eventbridgev2-subscriber-delivers-published-event-to-sqs#task#9), stub_path empty, owned_by empty:
  divergence_key: service=sqs|GetQueueAttributes|status=200->200|keys=$,$.Attributes.ApproximateNumberOfMessages
  expected_status 200, actual_status 200
  $: poll capped at 180s (expected {'Attributes': {'ApproximateNumberOfMessages': '1'}}, got {'Attributes': {'ApproximateNumberOfMessages': '0'}})
  $.Attributes.ApproximateNumberOfMessages: value_mismatch (expected '1', got '0')
  $.Attributes.ApproximateNumberOfMessages: poll: not in ['1'] after 37 attempt(s) (expected '1', got '0')

Expected: HTTP 200 whose Attributes.ApproximateNumberOfMessages becomes non-zero once the published event has been delivered to the target queue (the recording settles on '1', one event).
Actual: HTTP 200 with '0' on all 37 polling attempts across the 180s window; the queue never acquires a message.

Context in the same fixture: step task#4 (eventbridgev2 CreateEventBus) is refused HTTP 400 by the emulator (filed separately in this same sweep) and 8 steps of the fixture are reported blocked, so the publish that should feed this queue never runs; the sibling step task#10 (ReceiveMessage, empty body) is reported owned_by 20261124T235503Z-sqs-a-queue-subscribed-to-an-ses-configuration.md and is not re-filed here.

Model evidence (smithy_query, services/service-com-amazonaws-sqs-amazonsqs/smithy-model/com-amazonaws-sqs-amazonsqs.json): GetQueueAttributes input QueueUrl (required, String) + AttributeNames (AttributeNameList, xmlName AttributeName, flattened); output Attributes (QueueAttributeMap, xmlName Attribute, flattened); errors InvalidAddress/404, InvalidAttributeName/400, InvalidSecurity/403, QueueDoesNotExist/400 (AWS.SimpleQueueService.NonExistentQueue), RequestThrottled/403, UnsupportedOperation/400.

## Steps to Reproduce
1. git_clone this repository, then call replay_wire_corpus (trace set simparity-wire-aws-v1), which builds and boots the emulator from the checkout.
2. Replay fixture eventbridgev2-subscriber-delivers-published-event-to-sqs: its SQS queue creation, queue-ARN read, queue-policy write and IAM role setup pass; step task#4 (CreateEventBus) is currently refused 400 (filed separately), and the event-bus/subscriber/publish steps are blocked.
3. Step task#9: call sqs GetQueueAttributes on that queue with AttributeNames=['ApproximateNumberOfMessages'], polling as the fixture does. Observe '0' on every one of the 37 attempts over the 180s window, where the recording settles on a non-zero count.
4. While fixing, first make the upstream leg work (CreateEventBus must mint the bus, the subscriber must be created with the SQS target, PutEvents must publish), then verify the subscriber delivery actually enqueues the event onto the target queue.
5. Confirm the attribute is derived from the queue's stored available-message set rather than a constant: send a message directly to the same queue and check ApproximateNumberOfMessages becomes non-zero.
6. After the fix, re-replay eventbridgev2-subscriber-delivers-published-event-to-sqs#task#9 and confirm a non-zero ApproximateNumberOfMessages within the poll window.
