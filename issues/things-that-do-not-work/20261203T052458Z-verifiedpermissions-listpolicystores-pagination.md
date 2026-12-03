Issue-Severity: LOW
Issue-Gap-Class: pagination
Issue-Commit: b65ee2b588659e6447ff540db186ed241cd2b4c1

# decode_page_token honours mixed-case hex nextTokens that encode_page_token can never mint

_Filed: 2026-12-03T05:24:58Z_
_Operation: ListPolicyStores | Class: pagination_

> _Note: this issue was identified against the code base at commit `b65ee2b588659e6447ff540db186ed241cd2b4c1`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

All four `@paginated` list operations of this service (`ListPolicyStores`, `ListPolicies`, `ListIdentitySources`, `ListPolicyTemplates`, `ListPolicyStoreAliases`) judge a caller's `nextToken` through one shared gate: `crate::ops::PageCursor::read` -> `crate::state::decode_page_token`. The crate states that gate's contract twice and in absolute terms: a value `encode_page_token` did not produce for THAT listing is a bad request, refused with HTTP 400 `ValidationException` naming `/nextToken`, and the decoder is claimed TOTAL over its input ("every caller-supplied string either resumes the walk it was minted for or is refused").

The implementation does not hold to that for the SPELLING of a cursor. The only mint is `encode_page_token`, which calls `hex::encode`, so every token this service ever hands out is lower-case hex. The gate validates with `hex::decode`, which accepts upper-case and mixed-case hex digits as well. An upper-cased spelling of an issued token — a string `encode_page_token` can never produce, and one that still satisfies `NextToken`'s modelled `^[A-Za-z0-9-_=+/\.]*$` so the boundary validator passes it through — decodes to byte-identical text, so the `scope` comparison succeeds and the token is honoured as a resume point with HTTP 200 instead of being refused as the unissued cursor it is.

No figure in the response changes (the decoded key is the same), so this is not a wrong page: the defect is that the one gate the crate promises for its opaque cursor is open to a whole family of spellings the service never issues, and the suite that pins the rule enumerates every other way a cursor can be wrong but no case variant, so nothing in the crate covers it.

## Evidence

The mint is lower-case-only hex — `services/service-com-amazonaws-verifiedpermissions-verifiedpermissions/src/state.rs:1680-1685`:

```
/// Encode a pagination cursor for the listing `scope` ([`page_scope`]): the
/// listing and the key the next page starts at, hex-encoded so the token is
/// opaque to the caller and matches `NextToken`'s `^[A-Za-z0-9-_=+/\.]*$`.
pub fn encode_page_token(scope: &str, next_key: &str) -> String {
    hex::encode(format!("{scope}{PAGE_TOKEN_SEPARATOR}{next_key}").as_bytes())
}
```

The decoder states the gate and the totality claim, then decodes case-insensitively — `src/state.rs:1687-1699`:

```
/// The key a cursor minted for the listing `scope` resumes at. `None` when
/// `token` is not one [`encode_page_token`] produced for THAT listing — a token
/// that is not hex, whose bytes are not text, that carries no listing at all, or
/// that carries another one — which the caller refuses as invalid.
///
/// Total over its input: every caller-supplied string either resumes the walk it
/// was minted for or is refused, so one can never silently narrow a page.
pub fn decode_page_token(scope: &str, token: &str) -> Option<String> {
    let bytes = hex::decode(token).ok()?;
    let decoded = String::from_utf8(bytes).ok()?;
    let (token_scope, next_key) = decoded.split_once(PAGE_TOKEN_SEPARATOR)?;
    (token_scope == scope).then(|| next_key.to_string())
}
```

`hex::encode` emits only `0-9a-f`; `hex::decode` accepts `A-F` as well, so `decode_page_token(scope, &minted.to_uppercase())` returns the same `Some(next_key)` for a string the sole mint above can never have written.

The shared rule the handlers rely on restates the same contract — `src/ops/mod.rs:236-252`:

```
    /// A cursor this service did not mint FOR THAT LISTING is a bad request, not
    /// an empty page: answering an empty (or silently truncated) page would hide
    /// the client's mistake, whether the token was never minted here at all or
    /// was minted by another operation or for another policy store.
    pub fn read(scope: String, next_token: Option<&str>) -> Result<Self, InvalidInput> {
        let resume_from = match next_token {
            None => None,
            Some(token) => Some(crate::state::decode_page_token(&scope, token).ok_or_else(
                || {
                    InvalidInput::new(
                        paths::NEXT_TOKEN,
                        "it is not a cursor this service issued",
                    )
                },
            )?),
        };
```

The handler that reaches it — `src/ops/list_policy_stores.rs:149-157`:

```
        let cursor = crate::ops::PageCursor::read(
            crate::state::page_scope(Self::NAME, None),
            input.next_token.as_deref(),
        )
        .map_err(|invalid| {
            ListPolicyStoresErrorModeled::ValidationException(crate::ops::validation_exception([
                invalid,
            ]))
        })?;
```

Test coverage: the suite states the rule — `tests/all/list_pagination_rule.rs:404-406`: "Every list operation refuses a `nextToken` it did not mint the same way: HTTP 400 `ValidationException`, whose `fieldList` names `/nextToken` — not an empty page, which would hide the client's mistake." — and its form table at `tests/all/list_pagination_rule.rs:412-432` covers only:

```
    let forged: Vec<(String, String)> = vec![
        ("not a cursor".to_string(), "notacursor".to_string()),
        ("odd-length hex".to_string(), "953".to_string()),
        ("hex that is not text".to_string(), "ff".to_string()),
        ("hex of text past every minted id".to_string(), hex::encode("zz")),
        (
            "hex of a published id shape".to_string(),
            hex::encode("SPEXAMPLEabcdefg111111"),
        ),
        (
            "hex of an alias name".to_string(),
            hex::encode(format!("{ALIAS_PREFIX}paged-alias-000")),
        ),
    ];
```

No row sends a case variant of a cursor the service itself issued, so this spelling is unpinned. (`tests/all/list_pagination_rule.rs:256-262` only asserts the minted token matches the modelled pattern, which upper-case hex also satisfies.)

## Steps to Reproduce

1. Call CreatePolicyStore with {"validationSettings": {"mode": "OFF"}} twelve times, so ListPolicyStores holds more than its default page of 10.
2. Call ListPolicyStores with {"maxResults": 1} and read the returned nextToken — lower-case hex, because encode_page_token (src/state.rs:1684) calls hex::encode.
3. Upper-case every hex letter of that token (e.g. `4c697374...` -> `4C697374...`). It still matches NextToken's modelled ^[A-Za-z0-9-_=+/\.]*$, so the boundary validator admits it, and it is a string encode_page_token can never produce.
4. Send it back: ListPolicyStores with {"maxResults": 1, "nextToken": "<upper-cased token>"}. Observe HTTP 200 with the next page, instead of the 400 ValidationException naming /nextToken with "it is not a cursor this service issued" that decode_page_token's own doc ("`None` when `token` is not one encode_page_token produced for THAT listing" / "Total over its input") and crate::ops::PageCursor::read's doc say an unissued cursor gets.
5. Repeat with ListPolicies, ListIdentitySources, ListPolicyTemplates and ListPolicyStoreAliases to see the same acceptance, since all five go through the one gate.
