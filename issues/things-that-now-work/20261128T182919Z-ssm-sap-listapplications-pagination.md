Issue-Severity: LOW
Issue-Gap-Class: pagination
Issue-Commit: 983c7e0912f56c2e240b0522015edabe107fadca

# decode_page_token accepts NextToken hex spellings encode_page_token never mints (uppercase/mixed-case hex), so a token this listing did not hand out is resumed from instead of refused

_Filed: 2026-11-28T18:29:19Z_
_Operation: ListApplications | Class: pagination_

> _Note: this issue was identified against the code base at commit `983c7e0912f56c2e240b0522015edabe107fadca`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

Every paginated listing of this service takes its page through `crate::state::page`, which decodes a supplied `NextToken` with `decode_page_token` and mints one with `encode_page_token`. `encode_page_token` renders the token body with `::hex::encode`, which emits lowercase hex digits only — so no token this service ever hands out carries an uppercase hex digit. `decode_page_token` parses it with `::hex::decode`, which accepts `A`-`F` as readily as `a`-`f`.

So re-spell any real `NextToken` in upper case (or mixed case): it decodes to the same bytes, `strip_prefix` finds the listing's own `token_prefix`, and the page is served — although `encode_page_token`'s own doc says the shape exists so that "a value this listing over this scope did not issue is refused rather than resumed from", and `decode_page_token`'s doc says it answers "`None` for anything this listing, over this scope, did not issue". The refusal `page_validation_exception` is the single construction site for ("NextToken {token} is not a valid pagination token") never fires for that spelling.

The defect is in the one shared pager, so it reaches every paginated operation of this crate — ListApplications, ListComponents, ListDatabases, ListOperations, ListOperationEvents, ListConfigurationCheckOperations, ListConfigurationCheckDefinitions, ListSubCheckResults, ListSubCheckRuleResults. It is filed against ListApplications as the first listing on the checklist whose pagination has no issue.

## Evidence

THE MINTER (lowercase only) — services/service-com-amazonaws-ssmsap-ssmsap/src/state.rs:4455-4464:
```
/// Encode a listing key as the opaque `NextToken` that listing hands out.
///
/// The key is prefixed with the listing's own version marker and the scope the listing
/// was taken over before hex-encoding, so the token is opaque to a client (it is not the
/// resource id it was built from) AND a value this listing over this scope did not issue
/// is refused rather than resumed from. It stays a pure function of the key and the
/// scope, so the token is stable and carries no server-side cursor state.
fn encode_page_token(key: &str, listing: Listing<'_>) -> String {
    ::hex::encode(format!("{}{key}", listing.token_prefix()))
}
```

THE READER THAT WIDENS IT — state.rs:4466-4473:
```
/// The inverse of [`encode_page_token`]; `None` for anything this listing, over this
/// scope, did not issue.
fn decode_page_token(token: &str, listing: Listing<'_>) -> Option<String> {
    let decoded = String::from_utf8(::hex::decode(token).ok()?).ok()?;
    decoded
        .strip_prefix(&listing.token_prefix())
        .map(str::to_string)
}
```
`::hex::decode` accepts `0-9`, `a-f` AND `A-F`, so the lowercase-only spelling the minter implies is never checked, and the doc's "`None` for anything ... did not issue" is false for an upper-cased re-spelling.

THE REFUSAL THAT SHOULD APPLY — state.rs:4445-4453:
```
/// Render a paging refusal as this service's modelled `ValidationException`, naming
/// the member that was wrong so the caller can fix the request from the text alone.
pub fn page_validation_exception(error: &PageError) -> ValidationException {
    match error {
        PageError::InvalidToken(token) => {
            validation(format!("NextToken {token} is not a valid pagination token"))
        }
    }
}
```
and the rule it enforces, state.rs:4229-4236:
```
/// Which listing, taken over which scope, a continuation token belongs to.
///
/// A token is opaque to a client, but it still names a position in ONE listing taken over
/// ONE scope ... A token handed out by another listing, whose keys mean
/// something else, or by the same listing over another scope, where the same key names a
/// position among other items, must therefore be refused rather than resumed from
```

THE CALLER — src/ops/list_applications.rs:184-194:
```
        let page = crate::state::page(
            matching,
            input.max_results,
            input.next_token.as_deref(),
            crate::state::Listing::Applications { region: &region },
        )
        .map_err(|error| {
            ListApplicationsErrorModeled::ValidationException(
                crate::state::page_validation_exception(&error),
            )
        })?;
```
and the decode site, state.rs:4422-4428:
```
    let start = match next_token {
        None => None,
        Some(token) => Some(
            decode_page_token(token, listing)
                .ok_or_else(|| PageError::InvalidToken(token.to_string()))?,
        ),
    };
```

TEST COVERAGE: tests/all/sub_check_results.rs:740-757 enumerates the forged-token families the refusal is asserted over — "Tokens the `NextToken` pattern (`^.{16,2048}$`) admits but this service never handed out: plain text, hex that decodes to something else, and a resource id" — and tests/all/page_token_scope.rs:574-589 asserts the 400 + "NextToken {token} is not a valid pagination token" for a real token presented at another scope. `grep -rn 'to_uppercase' services/service-com-amazonaws-ssmsap-ssmsap/tests` matches only catalogue_refusal_wording.rs:80, filter_validation.rs:137, database_name_case.rs:129/150-153 and region_scoping.rs:74 — no test re-cases a page token, so nothing pins the current acceptance.

## Steps to Reproduce

1. Register two applications in us-east-1 (e.g. ApplicationId "app-a" and "app-b") so ListApplications has a second page to leave over.
2. POST /list-applications with {"MaxResults":1} -> 200 with one ApplicationSummary and a NextToken (lowercase hex of "ssmsap:applications:v1:9:us-east-1app-b").
3. Upper-case every hex digit of that NextToken (token.to_uppercase()).
4. POST /list-applications with {"MaxResults":1,"NextToken":"<the upper-cased token>"}. Expected: 400 ValidationException "NextToken <token> is not a valid pagination token" — encode_page_token mints only lowercase hex, so this is not a token this listing issued, and decode_page_token's doc says it answers None for anything the listing did not issue. Actual: 200, the second page is served.
5. Repeat against any other listing of the crate (e.g. /list-databases, /list-operations, /list-configuration-check-definitions, /list-sub-check-results): the same shared pager accepts the same re-spelled token.
