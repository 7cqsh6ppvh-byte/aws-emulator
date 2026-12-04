Issue-Severity: LOW
Issue-Gap-Class: wrong-behavior
Issue-Commit: 76ede286695ea40fc8d2a7f8695a32c833240a83

# SendVoiceMessage discards the request's signed region, so the recorded send names a region-scoped configuration set with no region

_Filed: 2026-12-04T15:14:30Z_
_Operation: SendVoiceMessage | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `76ede286695ea40fc8d2a7f8695a32c833240a83`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

SendVoiceMessage is the only handler in this crate that throws the request context away (`let _ = ctx;`) instead of deriving the region the request was signed for. Every other handler of this service starts by resolving `crate::state::request_region(ctx.parts())` and works inside that region's partition, because the store's own documentation declares this a REGIONAL service whose configuration sets live in one region each.

The handler nevertheless records `ConfigurationSetName` — the name of a resource that only exists inside one region's partition — on the `SentVoiceMessage` it pushes onto the store, and that record carries no region beside it. Two consequences inside this crate:

* a send signed for `eu-west-1` is recorded as having used configuration set `X` even when `X` is a set of the `us-east-1` partition and no `X` exists in `eu-west-1`; the record cannot say which region's `X` (if any) it means;
* `sent_messages` sits ABOVE the region partitions, although the state module enumerates exactly what lives above them ("the legacy-surface entitlement and the page-token key"), so the one per-request record this service keeps is the one record that is neither region-partitioned nor listed as account-wide.

Nothing in the response is affected today (no operation reads `sent_messages` back), which is why this is filed LOW — the defect is in the state the handler writes, not in the 200 it answers.

## Evidence

The handler discards the context the siblings use:

`services/service-com-amazonaws-pinpointsmsvoice-pinpointsmsvoice/src/ops/send_voice_message.rs:171`
```rust
        let _ = ctx;
```

Every sibling handler derives the region from the same `ctx`:
* `src/ops/create_configuration_set.rs:154` — `let region = crate::state::request_region(ctx.parts());`
* `src/ops/create_configuration_set_event_destination.rs:155` — `let region = crate::state::request_region(ctx.parts());`
* `src/ops/delete_configuration_set.rs:135`, `src/ops/delete_configuration_set_event_destination.rs:137`, `src/ops/get_configuration_set_event_destinations.rs:143`, `src/ops/list_configuration_sets.rs:182`, `src/ops/update_configuration_set_event_destination.rs:141` — the same line.

The store states the rule the handler skips:

`src/state.rs:12-19`
```text
//! ## Regions
//!
//! This is a REGIONAL service: the region a request is signed for selects which
//! configuration sets it can see and address, so a set created through one region's
//! endpoint is reported, resolved, changed and deleted only by requests signed for that
//! same region. The store therefore holds one [`RegionConfigurationSets`] partition per
//! region, reached with [`request_region`], instead of one flat map keyed by the bare
//! name. What the ACCOUNT holds whatever region it is addressed in — the legacy-surface
//! entitlement and the page-token key — stays above the partitions.
```

and yet the send log is a third thing above the partitions, holding a region-scoped name:

`src/state.rs:74-77`
```rust
    pub sent_messages: Vec<SentVoiceMessage>,
```
`src/state.rs:245-246`
```rust
    pub message_id: String,
    pub configuration_set_name: Option<String>,
```

The handler writes that name with no region:

`src/ops/send_voice_message.rs:289-291`
```rust
        store.sent_messages.push(crate::state::SentVoiceMessage {
            message_id: message_id.clone(),
            configuration_set_name: input.configuration_set_name,
```

Test coverage: `tests/all/configuration_set_region_scope.rs:381-385` asserts the region rule for every operation that addresses a set by name ("RULE: every operation that addresses a configuration set by name resolves that name in the region the request was signed for") and its table contains no SendVoiceMessage row; the send suites read the log account-wide (`tests/all/configuration_set_lifecycle.rs:1007-1021`, `tests/all/minted_message_id_form.rs:127`), so no test pins a region for a send.

## Steps to Reproduce

1. Mount `EmulatedService` on `MultiServiceRouter` over one `engine::InMemoryEngine` and grant the entitlement the suites grant (`engine.state::<ComAmazonawsPinpointsmsvoicePinpointsmsvoiceState>().lock().legacy_surface_entitled = true;`, as tests/all/configuration_set_lifecycle.rs:60-63 does).
2. POST `/v1/sms-voice/configuration-sets` with body `{"ConfigurationSetName":"voice-events"}` and an Authorization credential scope of `AKIDEXAMPLE/20260101/us-east-1/sms-voice/aws4_request` — the set is stored in the `us-east-1` partition only.
3. POST `/v1/sms-voice/voice/message` with body `{"DestinationPhoneNumber":"+14255550199","ConfigurationSetName":"voice-events","Content":{"PlainTextMessage":{"Text":"hello"}}}` and an Authorization credential scope of `AKIDEXAMPLE/20260101/eu-west-1/sms-voice/aws4_request`.
4. Read the store: `store.sent_messages.last().unwrap().configuration_set_name` is `Some("voice-events")`, though `store.region("eu-west-1").configuration_sets` is empty — the recorded send names a set of another region's partition and the record carries no region of its own, while GET `/v1/sms-voice/configuration-sets/voice-events/event-destinations` signed for `eu-west-1` answers 404 for that same name.
