Issue-Source: trace-sweep-divergence
Issue-Trace: sesv2-configuration-set-publishes-delivery-event-to-sns
Issue-Step: task#9
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: sesv2-configuration-set-publishes-delivery-event-to-sns
Issue-Shape-Id: com.amazonaws.sesv2#SimpleEmailService_v2
Issue-Key: sqs|GetQueueAttributes|2xx->2xx|$.Attributes.ApproximateNumberOfMessages
Issue-Commit: c600cddbb7bea987c43cce2a3b0abd205aff16ca

# sqs GetQueueAttributes reports ApproximateNumberOfMessages 0 on a queue subscribed to a sesv2 configuration-set delivery-event SNS topic

> _Note: this issue was identified against the code base at commit `c600cddbb7bea987c43cce2a3b0abd205aff16ca`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetQueueAttributes

## Description
ONE cause on service token sqs (fixture sesv2-configuration-set-publishes-delivery-event-to-sns, step task#9, operation GetQueueAttributes).

Cause 1 of 1: GetQueueAttributes on a queue that is subscribed to the SNS topic a sesv2 configuration set publishes its delivery events to answers HTTP 200 but reports ApproximateNumberOfMessages '0' for the whole polling window (40 attempts), where the recording reports '1' — i.e. the notification SNS should have fanned out to the subscribed queue is never counted as a message held by that queue.

AWS: Smithy (services/service-com-amazonaws-sqs-amazonsqs/smithy-model/com-amazonaws-sqs-amazonsqs.json, com.amazonaws.sqs#GetQueueAttributes): input QueueUrl (String, @required) and AttributeNames (AttributeNameList, xmlName AttributeName, flattened); output GetQueueAttributesResult with a single member Attributes (QueueAttributeMap, xmlName Attribute, flattened). The modeled refusals are InvalidAddress (404), InvalidAttributeName (400), InvalidSecurity (403), QueueDoesNotExist (400, awsQueryError AWS.SimpleQueueService.NonExistentQueue), RequestThrottled (403) and UnsupportedOperation (400, awsQueryError AWS.SimpleQueueService.UnsupportedOperation) — none of them covers 'a message was delivered to the queue but is not reflected in its attributes', so the only correct answer for a queue holding one available message is a 200 whose Attributes map reports ApproximateNumberOfMessages as the count of available messages (here 1). The cross-service leg (sesv2 SendEmail through a configuration set -> that configuration set's enabled SNS event destination -> the subscribed queue) is recorded behavior only: the recording shows the delivery-event notification enqueued and counted. The requirement is that a notification SNS has fanned out to a subscribed queue is stored as an available message and counted by ApproximateNumberOfMessages; the literal count in this one recording fills the template and is not itself the requirement (the requirement is 'the delivered notification is counted', not 'the value is 1').

Emulator: answers HTTP 200 with ApproximateNumberOfMessages '0' and never changes — replay reports "$.Attributes.ApproximateNumberOfMessages: value_mismatch (expected '1', got '0')" and "$.Attributes.ApproximateNumberOfMessages: poll: not in ['1'] after 40 attempt(s) (expected '1', got '0')". The queue is empty for its entire poll window; the sibling ReceiveMessage in the same fixture (task#10) likewise returns an empty body.

Why: a client that waits for SES delivery/bounce/complaint events by watching the depth of an SQS queue subscribed to the configuration set's SNS destination sees the queue stay permanently empty with a successful 200 and no error, so it cannot distinguish 'the event has not arrived yet' from 'the notification was dropped'. Depth-driven consumers (autoscaling on queue depth, drain loops, readiness gates before a ReceiveMessage) never advance, and the SES event stream appears to produce nothing.

Fix: the SNS-to-SQS fan-out delivery path that must enqueue a published notification onto every subscribed queue, and the SQS queue message state plus the GetQueueAttributes handler in the sqs service crate that derives ApproximateNumberOfMessages from that stored message set. GetQueueAttributes must report the same stored message set ReceiveMessage reads.

Hypothesis (neither the model nor the recording states it): this may be downstream of the sesv2 leg of the same fixture — step task#8 (sesv2 SendEmail through the configuration set) is refused HTTP 400 by the emulator and replay reports it owned by open issue 20261121T085411Z-sesv2-sendemail-through-a-configuration-set-with-an-sns.md — so the publish that should feed this queue may never run. Replay nonetheless reports THIS cluster as unowned (owned_by empty, stub_path empty): no open issue carries its replay key. After the sesv2 refusal is fixed this step must be re-replayed in its own right, and if the depth is still 0 the fault is in the SNS->SQS delivery and in the attribute-derivation path.

Related open issues, named because they look similar and do NOT carry this step's replay key, so none of them closes it: 20261205T034301Z-sqs-receivemessage-returns-an-empty-body-on-a.md (the sibling ReceiveMessage step task#10 of this same fixture, which replay reports as owned by it and which is therefore not re-filed here) and 20261121T085411Z-sesv2-sendemail-through-a-configuration-set-with-an-sns.md (the upstream sesv2 send, also already owned). An earlier issue that previous replays named as owning THIS step (20261130T060626Z-sqs-approximatenumberofmessages-stays-0-on-a-queue-fed.md) is no longer present in the open listing and replay now reports task#9 unowned, which is why it is filed here.

Traces: sesv2-configuration-set-publishes-delivery-event-to-sns#task#9.

## Evidence
Replay of wire corpus simparity-wire-aws-v1 against the emulator built from this checkout (emulator_up=true, "/__admin/health answered 200 and the :37237 data listener accepts"): 68 fixtures replayed, 396 steps — 357 passed, 39 mismatched, 0 errored, 0 blocked, score 90.2%, bootstrap_signal=false, 10 divergence clusters.

[mismatch] service=sqs, operation=GetQueueAttributes, fixture sesv2-configuration-set-publishes-delivery-event-to-sns, step task#9, cluster of 1 (affected: sesv2-configuration-set-publishes-delivery-event-to-sns#task#9), stub_path empty, owned_by empty:
  divergence_key: service=sqs|GetQueueAttributes|status=200->200|keys=$.Attributes.ApproximateNumberOfMessages
  expected_status 200, actual_status 200
  $.Attributes.ApproximateNumberOfMessages: value_mismatch (expected '1', got '0')
  $.Attributes.ApproximateNumberOfMessages: poll: not in ['1'] after 40 attempt(s) (expected '1', got '0')

Expected (AWS, recorded): HTTP 200 whose Attributes map reports ApproximateNumberOfMessages as the number of available messages on the queue — one, the delivery-event notification SNS fanned out from the configuration set's event destination.
Actual (emulator): HTTP 200 with ApproximateNumberOfMessages '0', unchanged across all 40 polling attempts.

Context in the same fixture: the setup (sns CreateTopic, sqs CreateQueue, GetQueueAttributes(QueueArn), SetQueueAttributes with the sns.amazonaws.com SendMessage policy, Subscribe with Protocol='sqs', sesv2 CreateConfigurationSet and CreateConfigurationSetEventDestination with an enabled SnsDestination) replays as passing. Step task#8 (sesv2 SendEmail through the configuration set) is refused 400 and is reported owned_by 20261121T085411Z-sesv2-sendemail-through-a-configuration-set-with-an-sns.md; step task#10 (sqs ReceiveMessage, 200 with an empty body) is reported owned_by 20261205T034301Z-sqs-receivemessage-returns-an-empty-body-on-a.md. Neither is re-filed here and neither carries this GetQueueAttributes cluster's replay key.

Model evidence (smithy_query, services/service-com-amazonaws-sqs-amazonsqs/smithy-model/com-amazonaws-sqs-amazonsqs.json): GetQueueAttributes input { QueueUrl @required, AttributeNames (AttributeNameList, xmlName AttributeName, flattened) }; output GetQueueAttributesResult { Attributes: QueueAttributeMap, xmlName Attribute, flattened }; errors InvalidAddress/404, InvalidAttributeName/400, InvalidSecurity/403, QueueDoesNotExist/400 (AWS.SimpleQueueService.NonExistentQueue), RequestThrottled/403, UnsupportedOperation/400 (AWS.SimpleQueueService.UnsupportedOperation). No modeled error covers a delivered-but-uncounted message, so the divergence is purely in the attribute value.

## Steps to Reproduce
1. git_clone this repository, then call replay_wire_corpus (trace set simparity-wire-aws-v1), which builds and boots the emulator from the checkout.
2. Replay fixture sesv2-configuration-set-publishes-delivery-event-to-sns and let its setup run: sns CreateTopic; sqs CreateQueue; GetQueueAttributes for the QueueArn; SetQueueAttributes with a policy allowing sns.amazonaws.com to sqs:SendMessage from that topic; Subscribe(Protocol='sqs', Endpoint=<queue arn>); sesv2 CreateConfigurationSet and CreateConfigurationSetEventDestination with an enabled SnsDestination on that topic. All of these answer as recorded.
3. Step task#8: sesv2 SendEmail through that configuration set (currently refused 400 — owned by 20261121T085411Z-sesv2-sendemail-through-a-configuration-set-with-an-sns.md).
4. Step task#9: call sqs GetQueueAttributes on that queue with AttributeNames including ApproximateNumberOfMessages, polling as the fixture does. Observe ApproximateNumberOfMessages '0' on every attempt where the recording reports the delivered notification being counted.
5. While fixing, first make the upstream leg work (SendEmail through a configuration set must be accepted and must publish the delivery event to the configuration set's SNS destination, and SNS must fan the notification out to every subscribed queue), then confirm the delivery actually stores a message on the target queue.
6. Confirm the attribute is derived from stored messages rather than a constant: SendMessage directly to the same queue, then GetQueueAttributes and check ApproximateNumberOfMessages counts it; ReceiveMessage + DeleteMessage and check the count returns to 0.
7. Re-replay sesv2-configuration-set-publishes-delivery-event-to-sns#task#9 and confirm the delivered delivery-event notification is counted by ApproximateNumberOfMessages.
