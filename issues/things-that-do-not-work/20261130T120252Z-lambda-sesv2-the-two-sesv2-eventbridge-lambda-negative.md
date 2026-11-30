Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: lambda__sesv2.sesv2-eventbridge-rule-missing-resource-policy-negative lambda__sesv2.sesv2-eventbridge-wrong-event-pattern-negative
Issue-Key: lambda__sesv2.sesv2-eventbridge-rule-missing-resource-policy-negative|_drain_for#10|Timeout|resp = sqs.receive_message(
Issue-Key: lambda__sesv2.sesv2-eventbridge-wrong-event-pattern-negative|_drain_for#11|Timeout|resp = sqs.receive_message(
Issue-Commit: ee9f3a12ea40bc29bc7b7d429e885a9b83504442

# lambda__sesv2: the two SESv2→EventBridge→Lambda negative-delivery checks never reach a verdict — the scenario is unservable inside the 60 s budget

> _Note: this issue was identified against the code base at commit `ee9f3a12ea40bc29bc7b7d429e885a9b83504442`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
SendEmail

## Description
Cause 1 of 1: the SESv2 configuration-set EventBridge-destination path (SendEmail -> configuration set with an enabled EventBridgeDestination -> EventBridge rule -> Lambda target -> SQS relay) never settles, so both negative-delivery checks in this scenario are cut off by the suite's 60 s budget instead of answering.

AWS: a SESv2 SendEmail that names a ConfigurationSetName whose set carries an enabled EventDestination with EventBridgeDestination.EventBusArn and MatchingEventTypes containing SEND publishes an event with source "aws.ses" and detail-type "Email Sent" onto that bus within seconds of acceptance. An EventBridge rule whose EventPattern matches invokes its Lambda target ONLY when the function's resource policy grants lambda:InvokeFunction to the principal events.amazonaws.com with the rule ARN as SourceArn (lambda AddPermission); with no such statement the target is not invoked and nothing is relayed, and after the grant is added on the same rule and target a resend IS delivered. Likewise a rule whose EventPattern names a detail-type SES does not emit for a plain SendEmail ("Email Clicked") is not matched, while a second rule on the same function whose pattern matches is. Both checks are written around that asymmetry: a fixed 75 s absence window that must stay empty, then a positive control that must deliver. Status/code/message are not at issue here — the recording reaches these assertions; the emulator never does. Recorded behavior only for the timing: the recording completes both flows.

Emulator: both checks report nothing but "Error: Check timed out after 60.0s". No response was captured and no assertion in either check was evaluated, so neither the absence leg nor the positive-control leg produced a verdict. Hypothesis (neither the model nor the recording states which step stalls): the SEND event is never published to the configuration set's EventBridgeDestination, or the matching rule never invokes its Lambda target, so the positive-control poll (_wait_for_relay_events, up to 180 s) can never satisfy its predicate and the run budget ends first. This is the same shape as the already-fixed issues 20261101T210635Z-lambda-sesv2-sesv2-send-bounce-events-never-reach.md, 20261102T110414Z-lambda-sesv2-a-sesv2-delivery-event-never-reaches.md and 20261114T170134Z-lambda-sesv2-send-and-bounce-email-events-never.md, and the same class as the still-open 20261107T091747Z-lambda-sesv2-five-cloudformation-deployed-sesv2-lambda-checks.md — none of those carries the two replay keys below, so this cluster is not covered by them. Note for the fixer: each check also spends a fixed 75 s observation window (_drain_for, timeout_s=75.0) proving absence before it reaches its positive control, so the whole scenario must become servable well inside the suite budget for these two to answer at all.

Why: a client that wires SES email events to Lambda through an EventBridge destination cannot tell a missing lambda:InvokeFunction grant, or a non-matching event pattern, from an event that was never published at all — every outcome looks identical (nothing arrives), and the permission boundary EventBridge is supposed to enforce is unobservable in both directions.

Fix: the SESv2 send path's configuration-set event-destination publication for EventBridgeDestination, and the EventBridge rule-to-Lambda-target invoke path that applies the function's resource policy — whichever of the two never reaches its terminal condition. The two checks below are the examples.

Traces: lambda__sesv2.sesv2-eventbridge-rule-missing-resource-policy-negative, lambda__sesv2.sesv2-eventbridge-wrong-event-pattern-negative (both listed under the suite report's ### lambda__sesv2 heading).

## Evidence
Expected (AWS / the recording): each check completes. (1) missing-resource-policy: SendEmail through the configuration set publishes an "Email Sent" event; the rule's Lambda target is NOT invoked because no lambda:InvokeFunction statement grants events.amazonaws.com for the rule ARN, so the 75 s observation window collects zero relayed events; after AddPermission(Principal=events.amazonaws.com, SourceArn=<rule arn>, Action=lambda:InvokeFunction) on the SAME rule/target a resend relays at least one event whose detail-type is "Email Sent". (2) wrong-event-pattern: a rule patterned on detail-type "Email Clicked" is not matched by the send, so the window stays empty, while a permitted second rule patterned on "Email Sent" does deliver.

Actual (emulator): both checks report only
  Error: Check timed out after 60.0s
with no captured response and no assertion evaluated:
- [mismatch] lambda__sesv2.sesv2-eventbridge-rule-missing-resource-policy-negative — Error: Check timed out after 60.0s
- [mismatch] lambda__sesv2.sesv2-eventbridge-wrong-event-pattern-negative — Error: Check timed out after 60.0s

These are the only two failing checks in this suite run that are neither marked ALREADY FILED nor OWNED by an existing issue.

## Steps to Reproduce
1. Discover the account's DNS-baseline public hosted zone through route53 ListHostedZones/ListTagsForResource and confirm sesv2 GetEmailIdentity reports VerifiedForSendingStatus for that domain; use an address under it as FromEmailAddress.
2. sqs CreateQueue (relay queue); iam CreateRole trusting lambda.amazonaws.com with sqs:SendMessage on that queue; lambda CreateFunction (python3.12, handler relays its event to the queue with RELAY_QUEUE_URL in the environment) and wait for State=Active.
3. sesv2 CreateConfigurationSet, then CreateConfigurationSetEventDestination with EventDestination={Enabled:true, MatchingEventTypes:["SEND"], EventBridgeDestination:{EventBusArn:"arn:aws:events:<region>:<account>:event-bus/default"}}.
4. events PutRule(EventPattern={"source":["aws.ses"],"detail-type":["Email Sent"]}, State=ENABLED) and PutTargets naming the function ARN — but do NOT call lambda AddPermission.
5. sesv2 SendEmail(FromEmailAddress=<baseline address>, ToAddresses=["success@simulator.amazonses.com"], ConfigurationSetName=<set>) and drain the relay queue for 75 s: it must stay empty.
6. lambda AddPermission(StatementId, Action=lambda:InvokeFunction, Principal=events.amazonaws.com, SourceArn=<rule arn>), resend, and poll the queue: an event with detail-type "Email Sent" must arrive.
7. For the second check, replace step 4/6 with a rule patterned on detail-type "Email Clicked" that IS permitted (must deliver nothing) plus a permitted rule patterned on "Email Sent" (must deliver).
8. Observe that neither flow reaches a verdict: the awaited relay never arrives and the check is cut off at 60 s.
9. Re-replay the two check ids in trace_ids to confirm a fix.
