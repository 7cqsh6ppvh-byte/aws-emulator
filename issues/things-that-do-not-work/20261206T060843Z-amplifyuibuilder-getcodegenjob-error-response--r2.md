Issue-Severity: LOW
Issue-Gap-Class: error-response
Issue-Commit: 896c9a2655cd78b129d44a2c86b24cb202d2bc66

# GetCodegenJob's module summary states neither refusal class its handler tells apart, so it is in neither of the crate's two prose censuses of that rule

_Filed: 2026-12-06T06:08:43Z_
_Operation: GetCodegenJob | Class: error-response_

> _Note: this issue was identified against the code base at commit `896c9a2655cd78b129d44a2c86b24cb202d2bc66`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

A codegen job is addressed by the same (appId, environmentName, id) triple as a component, a form and a theme, and `GetCodegenJob`'s handler classifies a miss exactly as those readers do: `IdMiss::WrongScope` -> `InvalidParameterException` (400), `IdMiss::Absent` -> `ResourceNotFoundException` (404).

Every OTHER triple-addressed reader of this crate states that two-class rule in its module SUMMARY — the doc lines between the `@op` line and the first `##` heading — and `get_component.rs`'s summary explicitly names `GetCodegenJob` as one of the handlers that tells the two failures apart. `get_codegen_job.rs`'s own summary states neither class and neither status.

The omission is load-bearing, not cosmetic. This crate holds every PROSE copy of the miss rule to the wire from two censuses — `tests/all/theme_scope_classes.rs::STATED_COPIES` (16 entries) and `tests/all/read_and_delete_scope_classes.rs::STATED_COPIES` (9 entries) — and a file is listed exactly when its module doc states the rule. Because `get_codegen_job.rs` states nothing, it is in neither list, so the one triple-addressed reader whose classification was wrong before (fixed issue `20261030T052711Z-amplifyuibuilder-getcodegenjob-error-response.md`) is the one reader whose stated contract nothing holds to the answer. `read_and_delete_scope_classes.rs::stated_copies_cover_every_kind` only enforces the census over its own `Kind::ALL`, which has three variants and no codegen job, so nothing fails today.

## Evidence

The handler answers both classes — `services/.../src/ops/get_codegen_job.rs:174-181`:
```
            return Err(store
                .classify_codegen_job_miss(&input.app_id, &input.environment_name, &input.id)
                .refusal(
                    GetCodegenJobErrorModeled::InvalidParameterException,
                    GetCodegenJobErrorModeled::ResourceNotFoundException,
                    crate::state::item_not_found,
                )
                .into());
```

Its module summary states neither class — `services/.../src/ops/get_codegen_job.rs:3-8` (the whole summary, down to the first `##`):
```
//! @op GetCodegenJob
//!
//! Reports an existing code generation job from the record `StartCodegenJob` persisted,
//! after materialising the status transition the CLOCK has already made due. This is a
//! REPORTING operation (`@readonly`): it never advances a job because the job was polled
//! — see [`crate::state::StoredCodegenJob`].
```

The sibling convention, which names this very operation — `services/.../src/ops/get_component.rs:4-9`:
```
//! Reports the stored component the request names, exactly as the create or the last
//! update persisted it. The two ways the id can fail to resolve are told apart by WHERE
//! it resolves: an id that names no component anywhere answers the modelled
//! `ResourceNotFoundException` (HTTP 404), and an id that names a component ANOTHER app
//! environment owns answers the modelled `InvalidParameterException` (HTTP 400) — the
//! same two failures `GetForm` and `GetCodegenJob` tell apart.
```
(`get_form.rs:154-161` and `get_theme.rs:156-165` carry the same statement for their kinds.)

The census and its inclusion rule — `services/.../tests/all/theme_scope_classes.rs:557-565`:
```
/// Every prose copy of the miss rule in this crate: the file it lives in, and that file's
/// source.
///
/// A file is listed when its MODULE doc — the first prose a reader and an editor of the
/// file meet — states what an operation addressed by (appId, environmentName, id) answers
/// for an id it cannot resolve.
const STATED_COPIES: [(&str, &str); 16] = [
```
Its 16 entries include `src/ops/get_theme.rs`, `src/ops/get_form.rs` and `src/ops/get_component.rs` (lines 588-619) and no `src/ops/get_codegen_job.rs`.

The second census makes the same claim — `services/.../tests/all/read_and_delete_scope_classes.rs:565-569`:
```
/// Every prose statement of the rule this suite holds to the wire: the module doc of the
/// READ and the DELETE handler of each kind, and of each suite that states what a read or
/// a delete answers for an id it cannot resolve. Every kind's pair of handlers must be
/// here — `stated_copies_cover_every_kind` below is what holds this list to that.
const STATED_COPIES: [(&str, &str); 9] = [
```
and its `Kind::ALL` omits the codegen job — `read_and_delete_scope_classes.rs:154`:
```
    const ALL: [Self; 3] = [Self::Component, Self::Form, Self::Theme];
```

That the rule is per class and not per kind — including the codegen job — is stated by `services/.../tests/all/codegen_job_scope.rs:5-10`:
```
//! Every resource of this service that is addressed by (appId, environmentName, id) —
//! `CodegenJobResource`, `FormResource`, `ComponentResource` and `ThemeResource` all carry
//! that same identifier triple
//! ... — tells TWO failures apart by WHERE the id resolves, and the classification is per
//! failure class, not per resource kind:
```

Test coverage: the WIRE behaviour of `GetCodegenJob`'s two classes is driven by `tests/all/codegen_job_scope.rs`; the PROSE statements are held to the wire by `tests/all/theme_scope_classes.rs` and `tests/all/read_and_delete_scope_classes.rs::every_stated_copy_of_the_miss_rule_is_the_rule_the_wire_answers`, neither of which reads `src/ops/get_codegen_job.rs`.

## Steps to Reproduce

1. Open `services/service-com-amazonaws-amplifyuibuilder-amplifyuibuilder/src/ops/get_component.rs` and read the summary at lines 4-9: it states both refusal classes with their statuses and names `GetCodegenJob` as telling the same two apart.
2. Open `src/ops/get_codegen_job.rs` and read lines 3-8, the whole module summary down to the first `##` heading: it states neither `InvalidParameterException`/400 nor `ResourceNotFoundException`/404, although the handler at lines 174-181 answers both.
3. Open `tests/all/theme_scope_classes.rs:557-565` and read the census's inclusion rule, then its 16 entries (lines 565-623): `get_theme.rs`, `get_form.rs` and `get_component.rs` are listed; `get_codegen_job.rs` is not.
4. Open `tests/all/read_and_delete_scope_classes.rs:565-569` and `:154`: the census claims to hold the module doc of the read handler of each triple-addressed kind, but `Kind::ALL` has only three variants, so `stated_copies_cover_every_kind` never asks for the codegen-job reader.
5. Conclude: `GetCodegenJob`'s stated contract for an id it cannot resolve is empty, and no suite of this crate holds it to the two classes the handler answers.
