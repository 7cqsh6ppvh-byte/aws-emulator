Issue-Severity: MEDIUM
Issue-Gap-Class: pagination
Issue-Commit: 6c25c05a28fd5ead79d1b728bec8c2fc8ae3249e

# nextToken's resume offset is unauthenticated, so a caller-edited token is honoured although parse_token documents a refusal for a token this service did not mint

_Filed: 2026-12-05T14:57:03Z_
_Operation: ListRecommendedActions | Class: pagination_

> _Note: this issue was identified against the code base at commit `6c25c05a28fd5ead79d1b728bec8c2fc8ae3249e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`parse_token` claims to answer `ValidationException` for any value that is "not a token this service minted over this selection", and the per-field message of that refusal states "not a pagination token issued by this service". But the only two things the code checks are (a) the token's SHAPE (40 lowercase-hex characters) and (b) that its leading 32 characters equal `query_fingerprint(&filters)` — an UNKEYED `sha2::Sha256` digest over a canonical encoding built entirely out of the caller's own `filter` members. Nothing authenticates the trailing 8 hex characters, which carry the resume OFFSET in the clear.

Consequence: a caller that received any real token `T` for a filter `F` can rewrite the last 8 characters of `T` to any value and the service honours the resulting position for `F`. `handle` then clamps the forged offset (`let start = resume_at.min(matching.len())`), so a position the service never offered is served as HTTP 200 — an empty page for an offset past the end, or a mid-list page that skips records — instead of the refusal the handler's own doc promises. A caller does not even need to recompute the digest: it can copy the fingerprint half of a token it legitimately received.

The workspace already carries the single helper for exactly this rule, in a crate this crate already depends on (`service-common`): `service_common::page_tokens::PageTokenKey::mint` / `cursor_of`, whose module doc states the rule and the failure mode verbatim. This crate hand-rolls the check and the hand-rolled version cannot distinguish a token it minted from one a caller built.

## Evidence

The rule the handler states for itself — services/.../src/ops/list_recommended_actions.rs:912-913:
```
/// The offset `token` resumes at, or a `ValidationException` when it is not a token
/// this service minted over this selection.
```
and the message it refuses with — src/ops/list_recommended_actions.rs:857-860:
```
        (
            "nextToken".to_string(),
            "not a pagination token issued by this service".to_string(),
        ),
```

What the code actually checks — src/ops/list_recommended_actions.rs:926-943 (the whole body of `parse_token`):
```
    if token.len() != TOKEN_LEN || !token.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f')) {
        return Err(malformed());
    }
    let (token_fingerprint, offset) = token.split_at(TOKEN_FINGERPRINT_LEN);
    if token_fingerprint != fingerprint {
        return Err(member_value_refused(...));
    }
    usize::from_str_radix(offset, 16).map_err(|_| malformed())
```
The fingerprint it compares against is an UNKEYED digest of caller-supplied data only — src/ops/list_recommended_actions.rs:817-828:
```
fn query_fingerprint(filters: &[CompiledFilter]) -> String {
    let mut parts: Vec<String> = filters.iter().map(CompiledFilter::canonical).collect();
    ...
    let digest = hex::encode(sha2::Sha256::digest(canonical.as_bytes()));
    digest[..TOKEN_FINGERPRINT_LEN].to_string()
}
```
and the offset is appended in the clear — src/ops/list_recommended_actions.rs:831-833:
```
fn mint_token(fingerprint: &str, offset: usize) -> String {
    format!("{fingerprint}{offset:0width$x}", width = TOKEN_OFFSET_LEN)
}
```
so a forged offset is served rather than refused — src/ops/list_recommended_actions.rs:1072-1081:
```
        // A token can outlive the records it was minted over ...
        let start = resume_at.min(matching.len());
        let end = start.saturating_add(page_size).min(matching.len());
```
The module doc also calls the token opaque, which the plain-hex offset is not — src/ops/list_recommended_actions.rs:75-76: "`nextToken` is opaque: a 128-bit fingerprint of the SELECTION the token was issued over (the filter) followed by the offset to resume at."

The shared helper this crate already links and does not use — services/common/src/page_tokens.rs:3-17:
```
//! The ONE way a service tells a continuation token it ISSUED from one a caller built.
//!
//! ... a read that only checks the token's SHAPE honours any value of that shape, and a
//! caller can name a position the service never offered: the first page of a report it was
//! paging past, a position far in the future, a position under another filter. What the
//! services' APIs document for such a value is a refusal (an invalid-token error), not a page.
//!
//! So a token carries an AUTHENTICATOR over its own cursor, computed under a secret the
//! issuing store draws from the system's randomness and never reveals ([`PageTokenKey`])
```
with `pub fn mint(&self, cursor: &str) -> Vec<u8>` (services/common/src/page_tokens.rs:67) and `pub fn cursor_of(&self, token: &[u8]) -> Option<String>` (services/common/src/page_tokens.rs:81), exported at services/common/src/lib.rs:951 `pub mod page_tokens;`; `service-common = { path = "../common" }` is already a dependency (Cargo.toml:40) and the same handler already calls `service_common::validation_message::requirement` and `service_common::json_wire_values::coercion_message`.

Test coverage, which is why the gap is green: tests/all/list_recommended_actions.rs:632 `a_next_token_this_service_did_not_mint_is_refused` covers only "not a token at all", "empty token", "too short" and a token minted for a DIFFERENT filter, and tests/all/list_recommended_actions.rs:2479-2487 covers "a well-formed token whose fingerprint names no selection" (`format!("{}{offset}", "0123456789abcdef".repeat(2))`). No case presents a REAL token for the SAME selection with its trailing offset digits rewritten — the one value the fingerprint comparison cannot refuse.

## Steps to Reproduce

1. Start the emulator and POST / with X-Amz-Target: AWSBillingAndCostManagementRecommendedActions.ListRecommendedActions and body {"maxResults": 1} — the boot inventory holds 8 records, so the response carries a 40-hex-character nextToken T whose last 8 characters are 00000001.
2. Take T and replace only its last 8 characters with 0000000f (an offset the service never minted, past the end of the selection): POST {"maxResults": 1, "nextToken": "<T[..32]>0000000f"}.
3. Observe HTTP 200 with recommendedActions: [] and no nextToken — a position this service never offered, served as a success, although src/ops/list_recommended_actions.rs:912-913 says parse_token answers a ValidationException "when it is not a token this service minted over this selection".
4. Repeat with the last 8 characters set to 00000005: observe HTTP 200 reporting the 6th record of the selection, again a position the service never minted.
5. Contrast with tests/all/list_recommended_actions.rs:2479-2487, where a token-shaped value whose FINGERPRINT half does not match is refused with reason fieldValidationFailed — proving the fingerprint is the only thing verified and the offset half is unauthenticated.
