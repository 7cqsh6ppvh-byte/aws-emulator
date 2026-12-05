Issue-Source: trace-sweep-divergence
Issue-Trace: ses-inbound-mail-published-by-receipt-rule-sns-action
Issue-Step: task#10
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: ses-inbound-mail-published-by-receipt-rule-sns-action
Issue-Shape-Id: com.amazonaws.ses#SimpleEmailService
Issue-Key: sqs|GetQueueAttributes|2xx->2xx|$.Attributes.ApproximateNumberOfMessages
Issue-Commit: 87c6e37536b6d8887ade0826b1e3e8e1fae3bc4a

# sqs GetQueueAttributes keeps ApproximateNumberOfMessages at 0 on a queue fed by an SES receipt rule's SNS action

> _Note: this issue was identified against the code base at commit `87c6e37536b6d8887ade0826b1e3e8e1fae3bc4a`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetQueueAttributes

## Description
ONE cause on service token sqs, from the wire fixture ses-inbound-mail-published-by-receipt-rule-sns-action.

Cause 1 of 1: GetQueueAttributes answers HTTP 200 whose Attributes.ApproximateNumberOfMessages stays '0' for the whole poll window on a queue that is subscribed to the SNS topic an SES receipt-rule SNS action publishes to, where the recording settles on a non-zero count once the inbound mail notification has been delivered (step task#10).

AWS: Smithy (com.amazonaws.sqs#GetQueueAttributes, model services/service-com-amazonaws-sqs-amazonsqs/smithy-model/com-amazonaws-sqs-amazonsqs.json) — input QueueUrl (String, @required) plus AttributeNames (AttributeNameList, xmlName AttributeName, xmlFlattened); output the single member Attributes (QueueAttributeMap, xmlName Attribute, xmlFlattened); modeled refusals InvalidAddress (404), InvalidAttributeName (400), InvalidSecurity (403), QueueDoesNotExist (400, awsQueryError AWS.SimpleQueueService.NonExistentQueue), RequestThrottled (403, RequestThrottled), UnsupportedOperation (400, AWS.SimpleQueueService.UnsupportedOperation). No modeled error covers 'a message was delivered but is not counted', so for an existing, authorized queue the only correct answer is a 200 whose ApproximateNumberOfMessages is derived from the messages actually available on that queue. The delivery leg is recorded behavior only: after SES's receipt rule fires its SNS action and the topic fans out to the subscribed queue, the recorded 200 counts the enqueued notification. The requirement is that the attribute is computed from the queue's real available-message set, so a delivered notification makes it non-zero; the literal '1' in the recording is just the number of notifications this scenario produces and is not itself part of the requirement.

Emulator: HTTP 200 with Attributes.ApproximateNumberOfMessages = '0', and it keeps answering '0' for the entire window — replay reports "$.Attributes.ApproximateNumberOfMessages: value_mismatch (expected '1', got '0')" and "poll: not in ['1'] after 36 attempt(s)". Nothing is ever enqueued on the subscribed queue. The status (200) and the response shape are correct, so no error code or error message is in play on this step; only the attribute value diverges.

Why: a client that polls queue depth to learn whether an inbound-mail notification reached its target waits out its whole timeout and concludes nothing was produced, even though AWS would show the message waiting. The entire SES receipt-rule -> SNS -> SQS fan-out becomes unobservable, and any backlog, redrive, CloudWatch alarm or autoscaling decision keyed on ApproximateNumberOfMessages sees an idle queue that should hold work.

Fix: the cross-service delivery path that must enqueue an SNS-fanned-out notification onto a subscribed queue, together with the SQS queue message state and the attribute computation in the GetQueueAttributes handler that derives ApproximateNumberOfMessages from the stored available-message set — the attribute must be computed from stored messages, never from a constant or from a counter the delivery path never updates.

Hypothesis (neither the model nor the recording states it): this is downstream of the same fixture's step task#9 (ses SendEmail), which the emulator still refuses with HTTP 400 and which is owned by the open issue 20261130T142216Z-ses-sendemail-is-refused-http-400-on-the.md; with no mail accepted, the receipt rule never fires and nothing can be published or delivered. Replay nonetheless reports this cluster as UNOWNED (owned_by empty, stub_path empty), so it must be re-replayed in its own right. If the queue is still empty after the SendEmail refusal is fixed, the fault lies in the SNS-to-SQS delivery and in the attribute read.

Relation to already-filed issues: 20261130T060626Z-sqs-approximatenumberofmessages-stays-0-on-a-queue-fed.md described this same symptom on this same SES-receipt-rule/SNS fixture but is RESOLVED (status fixed) while the divergence still reproduces, so it does not cover it and this finding is re-filed. Open 20261203T081558Z-sqs-getqueueattributes-reports-approximatenumberofmessages-0-on-a-queue.md reports the same symptom on the eventbridgev2-subscriber-delivers-published-event-to-sqs fixture, not this one, and does not carry this replay key. Open 20261205T034301Z-sqs-receivemessage-returns-an-empty-body-on-a.md owns the sibling step task#11 (ReceiveMessage, empty body on a 200) of this fixture, so that step is not re-filed here.

Traces: ses-inbound-mail-published-by-receipt-rule-sns-action#task#10.

## Evidence
Replay of wire corpus simparity-wire-aws-v1 against the emulator built from this checkout (emulator_up=true; /__admin/health answered 200 and the :42011 data listener accepts): 28 fixtures replayed, 236 steps — 232 passed, 4 mismatched, 0 blocked, 0 errored, score 98.3%, 3 divergence clusters, bootstrap_signal=false.

[mismatch] service=sqs, operation=GetQueueAttributes, fixture ses-inbound-mail-published-by-receipt-rule-sns-action, step task#10, affected_count=1 (affected: ses-inbound-mail-published-by-receipt-rule-sns-action#task#10), stub_path empty, owned_by empty:
  divergence_key: service=sqs|GetQueueAttributes|status=200->200|keys=$.Attributes.ApproximateNumberOfMessages
  expected_status 200, actual_status 200
  $.Attributes.ApproximateNumberOfMessages: value_mismatch (expected '1', got '0')
  $.Attributes.ApproximateNumberOfMessages: poll: not in ['1'] after 36 attempt(s) (expected '1', got '0')

Expected: HTTP 200 whose Attributes.ApproximateNumberOfMessages becomes non-zero once the receipt rule's SNS notification has been delivered to the subscribed queue (the recording settles on '1' because the scenario produces one notification; the count is a function of the queue's contents, not a fixed value).
Actual: HTTP 200 with ApproximateNumberOfMessages = '0' on all 36 polling attempts; the queue never acquires a message.

Context in the same fixture (NOT re-filed here): step task#9 (ses SendEmail) is refused HTTP 400 — expected 200 with $.SendEmailResponse.SendEmailResult.MessageId — and is owned by 20261130T142216Z-ses-sendemail-is-refused-http-400-on-the.md; step task#11 (sqs ReceiveMessage, empty body `{}` on a 200 where a Messages entry with Body/MD5OfBody/MessageId/ReceiptHandle is expected) is owned by 20261205T034301Z-sqs-receivemessage-returns-an-empty-body-on-a.md.

Model evidence (smithy_query, services/service-com-amazonaws-sqs-amazonsqs/smithy-model/com-amazonaws-sqs-amazonsqs.json): GetQueueAttributes input QueueUrl (required, String) + AttributeNames (AttributeNameList, xmlName AttributeName, xmlFlattened); output Attributes (QueueAttributeMap, xmlName Attribute, xmlFlattened); errors InvalidAddress/404, InvalidAttributeName/400, InvalidSecurity/403, QueueDoesNotExist/400 (AWS.SimpleQueueService.NonExistentQueue), RequestThrottled/403, UnsupportedOperation/400 (AWS.SimpleQueueService.UnsupportedOperation). None of these covers withholding a delivered message from the count.

## Steps to Reproduce
1. git_clone this repository, then call replay_wire_corpus (trace set simparity-wire-aws-v1), which builds and boots the emulator from the checkout.
2. Replay fixture ses-inbound-mail-published-by-receipt-rule-sns-action: the queue/topic/subscription and receipt-rule setup steps pass; step task#9 (ses SendEmail) is currently refused 400 (owned by its own open issue).
3. Inspect step task#10: sqs GetQueueAttributes on the subscribed queue with AttributeNames=['ApproximateNumberOfMessages'], polled as the fixture does. Observe '0' on every one of the 36 attempts, where the recording settles on a non-zero count.
4. While fixing, first make the upstream leg work (SendEmail must be accepted, the receipt rule must fire, the SNS action must publish and the topic must fan out to the subscribed queue), then verify that delivery actually enqueues the notification onto the target queue.
5. Confirm the attribute is derived from the queue's stored available-message set rather than a constant: SendMessage directly to the same queue and check that ApproximateNumberOfMessages becomes non-zero and returns to zero once the message is deleted.
6. Re-replay ses-inbound-mail-published-by-receipt-rule-sns-action#task#10 and confirm a non-zero ApproximateNumberOfMessages within the poll window.
