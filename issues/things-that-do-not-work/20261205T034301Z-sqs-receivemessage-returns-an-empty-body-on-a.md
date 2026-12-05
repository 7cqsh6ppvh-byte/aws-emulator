Issue-Source: trace-sweep-divergence
Issue-Trace: sesv2-configuration-set-publishes-delivery-event-to-sns
Issue-Step: task#10
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: sesv2-configuration-set-publishes-delivery-event-to-sns
Issue-Shape-Id: com.amazonaws.sesv2#SimpleEmailService_v2
Issue-Key: sqs|ReceiveMessage|2xx->2xx|$
Issue-Commit: 792dc92494cfa9e424c15a4335654bd7ceecb9ec

# sqs ReceiveMessage returns an empty body on a queue subscribed to a configuration-set delivery-event SNS topic

> _Note: this issue was identified against the code base at commit `792dc92494cfa9e424c15a4335654bd7ceecb9ec`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ReceiveMessage

## Description
ONE cause on service token sqs (fixture sesv2-configuration-set-publishes-delivery-event-to-sns, step task#10, operation ReceiveMessage).

Cause 1 of 1: ReceiveMessage answers HTTP 200 with a completely empty body on a queue that is subscribed to the SNS topic a sesv2 configuration set's event destination publishes delivery events to. The recording answers 200 with a one-entry Messages list for the same call.

AWS: Smithy (services/service-com-amazonaws-sqs-amazonsqs/smithy-model/com-amazonaws-sqs-amazonsqs.json, com.amazonaws.sqs#ReceiveMessage): input QueueUrl (String, @required), AttributeNames (AttributeNameList, xmlName AttributeName, flattened, deprecated in favour of MessageSystemAttributeNames), MessageSystemAttributeNames, MessageAttributeNames, MaxNumberOfMessages, VisibilityTimeout, WaitTimeSeconds, ReceiveRequestAttemptId; output ReceiveMessageResult with a single member Messages (MessageList, xmlName Message, flattened), whose Message carries MessageId, ReceiptHandle, MD5OfBody and Body. The modeled refusals are InvalidAddress (404), InvalidSecurity (403), the KMS.* family (400/403), OverLimit (403, awsQueryError OverLimit), QueueDoesNotExist (400, AWS.SimpleQueueService.NonExistentQueue), RequestThrottled (403) and UnsupportedOperation (400, AWS.SimpleQueueService.UnsupportedOperation) — none of them covers 'a message was delivered to the queue but is not returned', so the only correct answer for a queue holding an available message is a 200 whose Messages list contains it with a MessageId, a ReceiptHandle, the Body and the Body's MD5. The cross-service leg (sesv2 SendEmail through a configuration set -> the configuration set's SNS event destination -> the subscribed queue) is recorded behavior only: the recording shows the delivery-event notification enqueued on the queue and returned by this ReceiveMessage as one Message. The requirement is that a notification SNS has fanned out to a subscribed queue is stored as a receivable message and returned by ReceiveMessage; the specific MD5OfBody value and message count in the recording are artifacts of this one scenario's payload and are not part of the requirement.

Emulator: answers HTTP 200 but with an entirely empty body — replay reports "$: empty_body (expected {'Messages': [{'Body': '<shaped-not-asserted>', 'MD5OfBody': '0af1f8afaff0628470385feaf85d34d0', 'MessageId': '<shaped-not-asserted>', 'ReceiptHandle': '<shaped-not-asserted>'}]}, got {})". No Messages list, and therefore no MessageId, ReceiptHandle, Body or MD5OfBody. The queue holds nothing: the sibling GetQueueAttributes in the same fixture (task#9) reports ApproximateNumberOfMessages '0' for its whole poll window.

Why: a client that consumes email delivery/bounce/complaint events by receiving them off an SQS queue subscribed to the configuration set's SNS destination gets nothing back and no error, so it concludes no event was produced. Event-driven consumers of the SES event stream silently stall, and because the response is a success with an empty result there is no signal distinguishing 'nothing happened yet' from 'the notification was dropped'. Any workflow keyed on receiving the delivery event (suppression bookkeeping, retry logic, per-recipient status) never advances.

Fix: the SNS-to-SQS fan-out delivery path that must enqueue a published notification onto each subscribed queue, and the SQS queue message state plus the ReceiveMessage handler in the sqs service crate that must return stored available messages (with MessageId, ReceiptHandle, Body and the computed MD5OfBody) rather than serializing an empty result. ReceiveMessage must read the same stored message set that ApproximateNumberOfMessages is derived from.

Hypothesis (neither the model nor the recording states it): this may be downstream of the sesv2 leg of the same fixture — step task#8 (sesv2 SendEmail through the configuration set) is refused HTTP 400 by the emulator and is reported owned by open issue 20261121T085411Z-sesv2-sendemail-through-a-configuration-set-with-an-sns.md — so the publish that should feed this queue may never run. Replay nonetheless reports THIS cluster as unowned (owned_by empty, stub_path empty): no open issue carries its replay key. After the sesv2 refusal is fixed this step must be re-replayed in its own right, and if the queue is still empty the fault is in the SNS->SQS delivery and in the ReceiveMessage read path.

Related open issues, named because they look similar and do NOT carry this step's replay key: 20261130T060626Z-sqs-approximatenumberofmessages-stays-0-on-a-queue-fed.md reports the same empty-queue symptom via GetQueueAttributes on a different fixture (ses-inbound-mail-published-by-receipt-rule-sns-action#task#10); 20261203T081558Z-sqs-getqueueattributes-reports-approximatenumberofmessages-0-on-a-queue.md reports it on the EventBridge-v2 subscriber fixture. The sibling GetQueueAttributes step of THIS fixture (task#9) is reported owned by 20261130T060626Z-... and is not re-filed here.

Traces: sesv2-configuration-set-publishes-delivery-event-to-sns#task#10.

## Evidence
Replay of wire corpus simparity-wire-aws-v1 against the emulator built from this checkout (emulator_up=true, "/__admin/health answered 200 and the :35561 data listener accepts"): 68 fixtures replayed, 396 steps — 353 passed, 43 mismatched, 0 errored, 0 blocked, score 89.1%, bootstrap_signal=false, 11 divergence clusters.

[mismatch] service=sqs, operation=ReceiveMessage, fixture sesv2-configuration-set-publishes-delivery-event-to-sns, step task#10, cluster of 1 (affected: sesv2-configuration-set-publishes-delivery-event-to-sns#task#10), stub_path empty, owned_by empty:
  divergence_key: service=sqs|ReceiveMessage|status=200->200|keys=$
  expected_status 200, actual_status 200
  $: empty_body (expected {'Messages': [{'Body': '<shaped-not-asserted>', 'MD5OfBody': '0af1f8afaff0628470385feaf85d34d0', 'MessageId': '<shaped-not-asserted>', 'ReceiptHandle': '<shaped-not-asserted>'}]}, got {})

Expected: HTTP 200 whose body carries a Messages list holding the delivery-event notification that SNS fanned out to the subscribed queue, each entry carrying MessageId, ReceiptHandle, Body and MD5OfBody (the MD5 recorded here is the digest of this scenario's particular notification body, not a required constant).
Actual: HTTP 200 with an empty body — no Messages member at all.

Context in the same fixture: step task#8 (sesv2 SendEmail through the configuration set) is refused HTTP 400 by the emulator (expected 200, $.MessageId missing) and is reported owned_by 20261121T085411Z-sesv2-sendemail-through-a-configuration-set-with-an-sns.md; step task#9 (sqs GetQueueAttributes, 200 with ApproximateNumberOfMessages '0' after 40 polling attempts where '1' was recorded) is reported owned_by 20261130T060626Z-sqs-approximatenumberofmessages-stays-0-on-a-queue-fed.md. Neither is re-filed here and neither carries this ReceiveMessage cluster's replay key.

Model evidence (smithy_query, services/service-com-amazonaws-sqs-amazonsqs/smithy-model/com-amazonaws-sqs-amazonsqs.json): ReceiveMessage input QueueUrl (@required), AttributeNames/MessageSystemAttributeNames/MessageAttributeNames (flattened lists), MaxNumberOfMessages, VisibilityTimeout, WaitTimeSeconds, ReceiveRequestAttemptId; output ReceiveMessageResult { Messages: MessageList, xmlName Message, flattened }; errors InvalidAddress/404, InvalidSecurity/403, KmsAccessDenied/KmsDisabled/KmsInvalidKeyUsage/KmsInvalidState/KmsNotFound/KmsThrottled (400), KmsOptInRequired/403, OverLimit/403, QueueDoesNotExist/400 (AWS.SimpleQueueService.NonExistentQueue), RequestThrottled/403, UnsupportedOperation/400 (AWS.SimpleQueueService.UnsupportedOperation).

## Steps to Reproduce
1. git_clone this repository, then call replay_wire_corpus (trace set simparity-wire-aws-v1), which builds and boots the emulator from the checkout.
2. Replay fixture sesv2-configuration-set-publishes-delivery-event-to-sns: the queue creation, queue ARN read, queue policy, SNS topic + subscription, the sesv2 configuration set and its SNS event destination all pass; step task#8 (sesv2 SendEmail through the configuration set) is currently refused 400 (owned by 20261121T085411Z-sesv2-sendemail-through-a-configuration-set-with-an-sns.md).
3. Step task#10: call sqs ReceiveMessage on that queue as the fixture does. Observe HTTP 200 with an empty body — no Messages member — where the recording returns one Message with MessageId, ReceiptHandle, Body and MD5OfBody.
4. While fixing, first make the upstream leg work (SendEmail through a configuration set must be accepted and must publish the delivery event to the configuration set's SNS destination, and SNS must fan the notification out to every subscribed queue), then verify the delivery actually stores a message on the target queue.
5. Confirm ReceiveMessage reads stored messages rather than always serializing an empty result: SendMessage directly to the same queue, then ReceiveMessage and check the returned entry carries a MessageId, a ReceiptHandle, the Body as sent and MD5OfBody equal to the MD5 digest of that Body; then DeleteMessage with the returned ReceiptHandle and confirm the next ReceiveMessage is empty.
6. Re-replay sesv2-configuration-set-publishes-delivery-event-to-sns#task#10 and confirm a 200 whose Messages list holds the delivery-event notification.
