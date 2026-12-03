Issue-Source: trace-sweep-divergence
Issue-Trace: eventbridgev2-subscriber-delivers-published-event-to-sqs
Issue-Step: task#9
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: eventbridgev2-subscriber-delivers-published-event-to-sqs
Issue-Shape-Id: com.amazonaws.eventbridgev2#AWSEventsV2
Issue-Key: sqs|GetQueueAttributes|2xx->2xx|$
Issue-Related: 20261130T060626Z-sqs-approximatenumberofmessages-stays-0-on-a-queue-fed.md
Issue-Commit: d3aa71e5d6cf0660a2965c22264491fb6e6536ea

# sqs GetQueueAttributes reports ApproximateNumberOfMessages 0 on a queue targeted by an EventBridge v2 subscriber

> _Note: this issue was identified against the code base at commit `d3aa71e5d6cf0660a2965c22264491fb6e6536ea`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetQueueAttributes

## Description
ONE cause on service token sqs, from the wire fixture eventbridgev2-subscriber-delivers-published-event-to-sqs.

Cause 1 of 1: GetQueueAttributes answers HTTP 200 with Attributes.ApproximateNumberOfMessages = '0' for the entire poll window on a queue that is the delivery target of an EventBridge v2 subscriber, where the recording settles on a non-zero count once the published event has been delivered (step task#9).

AWS: Smithy (services/service-com-amazonaws-sqs-amazonsqs/smithy-model/com-amazonaws-sqs-amazonsqs.json, com.amazonaws.sqs#GetQueueAttributes) — input QueueUrl (String, @required) and AttributeNames (AttributeNameList, xmlName AttributeName, xmlFlattened); output the single member Attributes (QueueAttributeMap, xmlName Attribute, xmlFlattened); modeled refusals InvalidAddress (404), InvalidAttributeName (400), InvalidSecurity (403), QueueDoesNotExist (400, awsQueryError AWS.SimpleQueueService.NonExistentQueue), RequestThrottled (403), UnsupportedOperation (400, AWS.SimpleQueueService.UnsupportedOperation). No modeled error covers 'a message was delivered but is not counted', so the only correct answer is a 200 whose ApproximateNumberOfMessages reflects the messages actually available on the queue. The delivery leg itself is recorded behavior only: after an event is published to the event bus and the subscriber forwards it to this SQS target, the recorded 200 carries ApproximateNumberOfMessages counting the enqueued event(s). The requirement is that the counter is derived from the queue's real available-message set so a delivered event makes it non-zero; the literal '1' in the recording is just the number of events this scenario produces and is not part of the requirement.

Emulator: HTTP 200 with Attributes.ApproximateNumberOfMessages = '0', and it keeps answering '0' for the whole window — replay reports "$.Attributes.ApproximateNumberOfMessages: value_mismatch (expected '1', got '0')" and "poll: not in ['1'] after 37 attempt(s)", with the poll capped at 180s. Nothing is ever enqueued on the target queue. The status (200) and the shape of the response are correct; only the attribute value diverges, so there is no error code or error message in play on this step.

Why: a client that polls queue depth to learn whether an event reached its target waits out its whole timeout and concludes no event was produced, even though AWS would show the message waiting. Every event-driven fan-out into SQS becomes unobservable, and any backlog, redrive, alarm or autoscaling decision keyed on ApproximateNumberOfMessages sees an idle queue that should hold work.

Fix: the cross-service delivery path that must enqueue a subscriber-forwarded event onto the target queue, together with the SQS queue message state and the attribute computation that derives ApproximateNumberOfMessages from the stored available-message set (the GetQueueAttributes handler reading that state) — the attribute must be computed from stored messages, never from a constant or a counter the delivery path never updates.

Hypothesis (neither the model nor the recording states it): this is downstream of the same fixture's step task#4 (eventbridgev2 CreateEventBus), which the emulator still refuses with HTTP 400 and which is owned by the open issue 20261129T140444Z-eventbridgev2-createeventbus-refuses-a-clienttoken-less-create-with.md; with the bus never minted, the subscriber and the publish never happen, so nothing can be delivered. Replay nonetheless reports this cluster as UNOWNED (owned_by empty, stub_path empty): no OPEN issue carries its replay key, so it must be re-replayed in its own right. If the queue is still empty after the CreateEventBus refusal is fixed, the fault lies in the subscriber-to-SQS delivery and in the attribute read.

Relation to already-filed issues: 20261129T140444Z-sqs-approximatenumberofmessages-stays-0-forever-on-a-queue.md described this same step but is RESOLVED (status fixed) while the divergence still reproduces, so it does not cover it and this finding is re-filed. Open 20261130T060626Z-sqs-approximatenumberofmessages-stays-0-on-a-queue-fed.md reports the same symptom on the SES-receipt-rule/SNS fixture, not this EventBridge v2 fixture, and does not carry this replay key. Open 20261130T024720Z-sqs-receivemessage-returns-an-empty-result-for-a.md owns the sibling step task#10 (ReceiveMessage, empty body) of this fixture, which is therefore not re-filed here.

Traces: eventbridgev2-subscriber-delivers-published-event-to-sqs#task#9.

## Evidence
Replay of wire corpus simparity-wire-aws-v1 against the emulator built from this checkout (emulator_up=true, /__admin/health answered 200 and the data listener accepts): 19 fixtures replayed, 212 steps — 201 passed, 3 mismatched, 8 blocked, 0 errored, score 94.8%, 3 divergence clusters, bootstrap_signal=false.

[mismatch] service=sqs, operation=GetQueueAttributes, fixture eventbridgev2-subscriber-delivers-published-event-to-sqs, step task#9, affected_count=1 (affected: eventbridgev2-subscriber-delivers-published-event-to-sqs#task#9), stub_path empty, owned_by empty:
  divergence_key: service=sqs|GetQueueAttributes|status=200->200|keys=$,$.Attributes.ApproximateNumberOfMessages
  expected_status 200, actual_status 200
  $: poll capped at 180s (expected {'Attributes': {'ApproximateNumberOfMessages': '1'}}, got {'Attributes': {'ApproximateNumberOfMessages': '0'}})
  $.Attributes.ApproximateNumberOfMessages: value_mismatch (expected '1', got '0')
  $.Attributes.ApproximateNumberOfMessages: poll: not in ['1'] after 37 attempt(s) (expected '1', got '0')

Expected: HTTP 200 whose Attributes.ApproximateNumberOfMessages becomes non-zero once the published event has been delivered to the target queue (the recording settles on '1' because the scenario publishes one event; the count itself is a function of the queue's contents, not a fixed value).
Actual: HTTP 200 with '0' on all 37 polling attempts across the 180s window; the queue never acquires a message.

Context in the same fixture (not re-filed here): step task#4 (eventbridgev2 CreateEventBus) is refused HTTP 400 and is owned by 20261129T140444Z-eventbridgev2-createeventbus-refuses-a-clienttoken-less-create-with.md; step task#10 (sqs ReceiveMessage, empty body on a 200) is owned by 20261130T024720Z-sqs-receivemessage-returns-an-empty-result-for-a.md; 8 steps of the fixture were reported blocked.

Model evidence (smithy_query on services/service-com-amazonaws-sqs-amazonsqs/smithy-model/com-amazonaws-sqs-amazonsqs.json): GetQueueAttributes input QueueUrl (required, String) + AttributeNames (AttributeNameList, xmlName AttributeName, xmlFlattened); output Attributes (QueueAttributeMap, xmlName Attribute, xmlFlattened); errors InvalidAddress/404, InvalidAttributeName/400, InvalidSecurity/403, QueueDoesNotExist/400 (AWS.SimpleQueueService.NonExistentQueue), RequestThrottled/403, UnsupportedOperation/400 (AWS.SimpleQueueService.UnsupportedOperation). None of these covers withholding a delivered message from the count.

## Steps to Reproduce
1. git_clone this repository, then call replay_wire_corpus (trace set simparity-wire-aws-v1), which builds and boots the emulator from the checkout.
2. Replay fixture eventbridgev2-subscriber-delivers-published-event-to-sqs: the SQS queue creation, queue-ARN read, queue-policy write and IAM role setup pass; step task#4 (eventbridgev2 CreateEventBus) is currently refused 400 (owned by its own open issue) and the event-bus/subscriber/publish steps are blocked.
3. Inspect step task#9: sqs GetQueueAttributes on that queue with AttributeNames=['ApproximateNumberOfMessages'], polled as the fixture does. Observe '0' on every one of the 37 attempts over the 180s window, where the recording settles on a non-zero count.
4. While fixing, first make the upstream leg work (CreateEventBus must mint the bus, the subscriber must be created with the SQS target, the publish must be accepted), then verify the subscriber delivery actually enqueues the forwarded event onto the target queue.
5. Confirm the attribute is derived from the queue's stored available-message set rather than a constant: SendMessage directly to the same queue and check that ApproximateNumberOfMessages becomes non-zero and returns to zero once the message is deleted.
6. Re-replay eventbridgev2-subscriber-delivers-published-event-to-sqs#task#9 and confirm a non-zero ApproximateNumberOfMessages within the poll window.
