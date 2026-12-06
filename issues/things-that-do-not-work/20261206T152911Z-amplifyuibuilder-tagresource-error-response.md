Issue-Severity: LOW
Issue-Gap-Class: error-response
Issue-Commit: bc3521674eadf630f96cd30b395a04feaa334b4d

# The miss-rule prose census omits the three tagging handlers, whose module docs state that very rule

_Filed: 2026-12-06T15:29:11Z_
_Operation: TagResource | Class: error-response_

> _Note: this issue was identified against the code base at commit `bc3521674eadf630f96cd30b395a04feaa334b4d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`tests/all/theme_scope_classes.rs` holds a hand-maintained constant, `STATED_COPIES`, that its own doc declares to be EVERY prose copy of the wrong-scope-vs-absent miss rule in this crate, with an explicit listing criterion: a file is listed when its module doc states what an operation addressed by (appId, environmentName, id) answers for an id it cannot resolve. The test `every_stated_copy_of_the_miss_rule_names_both_classes` then holds each listed copy to naming BOTH classes and, if it gives one class's status, to giving the other's.

The module docs of `src/ops/tag_resource.rs`, `src/ops/untag_resource.rs` and `src/ops/list_tags_for_resource.rs` each state exactly that rule — both classes, with both statuses — for a resource the ARN addresses by the same triple (the state module says an ARN "carries exactly the (appId, environmentName, id) triple every reader of this store is keyed by, so a tagging miss is an `IdMiss` like any other"). None of the three is in `STATED_COPIES`, and the sibling census in `tests/all/read_and_delete_scope_classes.rs` derives its paths as `src/ops/{operation}_{stem}.rs` for the component/form/theme kinds alone, so it cannot reach them either.

So the constant's completeness claim is false for three files, and three prose copies of the rule sit outside the only check that holds a copy to naming both classes: if one of them later drifted to name a single refusal for every unresolvable ARN, no test in the crate would catch it — which is the exact harm the suite exists to prevent.

## Evidence

The census constant and its stated criterion — services/service-com-amazonaws-amplifyuibuilder-amplifyuibuilder/tests/all/theme_scope_classes.rs:557-565:

    /// Every prose copy of the miss rule in this crate: the file it lives in, and that file's
    /// source.
    ///
    /// A file is listed when its MODULE doc — the first prose a reader and an editor of the
    /// file meet — states what an operation addressed by (appId, environmentName, id) answers
    /// for an id it cannot resolve. A module doc that states another rule and leaves the
    /// refusal classes to the doc of the case that drives them (`form_update.rs`,
    /// `theme_lifecycle.rs`) states no copy of this rule and is not listed.
    const STATED_COPIES: [(&str, &str); 16] = [

Its `src/ops` entries are only get/update/delete for theme, form and component (theme_scope_classes.rs:588-623) — no tagging handler appears.

The check those entries are held to — theme_scope_classes.rs:655-680:

    /// Every prose copy of the rule names BOTH classes of the pair. A copy that names one of
    /// them tells its reader that one refusal answers every unresolvable id ...
    #[test]
    fn every_stated_copy_of_the_miss_rule_names_both_classes() {
        for (path, source) in STATED_COPIES {

The three omitted copies, each a module-doc statement of the pair with both statuses:

src/ops/tag_resource.rs:8-11:
    //! ([`crate::state::with_resource_tags_mut`]). An ARN this store holds no resource for
    //! is refused in the SAME class the resource's own reader refuses it in — an id another
    //! app environment owns is the wrong scope (400), an id no app environment holds in the
    //! ARN's collection is absent (404) — and nothing of this caller's is written either

src/ops/untag_resource.rs:8-11:
    //! does not carry is nothing to remove. An ARN this store holds no resource for is
    //! refused in the SAME class the resource's own reader refuses it in — an id another app
    //! environment owns is the wrong scope (400), an id no app environment holds in the
    //! ARN's collection is absent (404) — and nothing is removed either way.

src/ops/list_tags_for_resource.rs:9-12:
    //! already due — and an ARN this store holds no resource for is
    //! refused in the SAME class that reader refuses it in — an id another app environment
    //! owns is the wrong scope (400), an id no app environment holds in the ARN's
    //! collection is absent (404).

That these operations ARE addressed by the same triple, and so fall under the criterion — src/state.rs:2575-2577:
    /// An ARN carries exactly the (appId, environmentName, id) triple every reader of
    /// this store is keyed by, so a tagging miss is an [`IdMiss`] like any other, told
    /// apart in the collection the ARN's own element names.

The sibling census that also cannot reach them — tests/all/read_and_delete_scope_classes.rs:612:
    let expected = format!("src/ops/{operation}_{}.rs", kind.stem());

Test coverage: tests/all/theme_scope_classes.rs::every_stated_copy_of_the_miss_rule_names_both_classes (line 658) and tests/all/read_and_delete_scope_classes.rs's prose census (lines 565-602, 752+) are the two checks; both pass today only because the three tagging files are outside their lists.

## Steps to Reproduce

1. Open services/service-com-amazonaws-amplifyuibuilder-amplifyuibuilder/tests/all/theme_scope_classes.rs and read the doc of `STATED_COPIES` at lines 557-564: it claims to list every prose copy of the miss rule in this crate, and states the criterion for being listed.
2. Read the 16 entries at lines 565-623: the `src/ops` entries are get/update/delete for theme, form and component only.
3. Open src/ops/tag_resource.rs, src/ops/untag_resource.rs and src/ops/list_tags_for_resource.rs and read each module-doc summary: all three state what the operation answers for an ARN whose id it cannot resolve, naming the wrong-scope class (400) and the absent class (404).
4. Confirm with src/state.rs:2575-2577 that a tagging ARN is addressed by the same (appId, environmentName, id) triple the criterion names, so each of the three meets the stated listing criterion.
5. Confirm tests/all/read_and_delete_scope_classes.rs:612 builds its census paths as `src/ops/{operation}_{stem}.rs`, so the tagging handlers are in neither census: three prose copies of the rule are held to nothing.
