Issue-Severity: LOW
Issue-Gap-Class: wrong-behavior
Issue-Commit: 78fcc9831b30c64611db1211fe3b769a3a9627de

# The emulator-store-bound suite drops CreateComponent from the two create rules its own prose states for all three creates

_Filed: 2026-12-04T04:05:24Z_
_Operation: CreateComponent | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `78fcc9831b30c64611db1211fe3b769a3a9627de`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`tests/all/emulator_store_bound_refusals.rs` states its coverage rule for THREE creates — its module doc names `CreateComponent`, `CreateForm` and `CreateTheme` explicitly, and its `SITES` table carries a `Bounded::Component` row — but two of its three tests silently drop the component create:

1. `still_admitted_at_bound` is documented as "The request a store AT its bound still admits, where the operation has one ... a create reached under a `clientToken` the store already holds reports the record that token made instead of minting a second one", yet its match arm groups `Bounded::Component` with `Bounded::TokenExchange | Bounded::CodegenJob` — the two sites the same doc says have NO such request because they "always add a record". `CreateComponent` is a create and DOES have such a request: its handler replays the `clientToken` BEFORE the quota check, in exactly the order `CreateForm` and `CreateTheme` do.

2. `a_create_refused_for_the_bound_stores_nothing` opens with "The two creates whose store the emulator bounds on its own account" and iterates only `Bounded::Form` and `Bounded::Theme`. There are three such creates — the suite's own `SITES` table and module doc say so — and the component store is bounded independently (`COMPONENT_QUOTA`), so "a refused create stores nothing" and "a retry under a held clientToken still reports the record that token made" are never driven for `CreateComponent`.

The root of the omission is the local harness: `create_component` is the only one of the three create helpers that takes no `client_token` parameter at all, so `fill_to_bound` fills the component store with no tokens and there is no held token to retry under. The comment above `with_token` then compounds the drift by saying "`clientToken` is bound `@httpQuery` on BOTH creates", where the model binds it `@httpQuery(clientToken)` on all three.

Consequence: the component store — the primary resource's store, and the first of the three to be bounded — is the one create whose at-the-bound idempotent-retry behaviour and whose "a refused create stores nothing" guarantee no test pins. A regression that made `CreateComponent` check `COMPONENT_QUOTA` before the replay (so a retried create at the bound answered 402 instead of reporting the component the token made), or that let a refused create leave a partial record, would leave this suite green while the identical regression in `CreateForm` or `CreateTheme` would fail it.

## Evidence

The suite's stated rule names all three creates — `tests/all/emulator_store_bound_refusals.rs:14` and `:23-25`:
```rust
//! The rows span every store this emulator bounds on its own account, and so both sides
//! of the rule:
...
//! * `CreateComponent`, `CreateForm` and `CreateTheme` each declare
//!   `ServiceQuotaExceededException` (402) and refuse with that — one row per store, since
//!   the component, form and theme stores are bounded independently of one another.
```

and its table carries the component row — `tests/all/emulator_store_bound_refusals.rs:101` and `:126-131`:
```rust
const SITES: [Site; 7] = [
...
    Site {
        operation: "CreateComponent",
        store: Bounded::Component,
        refusal: 402,
        bound: COMPONENT_QUOTA,
    },
```

Side 1 of the contradiction — `tests/all/emulator_store_bound_refusals.rs:549-552` (the doc) against `:574` (the code under it):
```rust
/// The request a store AT its bound still admits, where the operation has one: a write
/// that grows nothing. An exchange and a start always add a record, so there is none for
/// those; a create reached under a `clientToken` the store already holds reports the record
/// that token made instead of minting a second one.
async fn still_admitted_at_bound(
```
```rust
        Bounded::TokenExchange | Bounded::CodegenJob | Bounded::Component => None,
```
while the two sibling creates ARE driven, `:566-573`:
```rust
        Bounded::Form => Some((
            "a retry of a create under a clientToken the store already holds",
            create_form(router, APP_ID, ENVIRONMENT, "Form0", Some(&create_token(0))).await,
        )),
        Bounded::Theme => Some((
            "a retry of a create under a clientToken the store already holds",
            create_theme(router, APP_ID, ENVIRONMENT, "Theme0", Some(&create_token(0))).await,
        )),
```

Side 2 — `tests/all/emulator_store_bound_refusals.rs:668-674`:
```rust
async fn a_create_refused_for_the_bound_stores_nothing() {
    // The two creates whose store the emulator bounds on its own account, each with the
    // collection its records are read back from and the name the row's first record holds.
    for (store, collection, held) in [
        (Bounded::Form, "forms", "Form0"),
        (Bounded::Theme, "themes", "Theme0"),
    ] {
```

The handler side proves `CreateComponent` has the very behaviour the omitted rows would pin — replay BEFORE the quota check, `src/ops/create_component.rs:225-233` then `:238`:
```rust
        if let Some(replayed) = input
            .client_token
            .as_deref()
            .and_then(|token| store.replayed_component(&key, token))
        {
            return Ok(CreateComponentOutput {
                entity: Some(replayed.to_component()),
            });
        }
...
        if store.total_components() >= crate::state::COMPONENT_QUOTA {
```
identical in order to `src/ops/create_form.rs:195-203` / `:208` (`store.replayed_form(...)` then `if store.total_forms() >= crate::state::FORM_QUOTA`) and `src/ops/create_theme.rs:184-192` / `:197` (`store.replayed_theme(...)` then `if store.total_themes() >= crate::state::THEME_QUOTA`).

The harness asymmetry that caused it — `tests/all/emulator_store_bound_refusals.rs:280-285` (no `client_token` parameter):
```rust
async fn create_component(
    router: &MultiServiceRouter,
    app_id: &str,
    environment: &str,
    name: &str,
) -> Answer {
```
against `:309-315` and `:339-345`, which both take `client_token: Option<&str>`; and `fill_to_bound` at `:402-404` fills the component store with no token:
```rust
            Bounded::Component => {
                create_component(router, APP_ID, ENVIRONMENT, &format!("Component{index}")).await
            }
```
while `:405-413` passes `Some(&create_token(index))` for the form. The comment at `:354-355` restates the drift: "`clientToken` is bound `@httpQuery` on both creates, so a row that drives the idempotent retry hangs it off the collection URI" — the model binds it on three (`OPERATIONS.md:106`: `clientToken` (string, @idempotencyToken, @httpQuery(clientToken)) for CreateComponent).

Test coverage today: `an_emulator_store_bound_is_refused_with_a_status_the_operation_declares` (`:583`) does iterate all seven `SITES`, so the 402 refusal itself IS pinned for CreateComponent; the two rules above are the ones with no component row.

## Steps to Reproduce

1. Open services/service-com-amazonaws-amplifyuibuilder-amplifyuibuilder/tests/all/emulator_store_bound_refusals.rs and read the module doc at lines 14 and 23-25: the rows are said to span every store the emulator bounds, and `CreateComponent`, `CreateForm` and `CreateTheme` are named as three independently bounded create stores.
2. Read `SITES` at lines 101-144 and confirm it holds a `CreateComponent` / `Bounded::Component` / `COMPONENT_QUOTA` row alongside the form and theme rows.
3. Read `still_admitted_at_bound`'s doc at lines 549-552 ('a create reached under a `clientToken` the store already holds reports the record that token made') and then its match at line 574: `Bounded::Component` is grouped with `Bounded::TokenExchange | Bounded::CodegenJob => None`, the two sites the same doc says have no such request, while lines 566-573 drive the form and theme creates.
4. Read `a_create_refused_for_the_bound_stores_nothing` at lines 668-674: the comment says 'The two creates whose store the emulator bounds on its own account' and the loop carries only `Bounded::Form` and `Bounded::Theme`.
5. Read src/ops/create_component.rs:225-233 and :238 and compare with src/ops/create_form.rs:195-203/:208 and src/ops/create_theme.rs:184-192/:197: all three creates replay the `clientToken` before the quota check, so CreateComponent does have an at-the-bound request that grows nothing and does have a refused-create-stores-nothing guarantee.
6. Read the local helper `create_component` at lines 280-285 (no `client_token` parameter) against `create_form` at :309-315 and `create_theme` at :339-345, and `fill_to_bound` at :402-413: the component store is filled without client tokens, so no held token exists to retry under — and the comment at :354-355 says `clientToken` is bound on 'both creates' where the model binds it on three (OPERATIONS.md:106).
7. Observe that a change making CreateComponent test `COMPONENT_QUOTA` before `replayed_component` — so a retry under a held clientToken at the bound answers 402 instead of the stored component — leaves this suite green, while the same change in CreateForm or CreateTheme fails it.
