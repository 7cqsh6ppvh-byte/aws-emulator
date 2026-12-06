Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: sns__sqs.fifo-topic-and-fifo-queue-conversion-to-standard-rejected
Issue-Key: sns__sqs.fifo-topic-and-fifo-queue-conversion-to-standard-rejected|run#16|AssertionError|assert topic_refusal == (
Issue-Commit: f422e20124eed00372e0e03e13da3380aa5cfb0e

# sns__sqs: SetTopicAttributes refuses the immutable FifoTopic attribute with the generic 'Invalid parameter: AttributeName' instead of naming the attribute and the unsupported type change

> _Note: this issue was identified against the code base at commit `f422e20124eed00372e0e03e13da3380aa5cfb0e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
SetTopicAttributes

## Description
Cause 1 of 1: SetTopicAttributes(AttributeName='FifoTopic') on a FIFO topic is refused with the wrong error message. Failing check: sns__sqs.fifo-topic-and-fifo-queue-conversion-to-standard-rejected.

AWS: FifoTopic is a create-time-only attribute — the topic type cannot be changed after CreateTopic. SetTopicAttributes is modelled with InvalidParameterException (HTTP 400, error code 'InvalidParameter'); Smithy (sns model, SetTopicAttributesInput.AttributeName doc) lists the attributes SetTopicAttributes accepts (DeliveryPolicy, DisplayName, MaximumMessageSize, Policy, TracingConfig, the feedback-role/sample-rate attributes, KmsMasterKeyId, SignatureVersion, and for FIFO topics ArchivePolicy, ContentBasedDeduplication, FifoThroughputScope) — FifoTopic is not among them, and the recording shows AWS refusing it specifically rather than as an unknown name. Recorded behavior: HTTP 400, code 'InvalidParameter', message 'Invalid parameter: FifoTopic: Modifying topic type is not supported'. Fixed text: 'Invalid parameter: ' + ': Modifying topic type is not supported'; the variable part is the attribute name taken from the request ('FifoTopic').

Emulator: the same call is refused 400 'InvalidParameter' with message 'Invalid parameter: AttributeName' — the generic unknown/unsupported-attribute-name wording. The attribute the caller named is not echoed and the reason (the topic type is immutable) is not stated. The code and status match; only the message diverges. Because this is the check's first refusal assertion, the rest of the scenario is left unverified by this check: SQS SetQueueAttributes(FifoQueue='false') answering 'InvalidAttributeValue' / 'Invalid value for the parameter FifoQueue. Reason: Modifying queue type is not supported.', FifoTopic/FifoQueue still reading 'true' afterwards, Publish without MessageGroupId answering 'InvalidParameter' / 'Invalid parameter: The MessageGroupId parameter is required for FIFO topics', and the grouped publish reaching the FIFO queue with its MessageGroupId and a generated MessageDeduplicationId.

Why: a client cannot tell the two cases apart. 'Invalid parameter: AttributeName' is what AWS says when the attribute name is not a recognised one at all; a caller (or an IaC/diff tool reconciling a topic whose declared type changed) reads that as a typo or an unsupported SDK/field version and retries or reports the wrong remediation, instead of learning that the topic type is fixed at creation and the topic must be replaced. Tests and error-handling that branch on the message text to distinguish 'unknown attribute' from 'immutable attribute' take the wrong branch.

Fix: the SetTopicAttributes handler's attribute validation in the SNS service crate. FifoTopic (and the other create-time-only topic attributes) must be recognised as known-but-immutable and refused with the attribute-specific message, before the fallthrough that emits the generic 'Invalid parameter: AttributeName' for names it does not know.

Traces: sns__sqs.fifo-topic-and-fifo-queue-conversion-to-standard-rejected. No open issue covers this: 20261123T174035Z-lambda-sns-sqs-sns-settopicattributes-on-an-sqs.md concerns SetTopicAttributes on a delivery-status feedback role, and the open FIFO issues (e.g. 20261129T214620Z-sns-sqs-2-net-new-causes-publishbatch-demotes.md, 20261130T002103Z-sns-publishbatch-does-not-refuse-a-fifo-batch-whose.md) concern PublishBatch.

## Evidence
Expected (AWS): sns.set_topic_attributes(TopicArn=<fifo-topic-arn>, AttributeName='FifoTopic', AttributeValue='false') -> HTTP 400, Error.Code 'InvalidParameter', Error.Message 'Invalid parameter: FifoTopic: Modifying topic type is not supported'.

Actual (emulator): HTTP 400, Error.Code 'InvalidParameter', Error.Message 'Invalid parameter: AttributeName'.

Replay assertion: AssertionError: turning the FIFO topic standard answered ('InvalidParameter', 'Invalid parameter: AttributeName') (check_sns__sqs_fifo_topic_and_fifo_queue_conversion_to_standard_rejected.py, line 108).

The positive controls in the same check pass: SetTopicAttributes(AttributeName='ContentBasedDeduplication', AttributeValue='true') is accepted and reads back 'true', so the defect is confined to the handling of the immutable FifoTopic attribute name.

## Steps to Reproduce
1. sns.create_topic(Name='<name>.fifo', Attributes={'FifoTopic':'true','ContentBasedDeduplication':'false'}).
2. (control) sns.set_topic_attributes(TopicArn=<arn>, AttributeName='ContentBasedDeduplication', AttributeValue='true') -> accepted; get_topic_attributes shows 'true'.
3. sns.set_topic_attributes(TopicArn=<arn>, AttributeName='FifoTopic', AttributeValue='false') -> compare (Error.Code, Error.Message): expected ('InvalidParameter', 'Invalid parameter: FifoTopic: Modifying topic type is not supported'), emulator answers ('InvalidParameter', 'Invalid parameter: AttributeName').
4. Then re-verify the remainder the check could not reach: sqs.set_queue_attributes(QueueUrl=<fifo-queue>, Attributes={'FifoQueue':'false'}) -> ('InvalidAttributeValue', 'Invalid value for the parameter FifoQueue. Reason: Modifying queue type is not supported.'); FifoTopic/FifoQueue still 'true'; sns.publish(TopicArn=<arn>, Message='no group') -> ('InvalidParameter', 'Invalid parameter: The MessageGroupId parameter is required for FIFO topics'); sns.publish(..., MessageGroupId=<grp>) delivers to the FIFO queue carrying that MessageGroupId and a MessageDeduplicationId.
