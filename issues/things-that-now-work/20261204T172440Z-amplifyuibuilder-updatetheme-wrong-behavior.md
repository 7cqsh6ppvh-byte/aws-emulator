Issue-Severity: LOW
Issue-Gap-Class: wrong-behavior
Issue-Commit: 41a37a33275e51a59c8990b41953ba07fd79f05e

# UpdateTheme's and UpdateComponent's merge comments claim `id` is not a member of the patch shape, three lines after the same file reads it

_Filed: 2026-12-04T17:24:40Z_
_Operation: UpdateTheme | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `41a37a33275e51a59c8990b41953ba07fd79f05e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

Both patch-merge handlers that carry an `id` inside their patch shape state, in the comment that introduces the merge, that `id` is not a member of that patch shape at all. The same file contradicts that statement: `update_theme.rs` reads `patch.id` (and documents `UpdateThemeData$id` by name) ~90 lines earlier, and `update_component.rs` does the same with `patch.id` / `UpdateComponentData$id`.

The wording was evidently copied from `update_form.rs`, where it is TRUE — `UpdateFormData` really has no `id` member — but it is false for `UpdateThemeData` and `UpdateComponentData`, both of which declare one. The CONCLUSION the comment draws ("so they never move") still holds for the stored record, but it holds for a different reason: the payload `id` is not merged because the handler REFUSES a payload `id` that disagrees with the `@httpLabel` and ignores one that agrees — not because the member does not exist. An editor reading the merge comment is told the id cross-check above it is checking a member the patch shape does not have, i.e. that the check is dead code it would be safe to delete; deleting it would silently turn `updatedTheme.id`/`updatedComponent.id` into an accepted-and-ignored member instead of the modelled 400 the handler answers today.

The fix is to state the real reason in both files (the id in the patch is checked against the label and never merged), leaving every response and every existing test unchanged.

## Evidence

The model declares the member in both patch shapes:
- `smithy_query(query="shape", shape="UpdateThemeData")` → `"id": {"target": "Uuid", "doc": "<p>The unique ID of the theme to update.</p>"}`
- `smithy_query(query="shape", shape="UpdateComponentData")` → `"id": {"target": "Uuid", "doc": "<p>The unique ID of the component to update.</p>"}`

Side A — the same file names and reads that member:
`src/ops/update_theme.rs:181-186`
```
        // `UpdateThemeData$id` is documented as "The unique ID of the theme to
        // update" — it names the same theme the `@httpLabel` does, so a payload
        ...
        if let Some(named) = patch.id.as_deref() {
```
`src/ops/update_component.rs:184-188`
```
        // `UpdateComponentData$id` is documented as "The unique ID of the
        // component to update" — it names the same component the `@httpLabel`
        ...
        if let Some(named) = patch.id.as_deref() {
```

Side B — the merge comment in the same files says the member does not exist:
`src/ops/update_theme.rs:273-275`
```
        // stored, one it leaves out keeps it. `appId`, `environmentName`, `id`,
        // `tags` and `createdAt` are not `UpdateThemeData` members at all, so they
        // never move.
```
`src/ops/update_component.rs:325-328`
```
        // Every `UpdateComponentData` member is optional: one the request carries
        // replaces what was stored, one it leaves out keeps it. `appId`,
        // `environmentName`, `id` and `createdAt` identify the record and are not
        // `UpdateComponentData` members at all, so they never move.
```

The sibling the wording came from, where the identical sentence IS accurate (`UpdateFormData` declares no `id`):
`src/ops/update_form.rs:251-255`
```
        // Every `UpdateFormData` member is optional: one the request carries
        // replaces what was stored, one it leaves out keeps it. `appId`,
        // `environmentName` and `id` identify the record and are not
        // `UpdateFormData` members at all, so they never move; neither do `tags`,
        // which `UpdateFormData` does not carry either.
```

Test coverage of the behaviour the comment misdescribes: `tests/all/theme_update.rs` ("the members that identify the record never move", module doc lines 5-13) and `tests/all/theme_updates.rs` ("the record's identity never moves", lines 9-12) pin that the stored id does not move; `tests/all/update_absent_id_refusal_class.rs` and `tests/all/invalid_parameter_refusals.rs` cover the id refusal classes.

## Steps to Reproduce

1. Run `smithy_query(query="shape", shape="UpdateThemeData,UpdateComponentData")` and observe that both structures declare an `id` member targeting `Uuid`.
2. Open `services/service-com-amazonaws-amplifyuibuilder-amplifyuibuilder/src/ops/update_theme.rs` and read lines 181-199: the handler documents `UpdateThemeData$id` and refuses a payload whose `id` disagrees with the `@httpLabel`.
3. Read lines 271-276 of the same file: the merge comment states `id` is "not [an] `UpdateThemeData` member[] at all".
4. Repeat for `src/ops/update_component.rs` lines 184-201 versus lines 325-328.
5. Compare with `src/ops/update_form.rs` lines 251-255, where the same sentence is accurate because `UpdateFormData` declares no `id`.
