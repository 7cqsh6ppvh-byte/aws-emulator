Issue-Severity: MEDIUM
Issue-Gap-Class: pagination
Issue-Commit: 3092c945993c9f57a8df789c449a5c8883974757

# An upper/mixed-case hex NextToken that encode_token can never mint is honoured as a cursor

_Filed: 2026-12-04T03:19:22Z_
_Operation: ListConfigurationSets | Class: pagination_

> _Note: this issue was identified against the code base at commit `3092c945993c9f57a8df789c449a5c8883974757`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`ListConfigurationSets` renders its continuation token with `hex::encode`, which only ever emits LOWERCASE hex digits, but reads it back with `hex::decode`, which accepts upper- and mixed-case digits as well. An upper-cased re-spelling of an issued token therefore decodes to the same bytes, passes the HMAC verification and resumes the listing — although `decode_token`'s own first doc sentence says it answers `None` "for anything THIS store did not mint" and the handler's cursor rule says a token "altered on the way back" names no position in this listing. The crate's own token suite generalises the same rule ("every alteration of an issued token on the way back is refused rather than seeking somewhere else") but only exercises byte-level alterations (single-byte flips, a dropped byte, an appended byte) and a foreign key, so no test pins the SPELLING, and the only spelling the minter can produce is the lowercase one. Result: a value this service never handed out is served a page (HTTP 200) where the stated rule — and the model's own description of `NextToken` as "a token returned from a previous call to the API" — says it is the modelled `BadRequestException`.

## Evidence

Minting (lowercase only) — services/service-com-amazonaws-pinpointsmsvoice-pinpointsmsvoice/src/ops/list_configuration_sets.rs:332-346:
```
/// Rendered hex rather than base64 because the token travels back in a query string
/// (`?NextToken=...`), where hex needs no escaping while base64's `+` would arrive as a
/// space.
fn encode_token(key: &crate::state::PageTokenKey, after: &str) -> String {
    hex::encode(key.mint(&format!("{TOKEN_SCOPE}{after}")))
}
```
(`hex::encode` writes `0-9a-f` only.)

Reading (accepts a spelling the minter never writes) — list_configuration_sets.rs:348-358:
```
/// The inverse of [`encode_token`]; `None` for anything THIS store did not mint.
///
/// The authenticator is verified, not just the shape: a value that is not hex, one whose
/// bytes this store's key does not authenticate (a cursor a caller assembled from the
/// prefix above, one another store minted, one altered on the way back) and one carrying
/// a cursor of another layout all name no position in this listing.
fn decode_token(key: &crate::state::PageTokenKey, token: &str) -> Option<String> {
    let cursor = key.cursor_of(&hex::decode(token).ok()?)?;
    cursor.strip_prefix(TOKEN_SCOPE).map(str::to_string)
}
```
`hex::decode` is case-insensitive, so `decode_token(key, &issued.to_uppercase())` returns the same cursor as `decode_token(key, &issued)` — a value `encode_token` can never produce is accepted, contradicting "`None` for anything THIS store did not mint".

The rule the crate's own suite states, and the alterations it actually covers — services/service-com-amazonaws-pinpointsmsvoice-pinpointsmsvoice/tests/all/next_token_authentication.rs:287-290:
```
/// RULE: a `NextToken` is only ever readable by the store that minted it — the same
/// cursor issued by another store of the same service names no position here — and every
/// alteration of an issued token on the way back is refused rather than seeking somewhere
/// else.
```
and next_token_authentication.rs:335-356, whose rows are only `tampered[index] ^= 0x01`, `&bytes[..bytes.len() - 1]` and `[bytes.as_slice(), b"x"].concat()` — no row re-spells the hex, so the case behaviour is unpinned.

Model text for the member — smithy_query(query="shape",shape="ListConfigurationSetsRequest"): `NextToken` — "A token returned from a previous call to the API that indicates the position in the list of results."

## Steps to Reproduce

1. Mount `EmulatedService` on `MultiServiceRouter` over one `engine::InMemoryEngine` and grant the entitlement the suites grant (`engine.state::<ComAmazonawsPinpointsmsvoicePinpointsmsvoiceState>().lock().legacy_surface_entitled = true;`).
2. POST /v1/sms-voice/configuration-sets five times with {"ConfigurationSetName":"set-a"} .. "set-e".
3. GET /v1/sms-voice/configuration-sets?PageSize=2 and keep the returned `NextToken` (lowercase hex, as `hex::encode` writes it).
4. GET /v1/sms-voice/configuration-sets?PageSize=2&NextToken=<the same token upper-cased> — observe HTTP 200 and the page ["set-c","set-d"], i.e. a token this store never minted resumed the listing.
5. Compare with next_token_authentication.rs's altered-token rows, which expect 400 BadRequestException with "The following parameter is null, empty or invalid: ['nextToken']" for a token that is not the one issued.
