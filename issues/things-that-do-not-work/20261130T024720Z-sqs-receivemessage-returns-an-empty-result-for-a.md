Issue-Source: trace-sweep-divergence
Issue-Trace: sqs-released-receipt-handle-expires-on-fifo-queue-rejection
Issue-Step: task#14
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: sqs-released-receipt-handle-expires-on-fifo-queue-rejection sqs-send-message-string-attribute-control-characters
Issue-Shape-Id: com.amazonaws.sqs#AmazonSQS
Issue-Key: sqs|ReceiveMessage|2xx->2xx|$
Issue-Commit: f2626751f29798493e3fb1d6007b1ff2f613f90f

# sqs ReceiveMessage returns an empty result for a message that is available for delivery

> _Note: this issue was identified against the code base at commit `f2626751f29798493e3fb1d6007b1ff2f613f90f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ReceiveMessage

## Description
The emulator's SQS receive path answers ReceiveMessage with HTTP 200 and an EMPTY JSON body ({}) on a queue that still holds a message eligible for delivery, so an enqueued message is never handed back to a consumer. One cause follows; it must be closed before this issue is submitted. (It is clustered as one divergence_key -- service=sqs|ReceiveMessage|status=200->200|keys=$ -- across two fixtures: a FIFO queue whose in-flight message's visibility has lapsed, and a standard queue holding a previously sent message.)

--- Cause 1 of 1: an available message is not returned by ReceiveMessage (empty Messages where AWS returns the message) ---
AWS: Smithy (services/service-com-amazonaws-sqs-amazonsqs/smithy-model/com-amazonaws-sqs-amazonsqs.json): ReceiveMessage input QueueUrl @required, MaxNumberOfMessages/VisibilityTimeout/WaitTimeSeconds NullableInteger, MessageSystemAttributeNames targets MessageSystemAttributeList; output has the single member Messages targeting MessageList of com.amazonaws.sqs#Message, whose members are MessageId, ReceiptHandle, MD5OfBody, Body, Attributes (MessageSystemAttributeMap) and MessageAttributes. The enum MessageSystemAttributeName includes ApproximateReceiveCount. ReceiveMessage models NO error for this situation (its error set is InvalidAddress, InvalidSecurity, the KMS.* family, OverLimit, QueueDoesNotExist, RequestThrottled, UnsupportedOperation), so the only correct answer when a message is available is a 200 whose Messages list CONTAINS that message. Recorded behavior for the two states exercised here: (a) a message received on a FIFO queue whose receipt handle has lapsed (the message was released back to the queue) is delivered again on the next ReceiveMessage, with Body and MD5OfBody unchanged, a NEW ReceiptHandle, and Attributes.ApproximateReceiveCount incremented to reflect the second delivery; (b) a message already resident on the queue is returned to the next ReceiveMessage rather than withheld. In the representative recording AWS answered 200 with Messages=[{Attributes:{ApproximateReceiveCount:'2'}, Body:<the sent body>, MD5OfBody:<MD5 of that body>, MessageId:<the id SendMessage returned>, ReceiptHandle:<a fresh handle>}] -- the ids, MD5, body text and count in that run are that run's values; the requirement is that a message that is available is returned at all, with Body/MD5OfBody/MessageId matching what was enqueued and ApproximateReceiveCount counting the deliveries.
Emulator: HTTP 200 with an entirely empty body -- the Messages member is absent altogether (replay reports '$: empty_body (expected {...Messages...}), got {}'). This reproduces on three steps: after a FIFO message's visibility lapses (nothing is ever redelivered) and twice on a standard queue that holds a sent message.
Why: a consumer polling the queue sees it as empty while the message is still there, so the payload is never processed -- it looks exactly like message loss to the client, and no error tells it otherwise. Worse, because the lapsed-visibility case never redelivers, the at-least-once guarantee a client depends on silently does not hold: work abandoned by a crashed consumer is never picked up by another. Any test or pipeline that sends and then receives hangs, retries to exhaustion, or concludes the queue is empty.
Fix: the ReceiveMessage handler together with the queue's in-flight/visibility state in the SQS service state -- the selection of deliverable messages must include messages whose visibility timeout has expired (releasing them back to the queue, invalidating their old handle, issuing a new one and incrementing ApproximateReceiveCount) and must serialize the selected messages into the Messages member instead of returning an empty body.
Traces: sqs-released-receipt-handle-expires-on-fifo-queue-rejection#task#14 (representative), sqs-send-message-string-attribute-control-characters#task#3, sqs-send-message-string-attribute-control-characters#task#5 (same cluster).

Relation to already-open issues: 20261127T152653Z-sqs-refusals-carry-the-wrong-error-class-status.md covers the REFUSAL paths in these same fixtures (expired-handle ChangeMessageVisibility/DeleteMessage accepted as 200, control-character SendMessage accepted as 200) and carries their replay keys; it does NOT carry this ReceiveMessage cluster's key and says nothing about messages failing to be delivered. 20261129T140444Z-sqs-approximatenumberofmessages-stays-0-forever-on-a-queue.md concerns the ApproximateNumberOfMessages attribute on a queue fed by an EventBridge subscriber, not ReceiveMessage's result, and is likewise not this key.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout: 46 fixtures, 411 steps, 389 passed, 20 mismatched, 2 blocked, score 94.6%, emulator_up=true, bootstrap_signal=false. One net-new mismatch cluster (owned_by empty, stub_path empty), service=sqs, operation=ReceiveMessage, verdict=mismatch, divergence_key 'service=sqs|ReceiveMessage|status=200->200|keys=$', affected_count=3:

Representative sqs-released-receipt-handle-expires-on-fifo-queue-rejection#task#14 -- expected status 200, actual status 200:
  $: empty_body
    expected {'Messages': [{'Attributes': {'ApproximateReceiveCount': '2'}, 'Body': 'shipment 4472 packed', 'MD5OfBody': '4cb19902c51f472e61f289df761b85c7', 'MessageId': '315c1ef9-0b29-49a3-86f9-80aacaac8195', 'ReceiptHandle': '<shaped-not-asserted>'}]}
    got {}
(The MessageId, MD5OfBody and body text above are that recording's values; the ReceiptHandle is explicitly shape-only. The requirement is the presence of the message, its Body/MD5OfBody/MessageId agreeing with what was enqueued, a fresh ReceiptHandle, and ApproximateReceiveCount counting the deliveries.)

Other members of the same cluster, same empty-body divergence on a 200:
  sqs-send-message-string-attribute-control-characters#task#3 (ReceiveMessage)
  sqs-send-message-string-attribute-control-characters#task#5 (ReceiveMessage)

Model evidence (services/service-com-amazonaws-sqs-amazonsqs/smithy-model/com-amazonaws-sqs-amazonsqs.json): service AmazonSQS, protocol awsJson1_0 with the awsQueryCompatible modifier; ReceiveMessageResult's only member is Messages (MessageList of com.amazonaws.sqs#Message: MessageId, ReceiptHandle, MD5OfBody, Body, Attributes, MessageAttributes); MessageSystemAttributeName enumerates ApproximateReceiveCount; no modelled error covers 'a message exists but is withheld', so a 200 with no Messages is the emulator asserting the queue is empty when it is not.

## Steps to Reproduce
1. git clone the project repo and boot the emulator built from that checkout.
2. Replay the wire fixture corpus (trace set simparity-wire-aws-v1).
3. Re-replay sqs-released-receipt-handle-expires-on-fifo-queue-rejection and inspect step task#14: a message had been sent to and received from the FIFO queue and its receipt handle allowed to lapse; this ReceiveMessage must answer 200 with Messages containing that message again -- same MessageId/Body/MD5OfBody, a NEW ReceiptHandle, and Attributes.ApproximateReceiveCount reflecting the second delivery. The emulator answers 200 with an empty body.
4. Re-replay sqs-send-message-string-attribute-control-characters and inspect steps task#3 and task#5: each ReceiveMessage on the queue holding the previously sent message must return that message; the emulator answers 200 with an empty body.
5. All three steps must return a non-empty Messages list whose entries carry MessageId, ReceiptHandle, Body, MD5OfBody and the requested system attributes.
