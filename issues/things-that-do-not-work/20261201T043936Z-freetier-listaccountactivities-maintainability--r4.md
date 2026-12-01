Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: 4bc243931cdcaae4bce9ec41481053793c1edefe

# The pagination token's wire form is restated by hand in the suites, and the copy in activity_plane_refusals.rs is pinned to nothing

_Filed: 2026-12-01T04:39:36Z_
_Operation: ListAccountActivities | Class: maintainability_

> _Note: this issue was identified against the code base at commit `4bc243931cdcaae4bce9ec41481053793c1edefe`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

This crate single-homes the pagination token's wire form in `crate::state`: `PAGE_TOKEN_VERSION` is the version marker and the public `encode_page_token(kind, offset)` is documented as the only issuer (`cut_page` calls it, and `decode_page_token` re-encodes to decide whether a token even HAS that form). The suites that pin the token rule do not go through it: the same computation — `hex::encode(format!("ftv1:{kind}:{offset}"))` — is written out twice more, byte-identically, as a private `fn token` in `tests/all/unissued_page_token_offset.rs` and in `tests/all/activity_plane_refusals.rs`, plus as inline `ftv1:...` literals in `tests/all/free_tier.rs`.

One of the two copies guards itself: `unissued_page_token_offset.rs` carries `the_probe_tokens_are_in_the_encoding_the_service_issues`, which asserts the hand-built token for offset 1 equals the token a real one-row page issued, so a change to the issuer's form fails there loudly. The copy in `activity_plane_refusals.rs` has no such pin, and every row it builds asserts a REFUSAL (`"a token of the other listing"`, `"an offset no page stops at"`, `"an offset past the end"`). If the issuer's form ever changed — the version marker, the separator, the kind spelling — those hand-built tokens would stop being well-formed tokens of this service and would still be refused, by the FORM half of `decode_page_token` rather than by the condition each row names, so the test would keep passing while covering nothing it claims. The same holds for the `ftv1:` literals in `free_tier.rs:635-636` and `:1321-1322`.

The fix is confined to the suites and changes no response: the canonical rows build their probe through the already-public `crate::state::encode_page_token`, and the rows that need a deliberately non-canonical decimal tail (a leading zero, a `+`, surrounding space, a non-numeric offset) build on ONE shared helper in the common test module (`tests/all/free_tier.rs`) derived from the issuer, so the form is stated once and every suite that spells a token reads it from there. Every existing assertion and every existing message stays exactly as it is.

## Evidence

The one statement of the form, in the crate's own state module — `services/service-com-amazonaws-freetier-awsfreetierservice/src/state.rs:529-540`:
```
/// Version marker inside every pagination token this service issues, so a token
/// from an older encoding is refused rather than misread.
const PAGE_TOKEN_VERSION: &str = "ftv1";
...
pub fn encode_page_token(kind: &str, offset: usize) -> String {
    ::hex::encode(format!("{PAGE_TOKEN_VERSION}:{kind}:{offset}"))
}
```
and the decoder that makes "being the very bytes the issuer renders" the acceptance test — `src/state.rs:556-562`:
```
fn decode_page_token(kind: &str, token: &str) -> Option<usize> {
    let decoded = ::hex::decode(token).ok()?;
    ...
    (encode_page_token(kind, offset) == token).then_some(offset)
}
```

Copy 1, pinned — `tests/all/unissued_page_token_offset.rs:43-48`:
```
/// A token of `kind` carrying `offset`, in the encoding the service itself
/// issues (pinned against a real issued token by
/// [`the_probe_tokens_are_in_the_encoding_the_service_issues`]).
fn token(kind: &str, offset: &str) -> String {
    ::hex::encode(format!("ftv1:{kind}:{offset}"))
}
```
its pin — `tests/all/unissued_page_token_offset.rs:83-96`:
```
async fn the_probe_tokens_are_in_the_encoding_the_service_issues() {
    ...
        let page = ok(&router, operation, &json!({"maxResults": 1})).await;
        let issued = text(&page, "nextToken");
        assert_eq!(issued, token(kind, "1"), ...);
```

Copy 2, byte-identical and pinned to nothing — `tests/all/activity_plane_refusals.rs:465-468`:
```
    /// A token of `kind` carrying `offset`, in the encoding the service issues.
    fn token(kind: &str, offset: &str) -> String {
        ::hex::encode(format!("ftv1:{kind}:{offset}"))
    }
```
and the rows that depend on that form being the issuer's, all of which expect a refusal — `tests/all/activity_plane_refusals.rs:492-498`:
```
        for (case, probe) in [
            ("not a token at all", "not-a-real-pagination-token".to_string()),
            ("hex of something else", ::hex::encode("ftv0:activities:1")),
            ("a token of the other listing", token(other, "1")),
            ("an offset no page stops at", token(kind, "0")),
            ("an offset past the end", token(kind, "999")),
        ] {
```

Further hand-spelled copies of the same form — `tests/all/free_tier.rs:632-637`:
```
    for token in [
        "not-a-token".to_string(),
        ::hex::encode("garbage"),
        ::hex::encode("ftv1:activities:not-a-number"),
        ::hex::encode("ftv1:freeTierUsages:1"),
        foreign,
```
and `tests/all/free_tier.rs:1319-1323`:
```
    for token in [
        "not-a-token".to_string(),
        ::hex::encode("ftv1:freeTierUsages:"),
        ::hex::encode("ftv1:activities:1"),
        foreign,
```

The handler side that reaches the single-homed rule, so the form has exactly one producer in `src/` — `src/ops/list_account_activities.rs:212-234`:
```
        let offset = match crate::state::page_offset(
            PAGE_KIND,
            input.next_token.as_deref(),
            catalog.len(),
        ) {
...
        let (page, next_token) = crate::state::cut_page(PAGE_KIND, &selected, page_size);
```

Tests that cover this span today and must keep passing unchanged: `unissued_page_token_offset.rs::the_probe_tokens_are_in_the_encoding_the_service_issues`, `activity_plane_refusals.rs::each_listing_states_its_own_unissued_token_sentence`, `shared_rules.rs::both_paginated_operations_page_by_one_rule`, `free_tier.rs::an_unissued_usage_token_is_refused`, and the `stored_position_selection.rs` suite.

In-crate precedent for this exact shape, already fixed: `issues/.../20261028T115023Z-freetier-getaccountactivity-maintainability.md` — "The LanguageCode primary-subtag computation is written twice in this crate — once in state.rs and once, byte-identically, in the suite that pins it".

## Steps to Reproduce

1. Read src/state.rs:529-540: the token form lives in one place — the private PAGE_TOKEN_VERSION plus the public encode_page_token(kind, offset) — and src/state.rs:561 makes 'the very bytes the issuer renders' the acceptance test.
2. Read tests/all/unissued_page_token_offset.rs:46-47 and tests/all/activity_plane_refusals.rs:466-467: two byte-identical hand-rolled copies of that computation, neither calling encode_page_token.
3. Observe that only the first copy is pinned to the issuer (tests/all/unissued_page_token_offset.rs:83-96 compares the hand-built token for offset 1 against a token a real one-row page issued); grep activity_plane_refusals.rs for a comparable assertion — there is none.
4. Observe that all five rows at tests/all/activity_plane_refusals.rs:492-498 assert a refusal, so a change to PAGE_TOKEN_VERSION (or to the separator or the kind spelling) leaves every row still refused — for the 'not a token of this encoding' reason instead of the 'other listing' / 'offset no page stops at' / 'offset past the end' reason each row names — and the test still passes with its coverage hollowed out. The same holds for the inline ftv1: literals at tests/all/free_tier.rs:635-636 and :1321-1322.
5. Confirm the fix needs no behavioural change: encode_page_token is already pub (src/state.rs:538), so the canonical rows can build their probe through it, and the deliberately non-canonical spellings can be built from one shared helper in tests/all/free_tier.rs; responses and every existing assertion stay identical.
