Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: events__sns__sqs.input-transformer-multi-line-template-reaches-the-queue-as-the-sns-message
Issue-Key: events__sns__sqs|PutTargets|ValidationException
Issue-Commit: f422e20124eed00372e0e03e13da3380aa5cfb0e

# events__sns__sqs: PutTargets refuses a valid multi-line quoted InputTemplate with ValidationException, so an input-transformer target cannot be created

> _Note: this issue was identified against the code base at commit `f422e20124eed00372e0e03e13da3380aa5cfb0e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutTargets

## Description
Cause 1 of 1: PutTargets rejects an InputTransformer whose InputTemplate is a multi-line, non-JSON template made of quoted text lines. Failing check: events__sns__sqs.input-transformer-multi-line-template-reaches-the-queue-as-the-sns-message.

AWS: an InputTemplate is EITHER valid JSON OR quoted text with the <var> placeholders of InputPathsMap substituted; Smithy (eventbridge model, InputTransformer.InputTemplate doc) states "Input template where you specify placeholders that will be filled with the values of the keys from InputPathsMap ... Enclose each InputPathsMaps value in brackets: <value>" and only constrains the JSON-object form ("If InputTemplate is a JSON object (surrounded by curly braces), the following restrictions apply: the placeholder cannot be used as an object key"). A template that is several quoted lines separated by newlines is the documented way to produce multi-line text output and is accepted: AWS answers PutTargets 200 with FailedEntryCount 0, and when the rule matches, the SNS target is published a Message equal to the template with each placeholder (including the reserved <aws.events.rule-name>) replaced and each line still quoted. Recorded behavior only for the delivery half: the recording shows PutTargets succeeding and the subscribed queue receiving an SNS envelope whose Type is "Notification", whose TopicArn is the target topic, whose Message is the filled multi-line template, and which carries no Subject.

Emulator: PutTargets is refused 400 ValidationException with the message `Invalid InputTemplate for target <target-id> : [Source: (String)"<template with every placeholder replaced by the literal text null>"; line: <n>, column: <c>]`. In the replay the target id was the check's target id and the quoted source was the template with `<order>`, `<status>` and `<aws.events.rule-name>` all rendered as `null`, reported at line 2, column 1 — i.e. the emulator JSON-parses the template (after substituting nulls for the InputPathsMap variables) and surfaces the parser's own diagnostic. Two things diverge: (a) the call is refused at all, where AWS accepts it, and (b) the message is emulator-authored parser text — the bracketed `[Source: (String)...; line: N, column: C]` tail and the null-substituted echo are not AWS wording for any PutTargets refusal. Because PutTargets never succeeds, the whole transform path (publish to the SNS topic, filled Message in the queue, absence of Subject) is also unverified by this check.

Why: a client that uses the documented multi-line text input transformer — the standard way to emit human-readable multi-line notifications to an SNS/email target — cannot wire its rule at all against the emulator. The failure arrives as ValidationException on PutTargets, so client code reads it as a malformed template and the user is told their valid template is invalid; nothing it can change makes the call succeed. Any transform-to-text flow (ops notifications, chat/email bodies) is unreachable.

Fix: the PutTargets handler's InputTransformer validation in the events (eventbridge/cloudwatchevents) service crate. The template must be accepted when it is not a JSON document: validation should only JSON-validate templates that are JSON (object/array), and must not substitute `null` for InputPathsMap keys when validating. Any refusal it does emit must carry AWS's wording for that error class, not a JSON-parser diagnostic. The rendering side (substitute each InputPathsMap key and the reserved aws.events.* variables, then publish the rendered text as the SNS Message with no Subject) belongs in the rule target delivery path.

Traces: events__sns__sqs.input-transformer-multi-line-template-reaches-the-queue-as-the-sns-message. Related but distinct open issues on the same surface, none of which covers acceptance of a valid multi-line quoted template: 20261201T032334Z-events-sqs-puttargets-accepts-an-unquoted-bare-text.md (the inverse — an invalid bare-text template is accepted), 20261124T132051Z-events-sqs-5-causes-puttargets-refusal-messages-for.md and 20261127T115057Z-events-sqs-6-causes-a-deleted-rule-keeps.md (refusal-message wording for non-JSON Input/InputTemplate).

## Evidence
Expected (AWS): events.put_targets(Rule=<rule>, EventBusName=<bus>, Targets=[{Id: <id>, Arn: <topic-arn>, InputTransformer: {InputPathsMap: {order: '$.detail.order', status: '$.detail.status'}, InputTemplate: '"Order <order> is <status>"\n"Matched by <aws.events.rule-name>"'}}]) -> HTTP 200, FailedEntryCount == 0; after PutEvents, the topic's SQS subscriber holds an SNS envelope with Type == 'Notification', TopicArn == <topic-arn>, no 'Subject' key, and Message == '"Order <order-id> is shipped"\n"Matched by <rule-name>"'.

Actual (emulator): botocore.exceptions.ClientError: An error occurred (ValidationException) when calling the PutTargets operation: Invalid InputTemplate for target topic : [Source: (String)""Order null is null"\n"Matched by null""; line: 2, column: 1]

Message anatomy of the emulator's text: fixed text 'Invalid InputTemplate for target ' + ' : [Source: (String)"' ... '"; line: ', ', column: ' is emulator-authored (a Jackson-style parser diagnostic); the variable parts are the request's target Id ('topic'), the InputTemplate echoed back with every <placeholder> replaced by the literal 'null', and the parser's line/column. AWS emits no such message for this request — it does not refuse it.

## Steps to Reproduce
1. create_event_bus(Name=<bus>); create_topic(Name=<topic>); create_queue(QueueName=<q>) and set its Policy to allow sns.amazonaws.com sqs:SendMessage from the topic; subscribe(TopicArn=<topic>, Protocol='sqs', Endpoint=<queue-arn>).
2. put_rule(Name=<rule>, EventBusName=<bus>, EventPattern={"source":[<source>],"detail-type":["OrderChanged"]}) and set the topic Policy to allow events.amazonaws.com sns:Publish from the rule ARN.
3. put_targets(Rule=<rule>, EventBusName=<bus>, Targets=[{"Id":"topic","Arn":<topic-arn>,"InputTransformer":{"InputPathsMap":{"order":"$.detail.order","status":"$.detail.status"},"InputTemplate":"\"Order <order> is <status>\"\n\"Matched by <aws.events.rule-name>\""}}]).
   -> emulator raises ValidationException; AWS returns FailedEntryCount 0.
4. put_events(Entries=[{EventBusName:<bus>, Source:<source>, DetailType:'OrderChanged', Detail:'{"order":"<id>","status":"shipped","total":12}'}]) and receive from the queue: the SNS Message must be the filled two-line template, each line still quoted, with no Subject member.
