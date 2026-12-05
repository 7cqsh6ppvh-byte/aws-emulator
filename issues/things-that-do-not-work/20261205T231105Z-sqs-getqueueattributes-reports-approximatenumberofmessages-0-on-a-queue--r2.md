Issue-Source: trace-sweep-divergence
Issue-Trace: sesv2-configuration-set-publishes-delivery-event-to-sns
Issue-Step: task#9
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: sesv2-configuration-set-publishes-delivery-event-to-sns
Issue-Shape-Id: com.amazonaws.sesv2#SimpleEmailService_v2
Issue-Key: sqs|GetQueueAttributes|2xx->2xx|$.Attributes.ApproximateNumberOfMessages
Issue-Commit: 11317d2b98ea2aadb619127d62064d6261538a34

# sqs GetQueueAttributes reports ApproximateNumberOfMessages 0 on a queue subscribed to a configuration-set delivery-event SNS topic

> _Note: this issue was identified against the code base at commit `11317d2b98ea2aadb619127d62064d6261538a34`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetQueueAttributes

## Description
ONE cause on service token sqs (fixture sesv2-configuration-set-publishes-delivery-event-to-sns, step task#9, operation GetQueueAttributes).

Cause 1 of 1: GetQueueAttributes answers HTTP 200 but reports ApproximateNumberOfMessages '0' — for the whole polling window (40 attempts) — on a queue that is subscribed to the SNS topic a sesv2 configuration set's event destination publishes delivery events to. The recording answers 200 with ApproximateNumberOfMessages '1' for the same call, i.e. the fanned-out delivery-event notification is countable on the queue.

AWS: Smithy (services/service-com-amazonaws-sqs-amazonsqs/smithy-model/com-amazonaws-sqs-amazonsqs.json, com.amazonaws.sqs#GetQueueAttributes): input QueueUrl (String, @required) and AttributeNames (AttributeNameList, xmlName AttributeName, flattened); output GetQueueAttributesResult with the single member Attributes (QueueAttributeMap, xmlName Attribute, flattened). The modelled refusals are InvalidAddress (404, awsQueryError InvalidAddress), InvalidAttributeName (400), InvalidSecurity (403), QueueDoesNotExist (400, awsQueryError AWS.SimpleQueueService.NonExistentQueue), RequestThrottled (403) and UnsupportedOperation (400, awsQueryError AWS.SimpleQueueService.UnsupportedOperation). None of them covers 'a message was delivered to the queue but is not counted', so the only correct answer for a queue holding one available message is a 200 whose Attributes map reports ApproximateNumberOfMessages as the number of available messages — here, at least the one notification that was delivered. The cross-service leg (sesv2 SendEmail through a configuration set -> that configuration set's enabled SnsDestination event destination -> the SNS topic -> the subscribed queue) is recorded behavior only: the recording shows one delivery-event notification enqueued and counted. The requirement is that a notification SNS has fanned out to a subscribed queue is stored as an available message and is reflected in ApproximateNumberOfMessages; the literal count '1' is an artifact of this one scenario's single send and is not itself the requirement — the requirement is that the count tracks the stored available messages instead of being pinned at zero.

Emulator: answers HTTP 200 with ApproximateNumberOfMessages '0'. Replay reports "$.Attributes.ApproximateNumberOfMessages: value_mismatch (expected '1', got '0')" and "$.Attributes.ApproximateNumberOfMessages: poll: not in ['1'] after 40 attempt(s) (expected '1', got '0')" — so this is not a timing race: the queue is still empty after the full polling budget. The sibling ReceiveMessage in the same fixture (task#10) likewise returns a 200 with an entirely empty body, consistent with nothing ever being stored on the queue.

Why: a client that watches an SQS queue subscribed to a configuration set's SNS event destination to learn that SES delivery/bounce/complaint events are flowing sees a permanently empty queue and no error. Depth-based logic built on ApproximateNumberOfMessages — readiness gates, backlog alarms, CloudWatch-style scaling decisions, 'wait until the event arrived' polling loops — never fires, and because the call succeeds there is no signal distinguishing 'not yet' from 'the notification was dropped'. Every workflow keyed on the SES event stream arriving in SQS stalls silently.

Fix: two places. (1) the SNS-to-SQS fan-out delivery path that must enqueue a published notification onto every subscribed queue, so the message exists in queue state at all; (2) the SQS queue message state and the GetQueueAttributes handler in the sqs service crate, which must derive ApproximateNumberOfMessages from the stored available-message set rather than reporting a constant zero. GetQueueAttributes must be computed from the same stored message set that ReceiveMessage reads.

Hypothesis (neither the model nor the recording states it): this may be downstream of the sesv2 leg of the same fixture — step task#8 (sesv2 SendEmail through the configuration set) is refused HTTP 400 by the emulator and is reported owned by open issue 20261121T085411Z-sesv2-sendemail-through-a-configuration-set-with-an-sns.md — so the publish that should feed this queue may never run. Replay nonetheless reports THIS cluster as unowned (owned_by empty, stub_path empty): no open issue carries its replay key, and the issue that previously owned it (20261130T060626Z-sqs-approximatenumberofmessages-stays-0-on-a-queue-fed.md) is no longer in the open folder. After the sesv2 refusal is fixed this step must be re-replayed in its own right; if the count is still 0 the fault is in the SNS->SQS delivery and in the attribute computation.

Related open issues, named because they look similar and do NOT carry this step's replay key, so none closes it: 20261205T034301Z-sqs-receivemessage-returns-an-empty-body-on-a.md (the sibling ReceiveMessage step task#10 of this very fixture — same empty-queue root, different operation and replay key) and 20261121T085411Z-sesv2-sendemail-through-a-configuration-set-with-an-sns.md (the upstream sesv2 send). Neither is re-filed here.

Traces: sesv2-configuration-set-publishes-delivery-event-to-sns#task#9.

## Evidence
Replay of wire corpus simparity-wire-aws-v1 against the emulator built from this checkout (emulator_up=true, "/__admin/health answered 200 and the :38967 data listener accepts"): 68 fixtures replayed, 396 steps — 353 passed, 43 mismatched, 0 errored, 0 blocked, score 89.1%, bootstrap_signal=false, 11 divergence clusters.

[mismatch] service=sqs, operation=GetQueueAttributes, fixture sesv2-configuration-set-publishes-delivery-event-to-sns, step task#9, cluster of 1 (affected: sesv2-configuration-set-publishes-delivery-event-to-sns#task#9), stub_path empty, owned_by empty:
  divergence_key: service=sqs|GetQueueAttributes|status=200->200|keys=$.Attributes.ApproximateNumberOfMessages
  expected_status 200, actual_status 200
  $.Attributes.ApproximateNumberOfMessages: value_mismatch (expected '1', got '0')
  $.Attributes.ApproximateNumberOfMessages: poll: not in ['1'] after 40 attempt(s) (expected '1', got '0')

Expected (AWS, recorded): HTTP 200 whose Attributes map reports ApproximateNumberOfMessages counting the delivery-event notification SNS fanned out to the subscribed queue (one in this scenario). The specific value is the stored available-message count, not a required constant.
Actual (emulator): HTTP 200 with ApproximateNumberOfMessages '0', unchanged across the full 40-attempt poll window — the queue holds nothing.

Context in the same fixture: the setup and preceding task steps (sns CreateTopic, sqs CreateQueue, GetQueueAttributes(QueueArn), SetQueueAttributes with a policy allowing sns.amazonaws.com to sqs:SendMessage from that topic, Subscribe(Protocol='sqs'), sesv2 CreateConfigurationSet and CreateConfigurationSetEventDestination with an enabled SnsDestination, identity establishment) replay as passing. Step task#8 (sesv2 SendEmail through the configuration set) is refused HTTP 400 with no MessageId and is reported owned_by 20261121T085411Z-sesv2-sendemail-through-a-configuration-set-with-an-sns.md. Step task#10 (sqs ReceiveMessage, 200 with an empty body) is reported owned_by 20261205T034301Z-sqs-receivemessage-returns-an-empty-body-on-a.md. Neither is re-filed here and neither carries this cluster's replay key.

Model evidence (smithy_query, services/service-com-amazonaws-sqs-amazonsqs/smithy-model/com-amazonaws-sqs-amazonsqs.json): GetQueueAttributes input { QueueUrl: String @required; AttributeNames: AttributeNameList, xmlName AttributeName, xmlFlattened }, output GetQueueAttributesResult { Attributes: QueueAttributeMap, xmlName Attribute, xmlFlattened }; errors InvalidAddress/404 (InvalidAddress), InvalidAttributeName/400 (defaulted), InvalidSecurity/403 (InvalidSecurity), QueueDoesNotExist/400 (AWS.SimpleQueueService.NonExistentQueue), RequestThrottled/403 (RequestThrottled), UnsupportedOperation/400 (AWS.SimpleQueueService.UnsupportedOperation). No modelled error describes an uncounted delivered message, so the divergence is in the attribute's value, not in an error path.

## Steps to Reproduce
1. git_clone this repository, then call replay_wire_corpus (trace set simparity-wire-aws-v1), which builds and boots the emulator from the checkout.
2. Replay fixture sesv2-configuration-set-publishes-delivery-event-to-sns. Its setup passes: sns CreateTopic; sqs CreateQueue; GetQueueAttributes(QueueArn); SetQueueAttributes with a policy allowing sns.amazonaws.com to sqs:SendMessage from that topic; Subscribe(Protocol='sqs', Endpoint=<queue arn>); sesv2 CreateConfigurationSet and CreateConfigurationSetEventDestination with an enabled SnsDestination on that topic; sending-identity establishment.
3. Step task#8 (sesv2 SendEmail with ConfigurationSetName set to that configuration set) is currently refused 400 — owned by 20261121T085411Z-sesv2-sendemail-through-a-configuration-set-with-an-sns.md. Fix or stub that leg so the send is accepted and publishes the delivery event to the configuration set's SNS destination.
4. Step task#9: call sqs GetQueueAttributes on that queue with AttributeNames including ApproximateNumberOfMessages, polling as the fixture does. Observe 200 with ApproximateNumberOfMessages '0' for all 40 attempts, where the recording reports '1'.
5. Verify the attribute is computed from stored state independently of the SES path: SendMessage directly to the same queue, then GetQueueAttributes and confirm ApproximateNumberOfMessages counts it; ReceiveMessage + DeleteMessage and confirm the count returns to 0. If the direct path already counts correctly, the fault is confined to the SNS->SQS fan-out never enqueueing the published notification.
6. Re-replay sesv2-configuration-set-publishes-delivery-event-to-sns#task#9 and confirm a 200 whose ApproximateNumberOfMessages reflects the delivered delivery-event notification.
