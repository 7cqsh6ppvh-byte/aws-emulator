Issue-Severity: LOW
Issue-Gap-Class: wrong-behavior
Issue-Commit: 1a25e0228eab678e730e56d535b890ff584726a9

# The theme record's sibling censuses in src/state.rs name fewer siblings than the store actually has, where the form's equivalents name them all

_Filed: 2026-12-06T22:52:34Z_
_Operation: GetTheme | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `1a25e0228eab678e730e56d535b890ff584726a9`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`src/state.rs` factors four per-kind rules out of one shape (component, form, theme, codegen job) and documents each per-kind method by naming its siblings. Two of those sibling censuses, both on the THEME side, are stated as definite and complete and are wrong about this crate's own code:

1. `classify_theme_miss` says "The counterparts are `Self::classify_component_miss` and `Self::classify_form_miss`" — omitting `classify_codegen_job_miss`, which exists directly above it in the same file and is the fourth member of the family. `classify_codegen_job_miss` makes the mirror-image mistake, naming only the component and form classifiers and omitting the theme one. That there are FOUR, not two or three, is written down in the same file: `classify_tagged_miss` dispatches to all four, and `classify_id_miss`'s own doc calls the family "every resource of this service that is addressed by (appId, environmentName, id)".

2. `StoredTheme::tags` says a theme created with no tags "carries an empty one and reports `{}`, exactly as a component does" — naming one of its three siblings, where the equivalent doc on `StoredForm::tags` names all three ("exactly as a component, a theme and a codegen job do").

So a reader or editor of the theme half of the store is told the family is smaller than it is. The harm is the one this crate has already been corrected for elsewhere (the client-token map's doc naming only two of the three quotas that bound it): a definite census that is short by a member is the thing that lets a later edit change two of the four copies and leave the others behind, because the doc says the others do not exist.

## Evidence

The theme miss-classifier's census — services/service-com-amazonaws-amplifyuibuilder-amplifyuibuilder/src/state.rs:1270-1276:

    /// How a theme lookup that found nothing MISSED.
    ///
    /// A theme is addressed by (appId, environmentName, id) exactly as a component
    /// and a form are, so an id that resolves outside the app environment the
    /// request named is a request made in the wrong scope — told apart here from an
    /// id that names no theme at all, which is simply absent. The counterparts are
    /// [`Self::classify_component_miss`] and [`Self::classify_form_miss`].

The mirror-image omission — src/state.rs:1193-1200:

    /// How a codegen job lookup that found nothing MISSED.
    ///
    /// A codegen job is addressed by (appId, environmentName, id) exactly as a
    /// component and a form are, ... The counterparts are [`Self::classify_component_miss`] and
    /// [`Self::classify_form_miss`].

The same file saying the family has four members — src/state.rs:2605-2610:

        match resource.kind {
            TaggedKind::Component => state.classify_component_miss(app, environment, id),
            TaggedKind::Form => state.classify_form_miss(app, environment, id),
            TaggedKind::Theme => state.classify_theme_miss(app, environment, id),
            TaggedKind::CodegenJob => state.classify_codegen_job_miss(app, environment, id),
        }

and src/state.rs:1634-1639:

    /// The one place the classification lives: every resource of this service that
    /// is addressed by (appId, environmentName, id) classifies a miss the same way,
    /// so the per-kind methods above
    /// ([`ComAmazonawsAmplifyuibuilderAmplifyuibuilderState::classify_component_miss`]
    /// and its counterparts) differ only in which collection they search and where
    /// the record carries its id.

The second short census — src/state.rs:725-727:

    /// `Theme$tags` is reported for every theme, so the tags a create supplied
    /// are held as a map rather than as an absence: a theme created with no tags
    /// carries an empty one and reports `{}`, exactly as a component does.

against the complete one on the sibling record — src/state.rs:659-662:

    /// `Form$tags` is reported for every form, so the tags a create supplied are
    /// held as a map rather than as an absence: a form created with no tags
    /// carries an empty one and reports `{}`, exactly as a component, a theme and
    /// a codegen job do.

Test coverage: `tests/all/tag_member_shape.rs` drives the `{}`-for-no-tags rule over `KINDS: [Kind; 4]` (line 64) — all four kinds — and `tests/all/read_and_delete_scope_classes.rs` / `tests/all/codegen_job_scope.rs` drive the miss classification over the kinds, so the CODE is exercised for all four while the two docs above state a smaller family.

## Steps to Reproduce

1. Open services/service-com-amazonaws-amplifyuibuilder-amplifyuibuilder/src/state.rs and read the doc of `classify_theme_miss` at lines 1270-1276: it states "The counterparts are `classify_component_miss` and `classify_form_miss`".
2. Scroll up to lines 1193-1200 and read `classify_codegen_job_miss`: a fourth member of the same family, whose own doc likewise names only the component and form classifiers.
3. Read `classify_tagged_miss` at lines 2596-2610: it dispatches to all FOUR classifiers, and `classify_id_miss`'s doc at 1634-1639 calls the family "every resource of this service that is addressed by (appId, environmentName, id)".
4. Read `StoredTheme::tags` at lines 725-727: the `{}`-for-no-tags convention is stated as holding "exactly as a component does".
5. Compare `StoredForm::tags` at lines 659-662, which states the same convention as holding "exactly as a component, a theme and a codegen job do", and `tests/all/tag_member_shape.rs:64`, whose `KINDS` has four entries.
6. Conclude that both theme-side censuses understate the family the code actually has.
