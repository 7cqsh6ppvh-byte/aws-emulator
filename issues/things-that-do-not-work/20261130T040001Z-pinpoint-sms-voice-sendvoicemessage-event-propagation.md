Issue-Severity: MEDIUM
Issue-Gap-Class: event-propagation
Issue-Commit: b10018aebec5beb774a0d5d7ad9f5c179dfc9b92

# An accepted voice message publishes no event to the configuration set's event destinations

_Filed: 2026-11-30T04:00:01Z_
_Operation: SendVoiceMessage | Class: event-propagation_

> _Note: this issue was identified against the code base at commit `b10018aebec5beb774a0d5d7ad9f5c179dfc9b92`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

A configuration set's event destinations are stored faithfully (CloudWatch Logs / Kinesis Data Firehose / SNS target, `Enabled`, `MatchingEventTypes`) and read back by `GetConfigurationSetEventDestinations`, but nothing ever publishes to them. `SendVoiceMessage` accepts a call, mints a `MessageId`, and appends a record to the emulator's own `sent_messages` log — it never reads `store.configuration_sets`, never looks at the destinations attached to the `ConfigurationSetName` the request named, and explicitly discards the operation context (`let _ = ctx;`) that carries the in-process transport a publish would go out on. So an `Enabled` destination matching `INITIATED_CALL`/`ANSWERED`/`COMPLETED_CALL`/… receives nothing for any call this emulator accepts, and a developer wiring voice-event delivery sees an empty SNS topic / log group / delivery stream for every send. The configuration set + event destination surface is therefore inert: it stores a subscription that is never honoured. This is not a capability the workspace lacks — `services/common`, already a dependency of this crate (it is used here for `arn`, `page_tokens`, `claims_request` and `error_detail_member`), provides the one in-process SNS/Firehose/CloudWatch client construction a service publishes through.

## Evidence

Smithy states the delivery as the behaviour of the member this crate stores:

* `EventDestinationDefinition$Enabled` (smithy_query query="shape" shape="EventDestinationDefinition"): "Indicates whether or not the event destination is enabled. If the event destination is enabled, then Amazon Pinpoint sends response data to the specified event destination."
* `UpdateConfigurationSetEventDestination` (smithy_query query="doc"): "An event destination is a location that you publish information about your voice calls to. For example, you can log an event to an Amazon CloudWatch destination when a call fails."
* `EventType` values (smithy_query query="shape" shape="EventType"): `INITIATED_CALL, RINGING, ANSWERED, COMPLETED_CALL, BUSY, FAILED, NO_ANSWER` — the events a destination reports.

The send handler does the opposite — it writes only the emulator's own log and throws the transport seam away:

* `services/service-com-amazonaws-pinpointsmsvoice-pinpointsmsvoice/src/ops/send_voice_message.rs:171`: `let _ = ctx;`
* same file:289-309: `store.sent_messages.push(crate::state::SentVoiceMessage { message_id: message_id.clone(), configuration_set_name: input.configuration_set_name, … });` — the ONLY store write the send makes; `store.configuration_sets` is never read anywhere in this handler.
* `…/src/state.rs:58-61`: "/// Every voice message `SendVoiceMessage` accepted, oldest first … pub sent_messages: Vec<SentVoiceMessage>," — the record exists only so "a developer can observe what was sent" (`…/src/ops/send_voice_message.rs:78`), not to deliver anything.

Meanwhile the destinations ARE stored and reported, so the emulator claims the subscription exists:

* `…/src/ops/create_configuration_set_event_destination.rs:291-301`: `set.event_destinations.insert(destination_name.clone(), crate::state::EventDestinationRecord { … enabled: definition.enabled, matching_event_types, cloud_watch_logs: …, kinesis_firehose: …, sns: … });`
* `…/src/ops/get_configuration_set_event_destinations.rs:198-209`: projects every one of them back, including `enabled` and `matching_event_types`.

The publishing hop is already available to this crate:

* `services/common/src/sns_client.rs:33`: `pub fn sns_client(callback: &EmbeddedEmulator, region: &str) -> ::aws_sdk_sns::Client`, documented at `services/common/src/sns_client.rs:3-11` as "The ONE construction of the in-process Amazon SNS client an emulated service PUBLISHES a notification through … reached … through the operation callback ([`smithy_server_runtime::OperationContext::callback`])" — the very `ctx` the send handler discards. Siblings for the other two targets exist beside it (`services/common/src/firehose_client.rs`, `services/common/src/cloudwatch_logs.rs`).

Test coverage: `tests/all/event_destination_record_mapping.rs` and `tests/all/configuration_set_lifecycle.rs` assert only that a destination reads back as created; `tests/all/voice_message_content_record.rs` and `tests/all/minted_message_id_form.rs` assert only the `MessageId` and the `sent_messages` record. No suite asserts that any event reaches a destination, so nothing pins the current silence as intended.

## Steps to Reproduce

1. Mount the emulator and grant the account the legacy-surface entitlement the resource-scoped actions need (as `tests/all/configuration_set_lifecycle.rs:60-63` does: `engine.state::<ComAmazonawsPinpointsmsvoicePinpointsmsvoiceState>().lock().legacy_surface_entitled = true;`).
2. POST /v1/sms-voice/configuration-sets with {"ConfigurationSetName": "voice-events"} -> 200.
3. POST /v1/sms-voice/configuration-sets/voice-events/event-destinations with {"EventDestinationName": "to-sns", "EventDestination": {"Enabled": true, "MatchingEventTypes": ["INITIATED_CALL", "COMPLETED_CALL"], "SnsDestination": {"TopicArn": "arn:aws:sns:us-east-1:000000000000:voice-events"}}} -> 200.
4. GET /v1/sms-voice/configuration-sets/voice-events/event-destinations -> 200, and the destination reads back enabled with both event types: the emulator says the subscription is live.
5. POST /v1/sms-voice/voice/message with {"ConfigurationSetName": "voice-events", "DestinationPhoneNumber": "+14255550182", "OriginationPhoneNumber": "+12065550100", "Content": {"PlainTextMessage": {"Text": "a call"}}} -> 200 with a MessageId.
6. Receive from the SNS topic (or inspect the CloudWatch Logs / Firehose target for the equivalent destination kinds): nothing was ever published. `send_voice_message.rs` never read `store.configuration_sets`, so no INITIATED_CALL/COMPLETED_CALL event was emitted for the accepted call.
