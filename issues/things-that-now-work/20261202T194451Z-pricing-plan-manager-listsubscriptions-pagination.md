Issue-Severity: LOW
Issue-Gap-Class: pagination
Issue-Commit: d17fcaa5f351d2dd60df6e53592e4bb8060d3162

# decode_page_token honours mixed-case hex nextTokens that encode_page_token can never mint

_Filed: 2026-12-02T19:44:51Z_
_Operation: ListSubscriptions | Class: pagination_

> _Note: this issue was identified against the code base at commit `d17fcaa5f351d2dd60df6e53592e4bb8060d3162`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

ListSubscriptions states — in the handler, in the decoder's own doc and in the test suite's rule — that a `nextToken` this service did not issue is refused with the fixed 400 `ValidationException` sentence rather than used as a resume point. The decoder does not hold to that: `encode_page_token` mints a token with `hex::encode`, which emits LOWER-CASE hex digits only, while `decode_page_token` validates it with `hex::decode`, which accepts upper-case and mixed-case hex digits as well. An upper-case spelling of a token (a spelling no page of this service can ever have handed out, since the only mint is `hex::encode`) therefore decodes to a subscription ARN, passes `is_subscription_arn` and is honoured as a cursor, instead of being refused as the unissued token it is.

No behaviour of the page itself changes (the decoded bytes are the same ARN), so the defect is that the gate the crate states for its opaque cursor is not the gate it enforces: the one thing `decode_page_token` promises to reject — a token that "could not have come from here" — is accepted for a whole family of spellings, and the test table that pins rule 4 enumerates every other way a token can fail but no case variant, so nothing in the crate covers it.

## Evidence

The mint is lower-case-only hex:

```
services/service-com-amazonaws-pricingplanmanager-awspricingplanmanager/src/state.rs:855-859
/// Encode a `ListSubscriptions` page's resume point — the ARN of the last summary
/// the page returned — as an opaque `nextToken`.
pub fn encode_page_token(arn: &str) -> String {
    hex::encode(arn.as_bytes())
}
```

The decoder claims the opposite direction is closed, and then uses a case-insensitive decode:

```
services/service-com-amazonaws-pricingplanmanager-awspricingplanmanager/src/state.rs:861-877
/// Decode a `nextToken` produced by [`encode_page_token`]; `None` for a token this
/// service could not have minted.
///
/// A token only ever carries a resume ARN of this service's own shape — it is not
/// encrypted, just hex of that ARN — so a decoded value that is not one cannot have come
/// from here and is refused rather than used as a resume point.
...
pub fn decode_page_token(token: &str) -> Option<String> {
    ...
    let decoded = String::from_utf8(hex::decode(token).ok()?).ok()?;
    is_subscription_arn(&decoded).then_some(decoded)
}
```

The handler restates the same rule it relies on:

```
services/service-com-amazonaws-pricingplanmanager-awspricingplanmanager/src/ops/list_subscriptions.rs:162-166
// The token is opaque to the caller: it only ever carries a resume ARN of this
// service's own shape, so anything else could not have come from here and is a
// bad request rather than a plausible-looking page.
```

Test coverage: `tests/all/subscription_refusal_surface.rs:25-27` states the rule — "4. A `nextToken` this service did not issue is HTTP 400 `ValidationException` with `The nextToken provided is invalid.`" — and its row table (`:435-465`) covers only "not hexadecimal at all, hexadecimal of something that is not an ARN, hexadecimal of another service's ARN, hexadecimal of this service's namespace with another resource type, and a token past the decoder's bound". No row sends a case variant of an issued token, so this spelling is unpinned. `:496-510` covers an issued token being accepted.

## Steps to Reproduce

1. Create enough subscriptions that ListSubscriptions returns a nextToken (more than `LIST_PAGE_SIZE` = 10 records).
2. Call ListSubscriptions and read the returned `nextToken` (lower-case hex, e.g. `61726e3a...`).
3. Upper-case every hex digit of that token (`61726E3A...`) — a string `encode_page_token` can never produce — and send it as `nextToken`.
4. Observe a 200 with the next page (the token is honoured as a resume point) instead of the 400 `ValidationException` "The nextToken provided is invalid." that `decode_page_token`'s doc and the handler comment say a token this service could not have minted gets.
