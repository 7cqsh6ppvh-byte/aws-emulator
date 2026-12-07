Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: c7bcc78d3547fbc300efc0394c21d68f63db2ac9

# The page-assembly rule (maxResults clamp, page slice, token only when more remains) is written out five times across the five listings

_Filed: 2026-12-07T10:22:54Z_
_Operation: ListBlueprints | Class: maintainability_

> _Note: this issue was identified against the code base at commit `c7bcc78d3547fbc300efc0394c21d68f63db2ac9`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

Every paginated listing of this crate re-implements the same three-step rule in its own handler body: clamp `maxResults` into `1..=<page limit>` falling back to that limit when absent, slice the matched records to that length, and mint a `nextToken` only when `matching.len() > page.len()`, from the last item of the page. The five copies are character-for-character identical apart from the per-listing page-limit constant and the local variable name, so a change to any one of them (for instance to how the "something is left after this page" condition is computed, or to the lower clamp bound the comments justify) silently leaves the other four behind — and each copy carries its own paraphrase of the same comment.

The same five handlers also rebuild the identical "this nextToken is not one this service issued" refusal (decode via `PageCursor::from_token`, else `ValidationException` with a one-entry `fieldList` naming `nextToken`), differing only in the operation name inside the field message.

A single helper beside `PageCursor` in `crate::state` — taking the ordered matches, the optional `maxResults`, the page limit and the cursor, and handing back the page plus the optional token — would leave every response byte-identical and every existing test unchanged.

## Evidence

Five copies of one rule, all in this crate:

`src/ops/list_blueprints.rs:268-279`:
```
let limit = input.max_results.unwrap_or(crate::state::BLUEPRINT_PAGE_LIMIT)
    .clamp(1, crate::state::BLUEPRINT_PAGE_LIMIT) as usize;
let page = &matching[..limit.min(matching.len())];
let next_token = page.last().filter(|_| matching.len() > page.len())
    .map(|record| crate::state::PageCursor::after(*record).to_token());
```
`src/ops/list_data_automation_projects.rs:292-303`:
```
let limit = input.max_results.unwrap_or(crate::state::PROJECT_PAGE_LIMIT)
    .clamp(1, crate::state::PROJECT_PAGE_LIMIT) as usize;
let page = &matching[..limit.min(matching.len())];
let next_token = page.last().filter(|_| matching.len() > page.len())
    .map(|record| crate::state::PageCursor::after(*record).to_token());
```
The other three are the same lines with their own constant: `src/ops/list_data_automation_libraries.rs:229-240` (`LIBRARY_PAGE_LIMIT`), `src/ops/list_data_automation_library_ingestion_jobs.rs:230-242` (`library_ingestion::INGESTION_JOB_PAGE_LIMIT`), `src/ops/list_data_automation_library_entities.rs:237-248` (`library_entities::ENTITY_PAGE_LIMIT`, over `held` instead of `matching`).

The duplicated token refusal: `src/ops/list_blueprints.rs:203-217` vs `src/ops/list_data_automation_libraries.rs:166-185` vs `src/ops/list_data_automation_library_entities.rs:206-221` — all three build `ValidationException { message: Some("nextToken is not a token this service issued".to_string()), field_list: Some(vec![ValidationExceptionField { name: "nextToken".to_string(), message: "must be a nextToken returned by a previous <Op> call" ... }]) }`.

Existing tests that pin the behaviour the fix must not change: `tests/all/blueprint_listing_identity.rs`, `tests/all/data_automation_project_listing.rs`, `tests/all/data_automation_library_listing.rs`, `tests/all/library_entity_listing_order.rs`, `tests/all/library_ingestion_jobs.rs`.

## Steps to Reproduce

1. Open `src/ops/list_blueprints.rs` at lines 268-279 and `src/ops/list_data_automation_projects.rs` at lines 292-303: the clamp, the slice and the token-only-when-more-remains expression are the same code twice.
2. Compare with `src/ops/list_data_automation_libraries.rs:229-240`, `src/ops/list_data_automation_library_ingestion_jobs.rs:230-242` and `src/ops/list_data_automation_library_entities.rs:237-248` — three more copies.
3. Compare the unissued-token refusal in `src/ops/list_blueprints.rs:203-217` with `src/ops/list_data_automation_libraries.rs:166-185`: the same rule and the same two sentences, re-spelled per operation.
4. Change the condition in one copy only (e.g. drop the `.filter(...)`) and observe that four listings keep the old behaviour — nothing in the crate ties the five together.
