Issue-Severity: LOW
Issue-Gap-Class: pagination
Issue-Commit: 21e63f0547d70b71830e904f5ec16aeeb68001ec

# The shared-page-bound suite's row type documents a `@default` fact its struct does not carry, so the one list whose maxResults arrives pre-filled is not distinguished

_Filed: 2026-12-04T19:08:07Z_
_Operation: ListCodegenJobs | Class: pagination_

> _Note: this issue was identified against the code base at commit `21e63f0547d70b71830e904f5ec16aeeb68001ec`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`tests/all/shared_page_bound.rs` is the suite that owns the one page-bound derivation for all four lists. Its row type `Listed` is documented as carrying "the collection it pages, and whether its `maxResults` carries a `@default` the request walk fills in" — but the struct declares only `operation` and `segment`, and no row records the `@default` fact. The suite therefore never tells apart the single list whose `maxResults` is `@default(100)` and so arrives PRESENT (ListCodegenJobs, whose handler must call `page_bound(Some(input.max_results), …)`) from the three whose member is absent (whose handlers call `page_bound(input.max_results, …)`) — the exact distinction the suite's own module doc spells out at lines 16-17 and the one the handlers implement differently. A reader trusting the row doc believes that difference is pinned per row when nothing in the table holds it.

## Evidence

Row type doc vs. the fields under it — `services/service-com-amazonaws-amplifyuibuilder-amplifyuibuilder/tests/all/shared_page_bound.rs:136-143`:
```
/// One list operation of this service: the collection it pages, and whether its
/// `maxResults` carries a `@default` the request walk fills in.
#[derive(Clone, Copy, Debug)]
struct Listed {
    operation: &'static str,
    /// The last path segment of the collection, as this service's `@http` URIs spell it.
    segment: &'static str,
}
```
The four rows carry only those two fields — `shared_page_bound.rs:147-166`:
```
fn lists() -> Vec<Listed> {
    vec![
        Listed { operation: "ListComponents", segment: "components" },
        Listed { operation: "ListThemes", segment: "themes" },
        Listed { operation: "ListForms", segment: "forms" },
        Listed { operation: "ListCodegenJobs", segment: "codegen-jobs" },
    ]
}
```
The same file states the distinction the doc promises to record — `shared_page_bound.rs:14-17`:
```
//! to `ListEntityLimit` and the codegen-job list to `ListCodegenJobsLimit`, and both
//! shapes are `@range(min: 1, max: 100)` — the codegen-job member with `@default(100)`,
//! the other three with no default at all.
```
And the handlers do split on exactly that — `src/ops/list_codegen_jobs.rs:173-176` passes the member as present:
```
        let page_size = crate::state::page_bound(
            Some(input.max_results),
            crate::state::CODEGEN_JOB_PAGE_LIMIT,
        );
```
while `src/ops/list_components.rs:163-164` passes an Option:
```
        let page_size =
            crate::state::page_bound(input.max_results, crate::state::LIST_ENTITY_PAGE_LIMIT);
```

## Steps to Reproduce

1. Open services/service-com-amazonaws-amplifyuibuilder-amplifyuibuilder/tests/all/shared_page_bound.rs and read the doc on `struct Listed` at lines 136-137.
2. Read the struct body at lines 139-143: the only fields are `operation` and `segment`; nothing records whether the list's `maxResults` carries a `@default`.
3. Read `fn lists()` at lines 147-166: all four rows set only those two fields, so ListCodegenJobs (the one `@default(100)` member) is indistinguishable from the three with no default.
4. Compare with src/ops/list_codegen_jobs.rs:173-176 and src/ops/list_components.rs:163-164, where that difference is what decides how the page bound is derived.
