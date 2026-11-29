Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: 5859e54109586f39b2d948fb204d2a16d9b110b7

# The offset-cursor resume rule is spelled out in five handlers, although its boundary-cursor twin lives once in state.rs

_Filed: 2026-11-29T13:50:05Z_
_Operation: DescribeRecommendationExportJobs | Class: maintainability_

> _Note: this issue was identified against the code base at commit `5859e54109586f39b2d948fb204d2a16d9b110b7`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

This crate deliberately states each paging rule ONCE in `src/state.rs` — `page_size` for how large a page is, `offset_page` for which items it carries and the token that follows it, `encode/decode_offset_page_token` for the token format. One half of that rule escaped the centralisation: the RESUME half of an offset-paged walk — "no token means offset 0; a token that does not decode, or whose fingerprint is not this selection's, names no page and is refused with INVALID_NEXT_TOKEN_MESSAGE; otherwise resume at cursor.offset" — is re-implemented verbatim in five handlers, because `decode_offset_page_token` hands the fingerprint comparison back to each caller.

The crate's own boundary-cursor twin proves the check can live in state.rs: `decode_resource_page_token(selection_fingerprint, token)` TAKES the fingerprint and performs the comparison itself, so the five boundary-paged readers call one function and spell no comparison of their own. The offset variant leaves the identical `.filter(|cursor| cursor.selection_fingerprint == selection_fingerprint)` plus the identical refusal branch in five places, where they can drift: one copy dropping the `.filter(...)` would silently let a token minted for another selection (or another Region, since the Region is part of several fingerprints) resume a walk of a different result set, and nothing in state.rs would be wrong.

The fix is a single helper beside `offset_page` — e.g. `resume_offset(next_token: Option<&str>, selection_fingerprint: &str) -> Result<usize, ()>` (or an `Option<usize>` the caller lifts into its own error channel, exactly as each handler already lifts `crate::state::INVALID_NEXT_TOKEN_MESSAGE`) — called by the five handlers. No response changes: the decode, the fingerprint test and the refusal sentence are already identical in all five copies, so every existing paging test keeps passing.

## Evidence

The rule is centralised for everything except the resume check — src/state.rs:11-16 (module doc):
```
//! from each other's view of the same record. The two rules EVERY paginated reader of this
//! service applies live here for the same reason: how large a page a request asks for
//! ([`page_size`]) and which items that page carries, with the token that resumes the walk
//! after it — stated once for a reader that walks its selection by offset ([`offset_page`])
```

The offset decoder hands the check back to each caller — src/state.rs:2293-2303:
```
/// The cursor a `nextToken` this service issued stands for, or `None` for a token it did
/// not issue. What a decoded cursor may resume is the caller's own check: it compares the
/// cursor's fingerprint against the one it would issue for this request.
pub fn decode_offset_page_token(token: &str) -> Option<PageCursor> {
```

...while the BOUNDARY decoder of the same crate does the comparison itself — src/state.rs:1374-1384:
```
/// The resource ARN a `nextToken` names FOR THIS WALK, or `None` for a token this walk
/// cannot resume: ... only an equal fingerprint
/// names a boundary of this result set.
pub fn decode_resource_page_token(selection_fingerprint: &str, token: &str) -> Option<String> {
    let bytes = ::hex::decode(token).ok()?;
    let decoded = ::serde_json::from_slice::<::serde_json::Value>(&bytes).ok()?;
    if decoded.get("selection")?.as_str()? != selection_fingerprint {
        return None;
    }
```

Copy 1 — src/ops/describe_recommendation_export_jobs.rs:227-239:
```
        let offset = match input.next_token.as_deref() {
            None => 0,
            Some(token) => {
                let cursor = crate::state::decode_offset_page_token(token)
                    .filter(|cursor| cursor.selection_fingerprint == selection_fingerprint);
                let Some(cursor) = cursor else {
                    return Err(invalid_parameter(
                        crate::state::INVALID_NEXT_TOKEN_MESSAGE.to_string(),
                    ));
                };
                cursor.offset
            }
        };
```

Copy 2 — src/ops/get_license_recommendations.rs:257-269 (character-for-character the same block, same helper name `invalid_parameter`):
```
        let offset = match input.next_token.as_deref() {
            None => 0,
            Some(token) => {
                let cursor = crate::state::decode_offset_page_token(token)
                    .filter(|cursor| cursor.selection_fingerprint == selection_fingerprint);
                let Some(cursor) = cursor else {
                    return Err(invalid_parameter(
                        crate::state::INVALID_NEXT_TOKEN_MESSAGE.to_string(),
                    ));
                };
                cursor.offset
            }
        };
```

Copy 3 — src/ops/get_rds_database_recommendations.rs:298-310 (same block). Copy 4 — src/ops/get_idle_recommendations.rs:289-302 (same block, the `.filter(|cursor| { ... })` written across two lines). Copy 5 — src/ops/get_enrollment_statuses_for_organization.rs:203-215 (same block, refusal lifted through its own `invalid_parameter`).

Test coverage that must stay unchanged — tests/all/shared_paging_rules.rs, which drives every paginated reader over the wire from one table (tests/all/shared_paging_rules.rs:3 "The two paging rules EVERY paginated reader of this service shares, driven over the wire."):
- `the_page_size_rule_is_the_same_for_every_paginated_reader` (line 205)
- `a_paged_walk_reports_the_unpaged_sequence_exactly_once` (line 300)
- `a_next_token_resumes_only_the_walk_that_minted_it` (line 358)
- `an_unresumable_next_token_is_refused_with_one_wording_by_every_reader` (line 513)
- `a_foreign_readers_token_is_refused_with_the_same_one_wording` (line 532)
- `a_next_token_does_not_resume_a_different_selection` (line 600)
- `two_spellings_of_one_selection_resume_each_others_walk` (line 832)
- `a_next_token_resumes_only_the_regional_endpoint_that_minted_it` (line 952)

## Steps to Reproduce

1. grep -n 'decode_offset_page_token' services/service-com-amazonaws-computeoptimizer-computeoptimizerservice/src/ops/ -r — five handlers each decode the cursor and re-spell the fingerprint comparison and the refusal: describe_recommendation_export_jobs.rs:230, get_enrollment_statuses_for_organization.rs:206, get_idle_recommendations.rs:292, get_license_recommendations.rs:260, get_rds_database_recommendations.rs:301
2. grep -n 'decode_resource_page_token' on the same tree — the boundary-paged readers pass the fingerprint into state.rs and spell no comparison, which is the same rule stated once (src/state.rs:1379-1384)
3. Read src/state.rs:2293-2303: `decode_offset_page_token` explicitly leaves the fingerprint test to "the caller's own check", which is why the five copies exist
4. Hoist the test into state.rs beside `offset_page` (e.g. `resume_offset(next_token, &selection_fingerprint)`), call it from the five handlers, and re-run `cargo test -p service-com-amazonaws-computeoptimizer-computeoptimizerservice` — every paging test in tests/all/shared_paging_rules.rs must still pass unchanged
