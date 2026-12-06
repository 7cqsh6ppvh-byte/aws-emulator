Issue-Severity: LOW
Issue-Gap-Class: error-response
Issue-Commit: 1a25e0228eab678e730e56d535b890ff584726a9

# The read-and-delete miss-rule census claims to hold every suite that states the rule, but omits two suites that state it

_Filed: 2026-12-06T22:52:34Z_
_Operation: DeleteComponent | Class: error-response_

> _Note: this issue was identified against the code base at commit `1a25e0228eab678e730e56d535b890ff584726a9`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`tests/all/read_and_delete_scope_classes.rs` holds a hand-maintained constant, `STATED_COPIES`, whose own doc declares it to be EVERY prose statement of the wrong-scope-vs-absent miss rule that the suite holds to the wire, with an explicit two-part listing criterion: the module doc of the READ and the DELETE handler of each kind, AND of each SUITE that states what a read or a delete answers for an id it cannot resolve. The test `every_stated_copy_of_the_miss_rule_is_the_rule_the_wire_answers` (line 759) then holds each listed statement to the strongest check in the crate: it must name both classes of the pair, state the predicate that decides which class an id falls in (WHERE the id resolves), and pair each class with the status the run actually observed.

Two files in this crate meet the stated criterion and are not listed:

* `tests/all/component_refusals.rs`, whose module doc rule 2 states the pair for `GetComponent` and `DeleteComponent` by name;
* `tests/all/theme_scope_classes.rs`, whose module doc states the same pair for the theme read, update and delete (its own `Scope::ALL` is `[Read, Update, Delete]`).

The sibling census in `tests/all/theme_scope_classes.rs` does list `component_refusals.rs` as a prose copy of exactly this rule, so the two censuses of the same rule disagree about whether that file states it.

The companion guard is no help either: `stated_copies_cover_every_kind` (line 609) derives the expected paths as `src/ops/{operation}_{stem}.rs` only, so it checks the six HANDLER entries and nothing at all about the suite half of the claim. The result is that the constant's completeness claim is false, and the two omitted statements of the rule are held to nothing (theme_scope_classes.rs) or only to the weaker both-classes check (component_refusals.rs) — never to the deciding-predicate-and-observed-status check this suite exists to apply.

## Evidence

The census and its two-part criterion — services/service-com-amazonaws-amplifyuibuilder-amplifyuibuilder/tests/all/read_and_delete_scope_classes.rs:565-569:

    /// Every prose statement of the rule this suite holds to the wire: the module doc of the
    /// READ and the DELETE handler of each kind, and of each suite that states what a read or
    /// a delete answers for an id it cannot resolve. Every kind's pair of handlers must be
    /// here — `stated_copies_cover_every_kind` below is what holds this list to that.
    const STATED_COPIES: [(&str, &str); 9] = [

and the same claim in the module doc — read_and_delete_scope_classes.rs:32-34:

    //! The rule is written down twice over — as code in the handlers, and as prose in the
    //! module doc of each file that states what a read or a delete addressed by the triple
    //! answers for an id it cannot resolve. The last case below holds every such statement to

Its three suite entries — read_and_delete_scope_classes.rs:594-602 — are `read_and_delete_scope_classes.rs`, `theme_deletion.rs` and `form_delete.rs`. Neither omitted file appears.

First omitted statement — tests/all/component_refusals.rs:13-17:

    //! 2. A component is addressed by (appId, environmentName, id), so an id that resolves
    //!    under ANOTHER app environment is a wrong-scope request (HTTP 400), told apart from
    //!    an id that names no component anywhere (HTTP 404). Every operation addressed that
    //!    way — `GetComponent`, `UpdateComponent`, `DeleteComponent` — answers the same two,
    //!    and neither refusal changes the store.

The sibling census DOES list that very file — tests/all/theme_scope_classes.rs:584-587:

        (
            "tests/all/component_refusals.rs",
            include_str!("component_refusals.rs"),
        ),

Second omitted statement — tests/all/theme_scope_classes.rs:552-553 and its own entry at 571-574:

    /// miss. Both cases below are about the PAIR — the census holds every prose copy of the
    /// rule to naming both, and the wire case holds the emulator to answering both.
    ...
        (
            "tests/all/theme_scope_classes.rs",
            include_str!("theme_scope_classes.rs"),
        ),

The guard that cannot see the omission — read_and_delete_scope_classes.rs:609-620:

    fn stated_copies_cover_every_kind() {
        for kind in Kind::ALL {
            for operation in ["get", "delete"] {
                let expected = format!("src/ops/{operation}_{}.rs", kind.stem());
                assert!(
                    STATED_COPIES.iter().any(|(path, _)| *path == expected),

Test coverage: `read_and_delete_scope_classes.rs::every_stated_copy_of_the_miss_rule_is_the_rule_the_wire_answers` (line 759) and `::stated_copies_cover_every_kind` (line 609) both pass today only because the two suite statements sit outside the list, and because the second test checks handler paths only.

## Steps to Reproduce

1. Open services/service-com-amazonaws-amplifyuibuilder-amplifyuibuilder/tests/all/read_and_delete_scope_classes.rs and read the doc of `STATED_COPIES` at lines 565-568: it claims to hold EVERY prose statement of the miss rule, including that of each suite stating what a read or a delete answers for an unresolvable id.
2. Read the nine entries at lines 569-603: the suite entries are only `read_and_delete_scope_classes.rs`, `theme_deletion.rs` and `form_delete.rs`.
3. Open tests/all/component_refusals.rs and read rule 2 of its module doc (lines 13-17): it states both classes, with both statuses, for `GetComponent` and `DeleteComponent` — a read and a delete addressed by the triple.
4. Open tests/all/theme_scope_classes.rs and read lines 571-574: its own census lists `component_refusals.rs` as a prose copy of this rule, and lines 571-574 also list `theme_scope_classes.rs` itself — so both files state the rule by the sibling census's own judgement.
5. Confirm at read_and_delete_scope_classes.rs:609-620 that `stated_copies_cover_every_kind` only requires the `src/ops/{operation}_{stem}.rs` paths, so nothing checks the suite half of the completeness claim.
6. Conclude that two statements of the rule are outside the only check that holds a statement to naming the deciding predicate and the observed statuses.
