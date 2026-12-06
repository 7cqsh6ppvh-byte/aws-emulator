Issue-Severity: MEDIUM
Issue-Gap-Class: parameter-ignored
Issue-Commit: e1e23d1cb90232f137c0babf089b82e4f8c2a07a

# SendDataIntegrationEvent silently replaces a provided eventTimestamp with the wall clock when the DateTime->SystemTime conversion fails

_Filed: 2026-12-05T18:01:48Z_
_Operation: SendDataIntegrationEvent | Class: parameter-ignored_

> _Note: this issue was identified against the code base at commit `e1e23d1cb90232f137c0babf089b82e4f8c2a07a`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The handler folds "the caller provided no `eventTimestamp`" and "the caller provided one this emulator could not convert" into the same answer: both store `now`.

`services/service-com-amazonaws-supplychain-galaxypublicapigateway/src/ops/send_data_integration_event.rs:323-326` reads the member as

    let event_timestamp = input
        .event_timestamp
        .and_then(|stamp| ::std::time::SystemTime::try_from(stamp).ok())
        .unwrap_or(now);

`.ok()` throws the conversion failure away, and `.unwrap_or(now)` then treats a stamp the request DID carry exactly as it treats an absent one. The conversion is fallible precisely because `std::time::SystemTime` reached through `TryFrom<DateTime>` cannot hold every instant a Smithy `Timestamp` can express (an instant before the Unix epoch), while the modelled member is a bare `Timestamp` with no `@range`, so a restJson1 body carrying a negative epoch-seconds value is admitted by the boundary walk and reaches this line.

The result is a 200 whose stored `eventTimestamp` is the instant of the send rather than the instant the caller named: both `GetDataIntegrationEvent` and `ListDataIntegrationEvents` then report a value the request never sent, and nothing tells the caller its stamp was discarded. The member's documentation reserves the wall-clock stamp for the case where the value is absent, and the handler's own comment quotes that sentence as the justification for the `unwrap_or(now)` it applies in both cases.

## Evidence

Smithy, `SendDataIntegrationEventRequest$eventTimestamp` (quoted verbatim into the handler header at `src/ops/send_data_integration_event.rs:77-78`):
  "The timestamp (in epoch seconds) associated with the event. If not provided, it will be assigned with current timestamp."

The handler's own comment, `src/ops/send_data_integration_event.rs:321-322`, citing that sentence as the rule it implements:
  "// \"The timestamp (in epoch seconds) associated with the event. If not provided, it
   // will be assigned with current timestamp\" (the member's own documentation)."

The code under that comment, `src/ops/send_data_integration_event.rs:323-326`:
  "let event_timestamp = input
       .event_timestamp
       .and_then(|stamp| ::std::time::SystemTime::try_from(stamp).ok())
       .unwrap_or(now);"
— `.ok()` + `.unwrap_or(now)` applies the "if not provided" branch to a value that WAS provided.

The stored record keeps only the substituted value (`src/state.rs:741` `pub event_timestamp: SystemTime,`) and both reads project it (`src/state.rs:755` `event_timestamp: as_date_time(self.event_timestamp),`), so the wrong stamp is what every later read reports.

Crate-side statement of the rule this breaks — `tests/all/data_integration_event_sends.rs:286-292`:
  "match timestamp {
       // A request that stamped the event is answered with ITS stamp.
       Some(stamp) => assert_eq!(
           event.get(\"eventTimestamp\").and_then(Value::as_i64),
           Some(stamp),
           \"case {case:?}: the caller's eventTimestamp must be persisted, got {event}\""

Test coverage: that rule is exercised only with stamps the conversion accepts — `tests/all/data_integration_event_sends.rs:222-226` (`Some(1_700_000_000)`, `Some(1_700_000_500)`, `None`) and `tests/all/data_integration_event_send.rs:425,433` (`Some(1_767_225_600.0)`, `Some(1_700_000_000.0)`). No row carries a pre-epoch stamp, so nothing pins the substitution.

## Steps to Reproduce

1. POST /api/instance with `{}` to create an instance, and note its `instanceId` (wait for `GetInstance` to report `Active`).
2. POST /api-data/data-integration/instance/{instanceId}/data-integration-events with body `{"eventType":"scn.data.forecast","eventGroupId":"group-one","data":"{}","eventTimestamp":-1}` — a pre-epoch stamp, which the modelled unconstrained `Timestamp` admits and the boundary walk accepts.
3. Observe HTTP 200 and note the returned `eventId`.
4. GET /api-data/data-integration/instance/{instanceId}/data-integration-events/{eventId}.
5. Observe `event.eventTimestamp` is the wall-clock instant of the send, not the `-1` the request carried: the provided member was dropped and the "if not provided" default applied in its place.
