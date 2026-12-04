Issue-Severity: LOW
Issue-Gap-Class: wrong-behavior
Issue-Commit: e98805db1673cda76f4a5c7b33f895b623fc0c08

# NextToken cursor layout assumes a region label carries no ':', so a token minted for one region is honoured by another region's listing

_Filed: 2026-12-04T12:45:51Z_
_Operation: ListConfigurationSets | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `e98805db1673cda76f4a5c7b33f895b623fc0c08`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`ListConfigurationSets` authenticates its `NextToken` over a cursor whose layout is `<TOKEN_SCOPE><region>:<exclusive-start name>`, built by `cursor_scope`, and verifies it by stripping the prefix `cursor_scope(region, "")`. That decode is unambiguous only if the region label can never contain a `:` — which `cursor_scope`'s own doc asserts as a fact. Nothing in this crate or in the framework enforces it: `crate::state::request_region` takes the region straight out of the SigV4 credential scope and documents that it 'is used exactly as signed', and the framework's parser accepts any non-empty, slash-free field as the region.

Consequence: a request signed for the region `us-east-1:x` stores and lists sets in its own partition, and a `NextToken` minted there carries the cursor `pinpointsmsvoice:configuration-sets:3:us-east-1:x:<name>`. Replayed by a request signed for `us-east-1`, `decode_token` strips `pinpointsmsvoice:configuration-sets:3:us-east-1:` and reads `x:<name>` as the exclusive-start name, so the foreign token is ACCEPTED (HTTP 200) and the `us-east-1` listing silently resumes after a position this listing never handed out — skipping every stored name lexicographically <= `x:<name>` instead of refusing the token. That is exactly what `decode_token`'s doc says must not happen.

## Evidence

The assumption, `services/service-com-amazonaws-pinpointsmsvoice-pinpointsmsvoice/src/ops/list_configuration_sets.rs:357-365`:
```
/// The bytes a cursor of `region`'s listing is minted and verified over: the scope, the
/// region and the exclusive-start name. Written once, so the mint and the verify cannot
/// disagree about the layout.
///
/// A region label carries no `:`, so the region and the name that follows it cannot be read
/// as each other.
fn cursor_scope(region: &str, after: &str) -> String {
    format!("{TOKEN_SCOPE}{region}:{after}")
}
```
The rule it is supposed to guarantee, `src/ops/list_configuration_sets.rs:377-378` (doc of `decode_token`):
```
/// A token this store minted for ANOTHER region's listing is rejected the same way: it
/// names a position among that region's sets, which is not a position among these.
```
and the decode itself, `src/ops/list_configuration_sets.rs:379-384`:
```
fn decode_token(key: &crate::state::PageTokenKey, region: &str, token: &str) -> Option<String> {
    let cursor = key.cursor_of(&hex::decode(token).ok()?)?;
    cursor
        .strip_prefix(&cursor_scope(region, ""))
        .map(str::to_string)
}
```
The other side of the inconsistency, `src/state.rs:310-315`:
```
/// The value is a partition key of this store and nothing else — it reaches no response,
/// no ARN and no endpoint — so it is used exactly as signed.
pub fn request_region(parts: &::http::request::Parts) -> String {
    ::emulator_server::sigv4_credential_scope(&parts.headers)
        .map_or_else(|| DEFAULT_REGION.to_string(), |scope| scope.region)
}
```
and the parser it relies on, `vendor/server/src/lib.rs:1974-1993`, which splits the credential on `/` only and rejects nothing but an empty field:
```
    let mut fields = credential.split('/');
    ...
    if access_key_id.is_empty() || date.is_empty() || region.is_empty() || service.is_empty() {
        return None;
    }
```
Test coverage: `tests/all/next_token_authentication.rs:287-378` (`an_issued_token_is_readable_only_by_the_store_that_issued_it`) covers another STORE's token and byte-level tampering, and `tests/all/configuration_set_region_scope.rs` covers region partitioning, but no row mints a token under a region label containing `:`, so this case is untested.

## Steps to Reproduce

1. Send `POST /v1/sms-voice/configuration-sets` twice with an Authorization header whose credential scope is `AKIDEXAMPLE/20260101/us-east-1:x/sms-voice/aws4_request`, creating sets `a` and `b` in that partition (with `legacy_surface_entitled` set, as the test harnesses do).
2. Create several sets in the plain `us-east-1` partition, e.g. `za`, `zb`, `zc`, by signing with `.../20260101/us-east-1/sms-voice/aws4_request`.
3. `GET /v1/sms-voice/configuration-sets?PageSize=1` signed for region `us-east-1:x` and keep the returned `NextToken`.
4. Replay that token: `GET /v1/sms-voice/configuration-sets?NextToken=<token>` signed for region `us-east-1`.
5. Observed: HTTP 200 with a page of `us-east-1` sets resumed after the exclusive-start name `x:a` (so names <= `x:a` are skipped). Expected per `decode_token`'s documented rule: the token names no position in this region's listing, so `BadRequestException` (HTTP 400) with `The following parameter is null, empty or invalid: ['nextToken']`.
