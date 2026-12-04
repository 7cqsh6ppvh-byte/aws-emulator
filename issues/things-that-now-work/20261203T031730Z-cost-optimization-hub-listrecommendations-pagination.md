Issue-Severity: LOW
Issue-Gap-Class: pagination
Issue-Commit: 3706dfa32fed18cfb53e82d86f050d57281095df

# decode_page_token honours mixed-case hex nextTokens that encode_page_token can never mint

_Filed: 2026-12-03T03:17:30Z_
_Operation: ListRecommendations | Class: pagination_

> _Note: this issue was identified against the code base at commit `3706dfa32fed18cfb53e82d86f050d57281095df`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

Every paginated read of this service (ListRecommendations, ListRecommendationSummaries, ListEnrollmentStatuses, ListEfficiencyMetrics) judges a `nextToken` through the one shared rule `crate::service::page` -> `crate::state::paginate` -> `decode_page_token`. The crate states that rule in three places: a token this service did not issue for the list being read names no row to resume at and is refused with HTTP 400 `ValidationException`, rather than served as a page.

`decode_page_token` does not hold to that for the SPELLING of a token. The only mint is `encode_page_token`, which calls `::hex::encode(...)` and therefore emits LOWER-CASE hex digits only; the gate validates with `::hex::decode(...)`, which accepts upper-case and mixed-case hex digits as well. An upper-cased spelling of an issued token — a string `encode_page_token` can never produce — therefore decodes to the very same `cohv1:<kind>:<offset>` text, passes the prefix check and the offset check, and is honoured as a resume point with HTTP 200, instead of being refused as the unissued token it is.

The page the caller gets back is the same rows the lower-case token would have resumed at (the decoded bytes are identical), so no figure changes. The defect is that the one gate the crate promises for its opaque cursor — "not in the encoding `encode_page_token` writes for this `kind`" — is open for a whole family of spellings the service never hands out, and the test table that pins the rule enumerates every other way a token can fail but no case variant, so nothing in the crate covers it.

## Evidence

The mint is lower-case-only hex:

```
services/service-com-amazonaws-costoptimizationhub-costoptimizationhubservice/src/state.rs:990-999
/// Encode the offset a page ends at into an opaque `nextToken`.
...
pub fn encode_page_token(kind: &str, offset: usize) -> String {
    ::hex::encode(format!("{PAGE_TOKEN_VERSION}:{kind}:{offset}"))
}
```

The decoder states the gate it enforces, then decodes case-insensitively:

```
services/service-com-amazonaws-costoptimizationhub-costoptimizationhubservice/src/state.rs:1011-1022
/// The offset a `nextToken` carries, or `None` when the token is not in the
/// encoding [`encode_page_token`] writes for this `kind`.
...
fn decode_page_token(kind: &str, token: &str) -> Option<usize> {
    let decoded = ::hex::decode(token).ok()?;
    let text = String::from_utf8(decoded).ok()?;
    let offset = text.strip_prefix(&format!("{PAGE_TOKEN_VERSION}:{kind}:"))?;
    offset.parse::<usize>().ok()
}
```

The shared rule the handlers rely on restates it:

```
services/service-com-amazonaws-costoptimizationhub-costoptimizationhubservice/src/service.rs:519-525
/// The page a paginated read of `kind` answers out of `all`, for every paginated
/// operation of this service: no token asks for the first page, a token this
/// service issued for that list resumes where that list's previous page stopped
/// ([`crate::state::paginate`]), and anything else is refused, because a token
/// this list did not issue — one the service cannot read, or one carrying an
/// offset no page of the list ever ended at — names no row to resume at, and
/// answering it with a page would serve an invalid request as a listing.
```

The handler that reaches it (`ListRecommendations`), `services/.../src/ops/list_recommendations.rs:238-252`:

```
        let page = crate::service::page(
            Self::NAME,
            PAGE_KIND,
            &crate::state::ListScope::new()
...
        .map_err(ListRecommendationsErrorModeled::ValidationException)?;
```

Test coverage: `tests/all/page_token_rule.rs:7-11` states the rule — "a token that read's own list did not issue names no row to resume at, so it is refused with HTTP 400 `ValidationException` attributed to `nextToken`, rather than silently served the first page again" — and the form table at `tests/all/page_token_rule.rs:126-151` covers only "a value that is not the encoding this service's tokens are carried in, a well-formed encoding of a body this service never writes, a token this service issues for a list of another kind, the empty value, and one of the read's OWN tokens with a byte appended". No row sends a case variant of an issued token, so this spelling is unpinned.

## Steps to Reproduce

1. Enroll the caller (UpdateEnrollmentStatus status=Active) and wait for the analysis delay so the catalog is readable.
2. Call ListRecommendations with {"includeAllRecommendations": true, "maxResults": 1} and read the returned `nextToken` (lower-case hex, e.g. `636f6876313a...`).
3. Upper-case every hex letter of that token (e.g. `636F6876313A...`) — a string `encode_page_token` can never produce, since `hex::encode` emits lower case only — and send it back as `nextToken` on the same request.
4. Observe HTTP 200 with the second page: the token is honoured as a resume point, instead of the 400 `ValidationException` "Invalid nextToken specified. The token was not issued by ListRecommendations." that `decode_page_token`'s own doc and `crate::service::page`'s doc say a token not in the encoding `encode_page_token` writes gets.
