Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: lambda__sesv2.sesv2-eventbridge-rule-missing-resource-policy-negative lambda__sesv2.sesv2-eventbridge-wrong-event-pattern-negative
Issue-Key: lambda__sesv2.sesv2-eventbridge-rule-missing-resource-policy-negative|_drain_for#10|Timeout|resp = sqs.receive_message(
Issue-Key: lambda__sesv2.sesv2-eventbridge-wrong-event-pattern-negative|_drain_for#11|Timeout|resp = sqs.receive_message(
Issue-Commit: 1fe25190b354deb5ad77867e17d6c939d5d42125

# lambda__sesv2: the SESv2 → EventBridge event destination never delivers an "Email Sent" event, so both EventBridge negative-delivery checks never reach a verdict (60 s budget)

> _Note: this issue was identified against the code base at commit `1fe25190b354deb5ad77867e17d6c939d5d42125`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
SendEmail

## Description
Cause 1 of 1: a configuration set carrying an EventBridgeDestination produces no email event on the default event bus, so an EventBridge rule on `source: ["aws.ses"] / detail-type: ["Email Sent"]` never fires its Lambda target and both SESv2→EventBridge negative-delivery checks hang until the suite's 60 s budget ends. Failing check ids: lambda__sesv2.sesv2-eventbridge-rule-missing-resource-policy-negative, lambda__sesv2.sesv2-eventbridge-wrong-event-pattern-negative.

AWS: Smithy (services/service-com-amazonaws-sesv2-simpleemailservice-v2): CreateConfigurationSetEventDestination POST /v2/email/configuration-sets/{ConfigurationSetName}/event-destinations takes a required EventDestination of shape EventDestinationDefinition, whose `EventBridgeDestination.EventBusArn` is required and documented as "The Amazon Resource Name (ARN) of the Amazon EventBridge bus to publish email events to. Only the default bus is supported.", and whose `MatchingEventTypes` is a list of EventType with values SEND, REJECT, BOUNCE, COMPLAINT, DELIVERY, OPEN, CLICK, RENDERING_FAILURE, DELIVERY_DELAY, SUBSCRIPTION; `Enabled` true means "the specified event types are sent to the destinations in this EventDestinationDefinition". SendEmail POST /v2/email/outbound-emails returns a MessageId (OutboundMessageId) and takes the ConfigurationSetName. Beyond the model this is recorded behavior only: the recording shows that a send through such a configuration set with MatchingEventTypes [SEND] puts an event on the default bus which a rule matching source `aws.ses` and detail-type `Email Sent` delivers to a permitted Lambda target within the check's observation window, and that the delivery is suppressed when either the lambda:InvokeFunction grant for events.amazonaws.com is absent or the rule's event pattern does not match. No error code or non-2xx status is involved: every call in the flow is accepted, the asynchronous event simply never appears.

Emulator: both checks report only `Error: Check timed out after 60.0s` with nothing asserted. Each check creates the relay queue/role/function, creates a configuration set with an EventBridgeDestination on the default bus for [SEND], puts an ENABLED rule plus a Lambda target, sends a probe email, proves absence over a fixed observation window, and then runs a positive control that waits for at least one relayed `Email Sent` event (_wait_for_relay_events, up to 180 s). The positive control is the only unbounded wait in each check, and it never completes, so no verdict is produced. Hypothesis (neither the model nor the recording states which component is at fault): the emulator emits no SES email event at all for a send through a configuration set — the same shape as open issue 20261026T065823Z-sesv2-sns-sqs-ses-publishes-no-events-to.md ("no Send event is ever emitted") and open issue 20261026T031713Z-cloudwatch-ses-sesv2-createconfigurationseteventdestination-is-an-unimplemented-scaffold.md — or it emits the event but never routes it from the default bus to the rule's Lambda target. Neither of those open issues carries these two replay keys, and neither names the EventBridge destination; open issue 20261107T091747Z-lambda-sesv2-five-cloudformation-deployed-sesv2-lambda-checks.md is a different scenario (CloudFormation-deployed stacks) and does not cover these checks either.

Why: a client that wires email events to EventBridge (the documented replacement for per-destination plumbing) sees SendEmail succeed and hand back a MessageId while no `Email Sent` event ever arrives on the default bus. Every downstream consumer — rules, Lambda targets, archival, alerting — stays silent, and the absence is indistinguishable from a correctly suppressed delivery, so both the positive and the negative half of an event-delivery contract are unverifiable: code that waits for the event blocks forever rather than failing.

Fix: the SESv2 send path's event-emission step for configuration-set event destinations (the component that turns a send into an email event and publishes it to the configured EventBridgeDestination.EventBusArn when Enabled is true and the event type is in MatchingEventTypes), plus the default-bus → rule → Lambda-target delivery leg it feeds; the event payload must carry source `aws.ses` and detail-type `Email Sent` for a SEND event so an existing rule pattern matches it.

Traces: lambda__sesv2.sesv2-eventbridge-rule-missing-resource-policy-negative and lambda__sesv2.sesv2-eventbridge-wrong-event-pattern-negative, both [mismatch] with detail `Error: Check timed out after 60.0s`.

## Evidence
Expected (AWS / the recording): SendEmail with ConfigurationSetName set on a configuration set holding an enabled EventBridgeDestination (EventBusArn = arn:aws:events:<region>:<account>:event-bus/default, MatchingEventTypes [SEND]) returns 200 with a MessageId, and an email event with source `aws.ses` and detail-type `Email Sent` reaches the default event bus, so an ENABLED rule with pattern {"source":["aws.ses"],"detail-type":["Email Sent"]} and a Lambda target that holds lambda:InvokeFunction for events.amazonaws.com invokes the function (the relay observes at least one event). The same send yields no invocation when the invoke grant is missing, and none when the rule's pattern names a detail-type SES does not emit for a plain send (e.g. "Email Clicked").

Actual (emulator): both checks end with only
  Error: Check timed out after 60.0s
and no response captured:
- [mismatch] lambda__sesv2.sesv2-eventbridge-rule-missing-resource-policy-negative
- [mismatch] lambda__sesv2.sesv2-eventbridge-wrong-event-pattern-negative
In each, the only wait that can hang is the positive control `_wait_for_relay_events(..., min_count=1, timeout_s=180.0)`, which polls the relay queue for an `Email Sent` event; it is never satisfied, so neither the negative assertion nor the positive assertion is ever graded. No error code, HTTP status or error message diverges — every synchronous call is accepted; the asynchronous event is simply absent.

These are the only two failing checks in the whole replay that are not already owned by an open issue.

## Steps to Reproduce
1. Verify a sending identity for the account's DNS-baseline domain (GetEmailIdentity reports VerifiedForSendingStatus true).
2. sqs CreateQueue (relay), iam CreateRole allowing sqs:SendMessage, lambda CreateFunction for a handler that relays its event to the queue; wait for State == Active.
3. sesv2 CreateConfigurationSet, then CreateConfigurationSetEventDestination with EventDestination = {Enabled: true, MatchingEventTypes: ["SEND"], EventBridgeDestination: {EventBusArn: "arn:aws:events:<region>:<account>:event-bus/default"}}.
4. events PutRule with EventPattern {"source":["aws.ses"],"detail-type":["Email Sent"]}, State ENABLED, then PutTargets with the function ARN; lambda AddPermission with Action lambda:InvokeFunction, Principal events.amazonaws.com, SourceArn = the rule ARN.
5. sesv2 SendEmail with that ConfigurationSetName to success@simulator.amazonses.com.
6. Poll the relay queue for a relayed event whose detail-type is "Email Sent": on AWS one arrives; on the emulator none ever does, so the check is cut off by the 60 s budget.
7. Re-replay the two check ids in trace_ids to confirm a fix.
