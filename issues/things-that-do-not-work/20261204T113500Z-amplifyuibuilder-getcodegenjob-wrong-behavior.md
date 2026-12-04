Issue-Severity: LOW
Issue-Gap-Class: wrong-behavior
Issue-Commit: 8ba84a58d9fc6a7eec3264859e883a6f8a0ac0d4

# The codegen-job scope suite's Kind::ALL states an ordering rule its own constant does not follow

_Filed: 2026-12-04T11:35:00Z_
_Operation: GetCodegenJob | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `8ba84a58d9fc6a7eec3264859e883a6f8a0ac0d4`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`tests/all/codegen_job_scope.rs` is the suite that holds the wrong-scope/absent classification of every triple-addressed READ of this service to the wire, and it drives its table off `Kind::ALL`. The doc comment directly above that constant states a specific derivation rule for its order — the kinds are listed "in the order their collection URIs are listed in this crate's `OPERATIONS.md`" — but the constant under that sentence is `[Component, Form, CodegenJob, Theme]`, while in `OPERATIONS.md` the `codegen-jobs` collection URI is listed FIRST of the four (StartCodegenJob/GetCodegenJob/ListCodegenJobs all precede CreateComponent, CreateForm and CreateTheme). So the rule the comment states for the list is not the rule the list follows: an editor adding a kind, or re-deriving the list from `OPERATIONS.md` as the comment instructs, produces a different order while the comment still claims to describe it. Nothing on the wire moves — the suite iterates the kinds and asserts the same two classes for each, so the order is not observable — which is why this is LOW: the defect is that the stated rule and the code under it disagree, so neither can be trusted when the list changes.

This is a DIFFERENT site from the already-open `TaggedKind::ALL` issue (20261203T032346Z-amplifyuibuilder-tagresource-wrong-behavior), which is about `src/state.rs:2404-2407`: fixing that constant leaves this one untouched, because it is the only other place in the crate that states this ordering rule (every other citation of `OPERATIONS.md` in the crate — `tests/all/resource_tagging.rs:65`, `tests/all/tag_member_shape.rs:52`, `tests/all/codegen_job_tagging.rs:69` — cites it for the URI FORM only, not for an order).

## Evidence

The stated rule and the constant that breaks it — services/service-com-amazonaws-amplifyuibuilder-amplifyuibuilder/tests/all/codegen_job_scope.rs:128-131:

    impl Kind {
        /// The kinds the table runs over, in the order their collection URIs are listed in
        /// this crate's `OPERATIONS.md`.
        const ALL: [Self; 4] = [Self::Component, Self::Form, Self::CodegenJob, Self::Theme];

The order `OPERATIONS.md` actually lists those collection URIs in — services/service-com-amazonaws-amplifyuibuilder-amplifyuibuilder/OPERATIONS.md:79-81 (first of the four):

    ## StartCodegenJob

    - **Route:** `POST /app/{appId}/environment/{environmentName}/codegen-jobs`

then OPERATIONS.md:102-104:

    ## CreateComponent

    - **Route:** `POST /app/{appId}/environment/{environmentName}/components`

(`## CreateForm` at OPERATIONS.md:150-152 with `/forms`, `## CreateTheme` at OPERATIONS.md:198-200 with `/themes`; the codegen-job reads are earlier still — `GetCodegenJob` at OPERATIONS.md:86-88 and `ListCodegenJobs` at :94-96.) The document's order is codegen-jobs, components, forms, themes — not the constant's components, forms, codegen-jobs, themes.

What the constant feeds, so that it is the suite's one kind table — tests/all/codegen_job_scope.rs:298, :364 and :404 all iterate it:

    for kind in Kind::ALL {

The sibling doc in the same file that is accurate, showing the citation is meant to be load-bearing — tests/all/codegen_job_scope.rs:133-135:

    /// The collection element of this kind's REST URIs
    /// (`/app/{appId}/environment/{environmentName}/<collection>/{id}`).
    fn collection(self) -> &'static str {

Test coverage of the order: none. Nothing in the crate asserts `Kind::ALL` against `OPERATIONS.md` (the only suite that reads the document at all is tests/all/page_token_cursor_bounds.rs:189, `const OPERATION_CONTRACT: &str = include_str!("../../OPERATIONS.md");`, which does not check this list), which is how the stated rule drifted. The classification the suite drives is unaffected and stays green: src/state.rs:1106-1115 (`classify_codegen_job_miss`) and src/ops/get_codegen_job.rs:174-181.

## Steps to Reproduce

1. Read services/service-com-amazonaws-amplifyuibuilder-amplifyuibuilder/tests/all/codegen_job_scope.rs:128-131 and note the stated rule for `Kind::ALL`: the kinds are in the order their collection URIs are listed in this crate's OPERATIONS.md.
2. List the four collection URIs in OPERATIONS.md document order: `grep -n 'environment/{environmentName}/\(components\|forms\|themes\|codegen-jobs\)' services/service-com-amazonaws-amplifyuibuilder-amplifyuibuilder/OPERATIONS.md` — the first hit is `codegen-jobs` at line 81 (StartCodegenJob), before `components` at line 104.
3. Compare with the constant: `[Component, Form, CodegenJob, Theme]` places CodegenJob third, so the list does not follow the order its own doc says it follows.
4. Confirm nothing pins the order: `grep -rn 'Kind::ALL' services/service-com-amazonaws-amplifyuibuilder-amplifyuibuilder/tests/all/codegen_job_scope.rs` shows only iteration sites (lines 298, 364, 404), and no test compares the list with OPERATIONS.md.
