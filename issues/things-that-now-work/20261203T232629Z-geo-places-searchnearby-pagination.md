Issue-Severity: LOW
Issue-Gap-Class: pagination
Issue-Commit: a76f90fa3c7a8bf3e955bd676edfcaf9886055ea

# An upper/mixed-case hex NextToken that encode_page_token can never mint is honoured as a cursor

_Filed: 2026-12-03T23:26:29Z_
_Operation: SearchNearby | Class: pagination_

> _Note: this issue was identified against the code base at commit `a76f90fa3c7a8bf3e955bd676edfcaf9886055ea`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`decode_page_token` states the rule it enforces: it refuses a `NextToken` "this operation and query did not issue". It decodes the token with `hex::decode`, which accepts upper-case and mixed-case hex digits, while the only minter — `encode_page_token` via `hex::encode` — emits lower-case hex exclusively. So a caller that upper-cases the hex digits of a token it received (or invents a mixed-case spelling of one) hands over a string this service never issued, and it decodes to the same `operation / fingerprint / offset` triple and resumes the page. The handler's own refusal path for a cursor it did not mint (`'NextToken' must be a valid token.`) is therefore unreachable for this whole family of never-issued spellings, and the opaque, self-describing cursor the state module documents is in practice a token class with many spellings per page. The same helper serves SearchText, and the sibling `decode_query_id` (SearchText's `QueryId`) decodes with the same case-insensitive `hex::decode`.

## Evidence

The rule the decoder states, and the case-insensitive decode under it — services/service-com-amazonaws-geoplaces-placesservice/src/state.rs:3086-3108:
```
/// Encode an opaque `NextToken` for an operation, a query and the offset the next
/// page starts at.
pub fn encode_page_token(operation: &str, fingerprint: &str, offset: usize) -> String {
    hex::encode(format!(
        "{operation}{TOKEN_SEPARATOR}{fingerprint}{TOKEN_SEPARATOR}{offset}"
    ))
}

/// Decode a `NextToken` back to the offset it resumes at, refusing one this
/// operation and query did not issue.
pub fn decode_page_token(token: &str, operation: &str, fingerprint: &str) -> Option<usize> {
    let decoded = String::from_utf8(hex::decode(token).ok()?).ok()?;
```
`hex::encode` mints lower-case hex only, while `hex::decode`'s own contract is that "both upper and lower case characters are valid in the input string and can even be mixed" — so `hex::decode` admits spellings `encode_page_token` cannot produce.

The state module states the same rule for the cursor — state.rs:24-27:
```
//! `@readonly`, so even their pagination carries no server-side cursor: a `NextToken`
//! is a self-describing, opaque string (see [`encode_page_token`]) rather than an
//! entry written into state by a read, and so is the `QueryId` a Suggest query-term
//! suggestion hands out (see [`encode_query_id`]).
```

The refusal that is bypassed — src/ops/search_nearby.rs:311-328:
```
        let offset = match input.next_token.as_deref() {
            None => 0,
            Some(token) => {
                match crate::state::decode_page_token(token, Self::NAME, &fingerprint) {
                    Some(offset) => offset,
                    None => {
                        return Err(SearchNearbyErrorModeled::ValidationException(
                            crate::state::validation_exception(
                                crate::state::REASON_CANNOT_PARSE,
                                "NextToken",
                                crate::state::must_be_valid_token("NextToken"),
```
with state.rs:2520-2523:
```
/// A cursor this service cannot resume from.
pub fn must_be_valid_token(member: &str) -> String {
    member_rule(member, "must be a valid token.")
}
```

Test coverage: the only cursor refusals pinned are wholly non-hex garbage — `tests/all/catalog_coverage_and_position_resolution.rs:1102-1117` (`"NextToken": "not-a-real-next-token"` → `"'NextToken' must be a valid token."`) and `tests/all/places_catalog.rs:1380-1392` (`"NextToken": "not-a-token"`), while `tests/all/places_catalog.rs:884-921 a_next_token_only_resumes_its_own_query` pins only the cross-query replay. A repo-wide grep for `to_uppercase` in this crate's tests matches only food-type filter spellings (tests/all/food_type_filters.rs:204-205) and a title check (tests/all/place_handles_and_extents.rs:811-817), so no test and no comment justifies accepting a token spelling the service never minted.

## Steps to Reproduce

1. POST /v2/search-nearby with {"QueryPosition": [-122.3493, 47.6205], "QueryRadius": 20000, "MaxResults": 1} and copy the NextToken from the 200 response (it is lower-case hex, as hex::encode mints it).
2. Upper-case every hex digit of that token (e.g. `a1b2…` -> `A1B2…`), a string encode_page_token can never produce.
3. POST /v2/search-nearby again with the same QueryPosition/QueryRadius/MaxResults and "NextToken": "<the upper-cased token>".
4. The call answers 200 and resumes at the same offset, although decode_page_token's doc says it refuses a token "this operation and query did not issue"; compare with step 1's token replayed against a different query, which IS refused with "'NextToken' must be a valid token."
5. Repeat against /v2/search-text, which calls the same crate::state::decode_page_token.
