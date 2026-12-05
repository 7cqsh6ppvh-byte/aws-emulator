Issue-Source: trace-sweep-divergence
Issue-Trace: ses-inbound-mail-published-by-receipt-rule-sns-action
Issue-Step: task#10
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: ses-inbound-mail-published-by-receipt-rule-sns-action
Issue-Shape-Id: com.amazonaws.ses#SimpleEmailService
Issue-Key: sqs|GetQueueAttributes|2xx->2xx|$.Attributes.ApproximateNumberOfMessages
Issue-Commit: c437f9b7f6a770a26dfd4b8f92a24f6cd6b9a2b0

# sqs ApproximateNumberOfMessages stays 0 on a queue fed by an SES receipt rule's SNS action

> _Note: this issue was identified against the code base at commit `c437f9b7f6a770a26dfd4b8f92a24f6cd6b9a2b0`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetQueueAttributes

## Description
ONE cause on service token sqs (fixture ses-inbound-mail-published-by-receipt-rule-sns-action, step task#10, operation GetQueueAttributes).

Cause 1 of 1: GetQueueAttributes reports Attributes.ApproximateNumberOfMessages '0' for the entire poll window on a queue subscribed to the SNS topic an SES receipt rule's SNS action publishes to, where the recording settles on a non-zero count once the inbound message has been published and fanned out to the queue.

AWS: Smithy (services/service-com-amazonaws-sqs-amazonsqs/smithy-model/com-amazonaws-sqs-amazonsqs.json, com.amazonaws.sqs#GetQueueAttributes): input QueueUrl (String, @required) and AttributeNames (AttributeNameList, xmlName AttributeName, flattened); output Attributes (QueueAttributeMap, xmlName Attribute, flattened); QueueAttributeName enumerates ApproximateNumberOfMessages alongside ApproximateNumberOfMessagesNotVisible and ApproximateNumberOfMessagesDelayed. The modeled refusals are InvalidAddress (404), InvalidAttributeName (400), InvalidSecurity (403), QueueDoesNotExist (400, awsQueryError AWS.SimpleQueueService.NonExistentQueue), RequestThrottled (403) and UnsupportedOperation (400, AWS.SimpleQueueService.UnsupportedOperation) — none of them covers 'a message was delivered but is not counted', so the only correct answer here is a 200 whose ApproximateNumberOfMessages counts the messages actually available on the queue. The cross-service delivery leg itself is recorded behavior only: after the SES receipt rule's SNS action publishes the inbound mail to its topic and SNS fans the notification out to the subscribed queue, AWS answers 200 with ApproximateNumberOfMessages counting that message; the recording settles on '1'. The requirement is that the counter is derived from the queue's real available-message set and becomes non-zero once a notification has been enqueued — the literal '1' is only the number of messages this scenario produces and is not part of the requirement.

Emulator: answers HTTP 200 but with ApproximateNumberOfMessages '0', and keeps answering '0' for the whole poll window — replay reports "$.Attributes.ApproximateNumberOfMessages: value_mismatch (expected '1', got '0')" and "$.Attributes.ApproximateNumberOfMessages: poll: not in ['1'] after 36 attempt(s) (expected '1', got '0')". Nothing is ever enqueued on the queue: the sibling ReceiveMessage in the same fixture (task#11) answers 200 with an empty body.

Why: a client that polls queue depth to learn whether its inbound-mail pipeline delivered anything waits out the entire window and concludes no mail arrived. Every SES-receipt-rule → SNS → SQS fan-out is unobservable, and any backlog, alarm or autoscaling decision keyed on ApproximateNumberOfMessages reads an empty queue that should hold work. No error ever tells the client otherwise, so the loss is silent.

Fix: the SNS-to-SQS delivery path that must enqueue the fanned-out notification onto the subscribed queue, plus the SQS queue message state and the attribute computation that derives ApproximateNumberOfMessages from the queue's actual available-message set (the GetQueueAttributes handler in the sqs service crate, reading the state the cross-service delivery writes). The attribute must be computed from stored messages, never from a constant or a counter the delivery path does not update.

Hypothesis (neither the model nor the recording states it): this may be downstream of the SES leg of the same fixture — step task#9 (ses SendEmail) is refused HTTP 400 by the emulator and is owned by open issue 20261125T172256Z-ses-sendemail-is-refused-http-400-on-the.md — so the publish that should feed this queue may never run. Replay nonetheless reports THIS cluster as unowned (owned_by empty, stub_path empty): no open issue carries its replay key. After the SES refusal is fixed, this step must be re-replayed in its own right, and if the queue is still reported empty the fault is in the SNS→SQS delivery and in the attribute read.

Related open issues, named because they look similar and do NOT carry this step's replay key: 20261129T140444Z-sqs-approximatenumberofmessages-stays-0-forever-on-a-queue.md reports the same symptom on the EventBridge-v2-subscriber fixture (eventbridgev2-subscriber-delivers-published-event-to-sqs#task#9), a different fixture and a different upstream delivery leg; 20261130T024720Z-sqs-receivemessage-returns-an-empty-result-for-a.md covers ReceiveMessage returning an empty body and owns the sibling step task#11 of THIS fixture, but not this GetQueueAttributes step.

Traces: ses-inbound-mail-published-by-receipt-rule-sns-action#task#10.

## Evidence
Replay of wire corpus simparity-wire-aws-v1 against the emulator built from this checkout (emulator_up=true, /__admin/health answered 200 and the data listener accepts): 28 fixtures replayed, 236 steps — 207 passed, 29 mismatched, 0 errored, 0 blocked, score 87.7%, bootstrap_signal=false, 6 divergence clusters.

[mismatch] service=sqs, operation=GetQueueAttributes, fixture ses-inbound-mail-published-by-receipt-rule-sns-action, step task#10, cluster of 1 (affected: ses-inbound-mail-published-by-receipt-rule-sns-action#task#10), stub_path empty, owned_by empty:
  divergence_key: service=sqs|GetQueueAttributes|status=200->200|keys=$.Attributes.ApproximateNumberOfMessages
  expected_status 200, actual_status 200
  $.Attributes.ApproximateNumberOfMessages: value_mismatch (expected '1', got '0')
  $.Attributes.ApproximateNumberOfMessages: poll: not in ['1'] after 36 attempt(s) (expected '1', got '0')

Expected: HTTP 200 whose Attributes.ApproximateNumberOfMessages becomes non-zero once the SES receipt rule's SNS action has published the inbound mail and SNS has delivered it to the subscribed queue (the recording settles on '1' — one message).
Actual: HTTP 200 with '0' on all 36 polling attempts across the window; the queue never acquires a message.

Context in the same fixture: step task#9 (ses SendEmail) is refused HTTP 400 by the emulator and is reported owned_by 20261125T172256Z-ses-sendemail-is-refused-http-400-on-the.md, and step task#11 (sqs ReceiveMessage, 200 with an empty body) is reported owned_by 20261130T024720Z-sqs-receivemessage-returns-an-empty-result-for-a.md; neither is re-filed here, and neither carries this GetQueueAttributes cluster's replay key.

Model evidence (smithy_query on services/service-com-amazonaws-sqs-amazonsqs/smithy-model/com-amazonaws-sqs-amazonsqs.json): GetQueueAttributes input QueueUrl (@required) + AttributeNames (AttributeNameList, xmlName AttributeName, flattened); output Attributes (QueueAttributeMap, xmlName Attribute, flattened); errors InvalidAddress/404, InvalidAttributeName/400, InvalidSecurity/403, QueueDoesNotExist/400 (AWS.SimpleQueueService.NonExistentQueue), RequestThrottled/403, UnsupportedOperation/400 (AWS.SimpleQueueService.UnsupportedOperation); enum QueueAttributeName includes ApproximateNumberOfMessages, ApproximateNumberOfMessagesNotVisible, ApproximateNumberOfMessagesDelayed.

## Steps to Reproduce
1. git_clone this repository, then call replay_wire_corpus (trace set simparity-wire-aws-v1), which builds and boots the emulator from the checkout.
2. Replay fixture ses-inbound-mail-published-by-receipt-rule-sns-action: the SQS queue creation, queue-ARN read, queue policy, SNS topic and subscription, and the SES receipt rule set / receipt rule with the SNS action all pass; step task#9 (SendEmail) is currently refused 400 (owned by 20261125T172256Z-ses-sendemail-is-refused-http-400-on-the.md).
3. Step task#10: call sqs GetQueueAttributes on that queue with AttributeNames=['ApproximateNumberOfMessages'], polling as the fixture does. Observe '0' on every one of the 36 attempts, where the recording settles on a non-zero count.
4. While fixing, first make the upstream leg work (SendEmail must be accepted so the receipt rule's SNS action publishes the inbound mail, and SNS must fan the notification out to the subscribed queue), then verify the delivery actually enqueues the notification onto the target queue.
5. Confirm the attribute is derived from the queue's stored available-message set rather than a constant: SendMessage directly to the same queue and check that ApproximateNumberOfMessages becomes non-zero and drops again once the message is received and deleted.
6. Re-replay ses-inbound-mail-published-by-receipt-rule-sns-action#task#10 and confirm a non-zero Attributes.ApproximateNumberOfMessages within the poll window.
