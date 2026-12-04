Issue-Severity: LOW
Issue-Gap-Class: wrong-behavior
Issue-Commit: f1957ac3f3a48fa2d91733ba48ec16a485e7b7ed

# TaggedKind::ALL's doc states an ordering rule its own constant does not follow

_Filed: 2026-12-03T03:23:46Z_
_Operation: TagResource | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `f1957ac3f3a48fa2d91733ba48ec16a485e7b7ed`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`TaggedKind::ALL` is the enumeration of every resource kind the tagging surface addresses — it is what `TaggedKind::from_collection` searches, and so what resolves a `resourceArn`'s collection element for `TagResource`, `UntagResource` and `ListTagsForResource`. Its doc comment states a specific ordering rule for the constant: the kinds are listed "in the order the resource's own collection URIs are listed in this crate's `OPERATIONS.md`". The constant under that sentence is `[Component, Form, Theme, CodegenJob]`, but in `OPERATIONS.md` the `codegen-jobs` collection URI is listed FIRST of the four — `StartCodegenJob` (line 81) comes before `CreateComponent` (line 104), `CreateForm` (line 152) and `CreateTheme` (line 200). So the rule the comment states for the list is not the rule the list follows: an editor adding a fifth tagged kind, or re-deriving this list from `OPERATIONS.md` as the comment instructs, would produce a different order and the comment would still claim to describe it. Nothing on the wire moves — `from_collection` finds the one kind whose `collection()` matches, so the search is order-insensitive, and the sibling `collection()` doc (which cites OPERATIONS.md only for the URI FORM, not for an order) is accurate — which is why this is LOW: the defect is that the stated rule and the code disagree, so neither can be trusted when the list changes.

## Evidence

The rule, in this crate's state module — services/service-com-amazonaws-amplifyuibuilder-amplifyuibuilder/src/state.rs:2404-2407:

    impl TaggedKind {
        /// Every kind the tagging surface addresses, in the order the resource's own
        /// collection URIs are listed in this crate's `OPERATIONS.md`.
        pub const ALL: [Self; 4] = [Self::Component, Self::Form, Self::Theme, Self::CodegenJob];

The order `OPERATIONS.md` actually lists those collection URIs in — services/service-com-amazonaws-amplifyuibuilder-amplifyuibuilder/OPERATIONS.md:79-81 (first of the four):

    ## StartCodegenJob

    - **Route:** `POST /app/{appId}/environment/{environmentName}/codegen-jobs`

...then OPERATIONS.md:102-104:

    ## CreateComponent

    - **Route:** `POST /app/{appId}/environment/{environmentName}/components`

(`## CreateForm` at OPERATIONS.md:150-152 with `/forms`, `## CreateTheme` at OPERATIONS.md:198-200 with `/themes`). So the document's order is codegen-jobs, components, forms, themes — not the constant's components, forms, themes, codegen-jobs.

The consumer that makes `ALL` the tagging surface's one kind table — src/state.rs:2421-2427:

    /// The kind an ARN's collection element names, or `None` when it names no
    /// kind this service holds a tag set for.
    pub fn from_collection(collection: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|kind| kind.collection() == collection)

reached from `parse_resource_arn` (src/state.rs:2465) on every tagging call: `TagResource` (src/ops/tag_resource.rs:170 `crate::state::with_resource_tags_mut`), `UntagResource` (src/ops/untag_resource.rs:168) and `ListTagsForResource` (src/ops/list_tags_for_resource.rs:172).

Test coverage: the tagging suites fix the SET of kinds and the URI form, never this order — tests/all/resource_tagging.rs:61-67 cites OPERATIONS.md only for the collection element ("which is also the collection element of that kind's own REST URIs ... see this crate's `OPERATIONS.md`") and then writes its own list, `const COLLECTIONS: [&str; 4] = ["components", "forms", "themes", "codegen-jobs"];`. Nothing in the crate asserts `TaggedKind::ALL` against OPERATIONS.md, so the stated rule is unchecked, which is how it drifted.

## Steps to Reproduce

1. Read services/service-com-amazonaws-amplifyuibuilder-amplifyuibuilder/src/state.rs:2404-2407 and note the stated rule for `TaggedKind::ALL`: the kinds are in the order their collection URIs are listed in this crate's OPERATIONS.md.
2. Grep OPERATIONS.md for the four collection URIs in document order: `grep -n 'environment/{environmentName}/\(components\|forms\|themes\|codegen-jobs\)' services/service-com-amazonaws-amplifyuibuilder-amplifyuibuilder/OPERATIONS.md` — the first hit is `codegen-jobs` at line 81 (StartCodegenJob), before `components` at line 104 (CreateComponent).
3. Compare with the constant: `[Component, Form, Theme, CodegenJob]` places CodegenJob last, so the list does not follow the order its own doc says it follows.
4. Confirm no test pins the order: `grep -rn 'TaggedKind' services/service-com-amazonaws-amplifyuibuilder-amplifyuibuilder/tests` returns nothing, and tests/all/resource_tagging.rs:67 keeps its own separate `COLLECTIONS` list.
