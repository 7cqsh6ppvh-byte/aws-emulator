Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 061b7a390e1114d905b1eabda12bfc9db4acb17a

# Event publication falls back to the raw signed region for each destination client's endpoint, bypassing the region-label check the module claims it applies

_Filed: 2026-12-06T01:13:08Z_
_Operation: SendVoiceMessage | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `061b7a390e1114d905b1eabda12bfc9db4acb17a`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`crate::state::voice_events::publish` builds one SDK client per destination kind and resolves the Region for each client from the destination ARN through `::service_common::arn::region_of` — which does hold the value to the `[a-z0-9-]` label grammar — but falls back to the raw region the send was signed for whenever the ARN names none (a destination ARN with an empty Region field, or a value that is not an ARN of that vendor, both of which `region_of` reports as `None`). That fallback value is never passed through the label check.

Two statements in this crate are broken by that. First, the module's own doc claims the endpoint Region can only ever be a `[a-z0-9-]` label, "so nothing in it can re-point or truncate an authority"; the fallback is not such a label, because `crate::state::request_region` returns the SigV4 credential-scope region verbatim and the parser behind it only checks that the field is non-empty (it splits on `/`, so `:`, `@`, `?`, `#`, `.` and spaces all survive). Second, `request_region`'s own doc asserts the value "reaches no response, no ARN and no endpoint — so it is used exactly as signed", while these three call sites put exactly that value into an endpoint Region.

The shared helper for precisely this situation already exists and is used elsewhere in the same dependency (`::service_common::arn::region_label`, documented as being "For a service that has to put a caller-supplied Region into an endpoint URL's AUTHORITY"); the ARN path reaches it through `region_of` and the fallback path skips it. The observable effect is that a send signed with a scope region outside the grammar, naming a configuration set whose destination ARN carries no Region, has its client built from that raw value, so the best-effort publication goes to a host nobody named and the call's events are dropped with only a `tracing::warn!` — while the module states the fallback is "the Region the send itself was signed for" and safe by construction.

## Evidence

The guarantee the module claims — services/service-com-amazonaws-pinpointsmsvoice-pinpointsmsvoice/src/state/voice_events.rs:41-49:
```
//! WHAT A DESTINATION CAN ADDRESS: every hop is the AWS SDK driven over this emulator's own
...
//! endpoint is built from the Region alone, read off that ARN's Region field through the
//! shared ARN reader ([`::service_common::arn::region_of`], which admits only a `[a-z0-9-]`
//! label, so nothing in it can re-point or truncate an authority) and falling back to the
//! Region the send itself was signed for.
```
The three call sites that take the unchecked fallback — voice_events.rs:306, 370-371 and 419-420:
```
    let topic_region = ::service_common::arn::region_of(topic_arn, SNS_VENDOR).unwrap_or(region);
...
    let stream_region =
        ::service_common::arn::region_of(stream_arn, FIREHOSE_VENDOR).unwrap_or(region);
...
    let log_region =
        ::service_common::arn::region_of(log_group_arn, LOGS_VENDOR).unwrap_or(region);
```
where `region` is the handler's `crate::state::request_region(ctx.parts())` (src/ops/send_voice_message.rs:175, passed to `publish` at send_voice_message.rs:352-359).

The contradicting statement in the same crate — src/state.rs:358-362:
```
/// The value is a partition key of this store and nothing else — it reaches no response,
/// no ARN and no endpoint — so it is used exactly as signed.
pub fn request_region(parts: &::http::request::Parts) -> String {
    ::emulator_server::sigv4_credential_scope(&parts.headers)
        .map_or_else(|| DEFAULT_REGION.to_string(), |scope| scope.region)
}
```
The existing helper the fallback path skips — services/common/src/arn.rs:330-344:
```
/// For a service that has to put a caller-supplied Region into an endpoint URL's
/// AUTHORITY, which is the one place a Region is not just data: a value carrying `/`,
/// `@`, `:`, `?` or `#` would re-point or truncate that authority, so it is reported as
/// no Region at all ...
pub fn region_label(value: &str) -> Option<&str> {
```
And the parser that lets such a value in — vendor/server/src/lib.rs:1974-1993 (cited only): `let mut fields = credential.split('/');` ... `if access_key_id.is_empty() || date.is_empty() || region.is_empty() || service.is_empty() { return None; }` ... `region: region.to_string(),` — no character set is enforced.

Test coverage: tests/all/voice_event_publication.rs:414-418 ("RULE: the publication is best effort …" / `a_send_is_answered_whatever_its_event_destinations_do_with_the_events`) and tests/all/send_voice_message_region_scope.rs exercise only well-formed region labels, so no test pins the fallback value's form.

## Steps to Reproduce

1. Stand up the service with the harness used by tests/all/voice_event_publication.rs (entitlement set) and a CloudWatch Logs / SNS peer mounted.
2. CreateConfigurationSet + CreateConfigurationSetEventDestination with `Enabled=true`, `MatchingEventTypes` covering `COMPLETED_CALL`, and an `SnsDestination.TopicArn` whose Region field is empty (a partition-global form such as `arn:aws:sns::123456789012:voice-events`), so `arn::region_of` reports no Region and the fallback is taken.
3. Call SendVoiceMessage for that configuration set with an Authorization header whose credential scope region is not a label — e.g. `Credential=AKID/20240101/a:b/sms-voice/aws4_request` (or one containing a space or a dot).
4. Observe that the SNS client for the publication is constructed with that raw value as its Region (voice_events.rs:306-307), i.e. the unvalidated scope value reaches the endpoint authority — contradicting state.rs:358-359 ("it reaches no response, no ARN and no endpoint") and voice_events.rs:46-49 ("admits only a `[a-z0-9-]` label, so nothing in it can re-point or truncate an authority"); the events are then dropped with only a warning instead of being delivered.
