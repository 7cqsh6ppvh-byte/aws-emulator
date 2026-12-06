Issue-Severity: LOW
Issue-Gap-Class: wrong-behavior
Issue-Commit: 09186d3293151cd634f4407b201881fa6ccfef8e

# StoredForm's doc claims every field it holds is one the model reports, while the struct carries the page cursor the model has no member for

_Filed: 2026-12-06T02:15:29Z_
_Operation: GetForm | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `09186d3293151cd634f4407b201881fa6ccfef8e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The stored-form record's own documentation states a rule about the fields it may hold — "every field below is one the model reports" — and backs it with the member list the model gives `Form`. The struct under that sentence then declares `pub cursor: u64`, the position the form holds in its app environment's creation order, which is not a `Form` member and is never reported on the wire by `GetForm`, `ListForms` or `ExportForms`.

The sentence is the reason the record holds no timestamps (`Form` models none), so a reader or editor takes it as the invariant for the whole struct: a field that is not a modelled member does not belong here. `cursor` is exactly such a field, and it is load-bearing — every page token of the form collection indexes into it. The stated rule and the code under it therefore disagree, and the sibling records that hold the same bookkeeping field (`StoredComponent`, `StoredTheme`, `StoredCodegenJob`) state no such rule, so the contradiction is this record's alone.

## Evidence

The claim, in `services/service-com-amazonaws-amplifyuibuilder-amplifyuibuilder/src/state.rs:610-617`:
```rust
/// One Amplify UI Builder form, as this emulator persists it.
///
/// `Form` models no timestamps (`smithy_query(query="shape", shape="Form")`
/// lists appId, environmentName, id, name, formActionType, style, dataType,
/// fields, sectionalElements, schemaVersion, tags, cta and labelDecorator), so
/// none is held: every field below is one the model reports.
#[derive(Debug, Clone)]
pub struct StoredForm {
```

The field under it that no `Form` member corresponds to — `src/state.rs:637-644`:
```rust
    /// The position this form holds in its environment's creation order.
    ///
    /// It is what a `ListForms` or an `ExportForms` page token indexes into:
    /// drawn from the service's one counter,
    /// [`...::cursor_seq`], it
    /// never changes and never repeats, so a page resumes at the same place
    /// whether or not forms were created or deleted since the previous page.
    pub cursor: u64,
```

The model side the doc quotes carries no such member — `smithy_query(query="shape", shape="Form")` members: appId, environmentName, id, name, formActionType, style, dataType, fields, sectionalElements, schemaVersion, tags, cta, labelDecorator. And the projection the readers answer from reports exactly those and nothing else (`src/state.rs:649-665`, `StoredForm::to_form`), so `cursor` is held but unreported.

The sibling records that hold the same field make no such claim: `StoredComponent` (`src/state.rs:417-419`: "One Amplify UI Builder component, as this emulator persists it.") and `StoredTheme` (`src/state.rs:681-683`) both declare `pub cursor: u64` with no statement that every field is modelled.

Coverage: `tests/all/form_lifecycle.rs` and `tests/all/form_list.rs` pin the reported `Form`/`FormSummary` members, and `tests/all/shared_page_walk.rs` pins the cursor-driven walk — so both sides of the contradiction are exercised, and nothing pins the sentence.

## Steps to Reproduce

1. Open services/service-com-amazonaws-amplifyuibuilder-amplifyuibuilder/src/state.rs at line 610 and read the struct doc: "so none is held: every field below is one the model reports."
2. Read on to line 644: `pub cursor: u64`.
3. Run smithy_query(query="shape", shape="Form") and confirm the model declares no `cursor` member, and read `StoredForm::to_form` (lines 649-665) to confirm the field is never reported.
4. The doc's stated rule is therefore false for the struct it documents; the two sibling records holding the same field state no such rule.
