Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: sns.topic-set-attribute-immutable-rejected
Issue-Shape-Id: com.amazonaws.sns#AmazonSimpleNotificationService
Issue-Key: sns.topic-set-attribute-immutable-rejected|run#7|AssertionError|assert message == "Invalid parameter: AttributeName", (
Issue-Commit: 564800c116fe087f7a6dae9fc20c1a83c204468d

# sns SetTopicAttributes: refusing the creation-only FifoTopic attribute states an emulator-authored "Modifying topic type is not supported" sentence instead of AWS's fixed "Invalid parameter: AttributeName"

> _Note: this issue was identified against the code base at commit `564800c116fe087f7a6dae9fc20c1a83c204468d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
SetTopicAttributes

## Description
ONE net-new root cause of service `sns`, grounded in a failing check of this suite run that carries neither an ALREADY FILED nor an OWNED marker.

=== Cause 1 of 1: SetTopicAttributes refuses an attribute name it cannot set with the wrong message ===
Failing check: sns.topic-set-attribute-immutable-rejected
AWS: Smithy (com.amazonaws.sns#SetTopicAttributes) takes TopicArn, AttributeName (both required) and AttributeValue, and declares InvalidParameterException (errorKind client, httpError 400, awsQueryError code `InvalidParameter`). FifoTopic is a CREATION-only attribute — it is settable only through CreateTopic's Attributes map and is not in the set SetTopicAttributes accepts — so an attempt to flip it after creation is refused 400 / `InvalidParameter` with the terse message `Invalid parameter: AttributeName`. That message is entirely FIXED text: it names the offending request MEMBER (AttributeName) and nothing else — it carries no attribute name, no submitted value and no reason clause, and nothing in it is derived from the request or from a per-run value. The attribute itself must be left untouched (real SNS omits FifoTopic from GetTopicAttributes altogether for a standard topic, i.e. absence means false) and a sibling SetTopicAttributes call for a mutable attribute (DisplayName) on the same topic must still succeed.
Emulator: the refusal is correctly classified — HTTP 400 and Error.Code `InvalidParameter` — but the message is an emulator-authored sentence framed by the ATTRIBUTE rather than the member, with an appended reason clause: `Invalid parameter: FifoTopic: Modifying topic type is not supported`. (That reason wording is SQS's SetQueueAttributes/FifoQueue sentence; SNS does not word this refusal that way.) The check fails on exactly that assertion, so the state-unchanged and DisplayName-still-settable halves of the contract were not graded.
Why: the message is part of the API contract for this error class. A client, SDK test or log pipeline that keys on AWS's `Invalid parameter: AttributeName` to distinguish "this attribute name is not settable here" from a bad attribute VALUE (which AWS reports with the attribute-framed `Invalid parameter: <Name>: <reason>` form) mis-classifies the emulator's answer: it reads as a value-level complaint about FifoTopic, so retry/repair logic that strips or rewrites the value loops instead of failing fast, and parity assertions against recorded AWS text fail.
Fix: the SetTopicAttributes handler's attribute-NAME validation in the SNS topic-attribute write path — an attribute that is not in SetTopicAttributes' settable set (FifoTopic and the other creation-only names) must be refused with the fixed `Invalid parameter: AttributeName` sentence, keeping status 400 and code `InvalidParameter`, and must leave the stored attributes unchanged. The attribute-framed `Invalid parameter: <AttributeName>: <reason>` form stays correct for invalid VALUES of settable attributes and must not change.
Traces: sns.topic-set-attribute-immutable-rejected

Related but NOT covering: open 20261123T174035Z-lambda-sns-sqs-sns-settopicattributes-on-an-sqs.md (SetTopicAttributes on a delivery-status feedback role never settles) and fixed 20261108T104640Z-sqs-setqueueattributes-naming-fifoqueue-on-a-standard-queue.md (the SQS analogue, a different service's message). Neither carries this check.

## Evidence
Behavioral suite replay against the emulator built from this checkout: 663/765 passed (86.7%), bootstrap_signal=false. Under heading `### sns` (243/263, 20 failed):

[mismatch] sns.topic-set-attribute-immutable-rejected
  File "check_sns_topic_set_attribute_immutable_rejected.py", line 49, in run
    assert message == "Invalid parameter: AttributeName"
  AssertionError: unexpected refusal message when mutating FifoTopic: 'Invalid parameter: FifoTopic: Modifying topic type is not supported'

Expected (AWS): HTTP 400, Error.Code 'InvalidParameter', Error.Message 'Invalid parameter: AttributeName' — the whole sentence is fixed text naming the request member.
Actual (emulator): HTTP 400, Error.Code 'InvalidParameter' (both correct), Error.Message 'Invalid parameter: FifoTopic: Modifying topic type is not supported' — attribute-framed with an appended reason clause.

Model facts used: smithy_query(query='operation', operation='SetTopicAttributes', model_path='services/service-com-amazonaws-sns-amazonsimplenotificationservice/smithy-model/com-amazonaws-sns-amazonsimplenotificationservice.json') — input {TopicArn (required), AttributeName (required), AttributeValue}; errors include InvalidParameterException (client, httpError 400, awsQueryError {code: InvalidParameter, httpResponseCode: 400}).

Not graded because the check stopped at the message assertion, and expected to keep holding after the fix: GetTopicAttributes must still omit FifoTopic for the standard topic (absence == false, unchanged by the refused call), and SetTopicAttributes(AttributeName='DisplayName', AttributeValue=<any>) on the same topic must still succeed and read back.

## Steps to Reproduce
0. git_clone the repo, build and boot the emulator, run the behavioral suite and re-replay the check id in trace_ids to confirm a fix.

1. CreateTopic(Name=<any standard topic name>) (optionally with Tags) and note the TopicArn.
2. GetTopicAttributes(TopicArn=<arn>): FifoTopic must be ABSENT from Attributes for a standard topic.
3. SetTopicAttributes(TopicArn=<arn>, AttributeName='FifoTopic', AttributeValue='true'). AWS refuses with HTTP 400, Error.Code 'InvalidParameter' and Error.Message exactly 'Invalid parameter: AttributeName'; the emulator answers the same status and code but Error.Message 'Invalid parameter: FifoTopic: Modifying topic type is not supported'.
4. GetTopicAttributes(TopicArn=<arn>) again: FifoTopic must still be absent (the refused call must not mutate state).
5. Control that must keep passing: SetTopicAttributes(TopicArn=<arn>, AttributeName='DisplayName', AttributeValue=<a new name>) succeeds and GetTopicAttributes reports that DisplayName.
6. Control for the other error class that must keep its attribute-framed wording: a BAD VALUE for a settable attribute (e.g. AttributeName='RawMessageDelivery'-style value faults on the subscription surface, or an out-of-range numeric topic attribute) keeps the 'Invalid parameter: <AttributeName>: <reason>' form.
