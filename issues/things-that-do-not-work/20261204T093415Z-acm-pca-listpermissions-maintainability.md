Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: 94eda5052338412a406f6da75acf1fc85c080cbb

# The MaxResults page-size rule is written out three times, once per list handler, instead of in one helper beside the one the fourth listing already uses

_Filed: 2026-12-04T09:34:14Z_
_Operation: ListPermissions | Class: maintainability_

> _Note: this issue was identified against the code base at commit `94eda5052338412a406f6da75acf1fc85c080cbb`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The same page-size computation — "take the caller's MaxResults, fall back to the per-listing ceiling when it is absent, and clamp the result into 1..=ceiling" — is written out verbatim in three handlers, each carrying its own private copy of the ceiling constant with the same value and nearly the same doc comment. A fourth listing (ListCertificateAuthorities) already reads its page size out of a single shared helper in the state module, so the crate holds both a helper for this rule and three hand-written copies of it; the copies can drift from one another (for instance if one of them stops clamping, or changes its fallback) without anything failing to compile. Folding the three copies into one shared helper that returns exactly the same numbers leaves every response byte-identical and every existing test passing.

## Evidence

Copy 1 — services/service-com-amazonaws-acmpca-acmprivateca/src/ops/list_permissions.rs:240-245 and its constant at :272:
```
        let limit = input
            .max_results
            .and_then(|max| usize::try_from(max).ok())
            .unwrap_or(MAX_PAGE_SIZE)
            .clamp(1, MAX_PAGE_SIZE);
        let emitted = page.len().min(limit);
```
```
const MAX_PAGE_SIZE: usize = 1000;
```
Copy 2 — src/ops/list_certificate_authority_replicas.rs:229-234 and :258 (identical expression, identical constant).
Copy 3 — src/ops/list_certificate_authority_associations.rs:218-223 and :256 (identical expression, identical constant).

The helper the crate already has for this rule, src/state.rs:533-542:
```
/// How many items the page of a listing asked for by `max_results` holds: what the
/// caller asked for, never more than the ceiling the operation publishes, and the
/// ceiling when the caller asked for nothing.
pub fn page_size(max_results: Option<i32>) -> usize {
    let requested = max_results.unwrap_or(MAX_LIST_PAGE_SIZE);
    requested.clamp(1, MAX_LIST_PAGE_SIZE) as usize
}
```
used by src/ops/list_certificate_authorities.rs:234 (`let page_size = crate::state::page_size(input.max_results);`).

Test coverage that must stay green and unchanged: tests/all/permissions.rs:400-416 (ListPermissions paging across both MaxResults bounds), tests/all/private_ca_lifecycle.rs:3056 and :3643 (the association and replica listings paged with MaxResults), tests/all/certificate_authority_listing.rs:133-176 (the shared-helper listing).

## Steps to Reproduce

1. Open src/ops/list_permissions.rs:240-245, src/ops/list_certificate_authority_replicas.rs:229-234 and src/ops/list_certificate_authority_associations.rs:218-223 and compare the five lines and the private MAX_PAGE_SIZE constant in each.
2. Compare them with src/state.rs:533-542, the helper src/ops/list_certificate_authorities.rs:234 already calls for the same rule.
3. Change the fallback or the clamp in one of the three copies: nothing else in the crate changes, and only that one listing's paging shifts.
