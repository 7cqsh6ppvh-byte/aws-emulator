Issue-Severity: LOW
Issue-Gap-Class: wrong-behavior
Issue-Commit: f5a1e3a816278b43aa4a86c65c675adf816a3cd2

# The client-token map's doc names only the component and form quotas as bounding it, while the theme quota's own doc states the same condition for the theme token map

_Filed: 2026-12-06T08:21:13Z_
_Operation: DeleteTheme | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `f5a1e3a816278b43aa4a86c65c675adf816a3cd2`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`ClientTokens` is the one shape every stored kind of this crate holds its `clientToken` mapping in — the component, the form, the theme and the codegen job each keep one — and its doc closes with a census of the quotas that bound it: "the condition [`COMPONENT_QUOTA`] and [`FORM_QUOTA`] bound the store under". The theme is missing from that census, even though `THEME_QUOTA`'s own doc in the same file states exactly that condition for the theme's token map, and even though `DeleteTheme` releases those tokens through the very `ClientTokens::release` the sentence is about.

The census is the cross-reference a reader follows to find which bounds depend on the release rule; a kind absent from it reads as a kind whose token map is NOT bounded by a quota, which is the opposite of what that kind's quota says. This is the same shape of defect as the already-fixed cursor-counter census ("The page-cursor counter's own doc names only components and themes, while form and codegen-job creates draw their cursors from it too"): one doc enumerates the kinds a shared rule serves and the enumeration is short, so the two sides of the crate disagree about which kinds the rule covers.

## Evidence

The census, `services/service-com-amazonaws-amplifyuibuilder-amplifyuibuilder/src/state.rs:360-369`:
```rust
/// Which record each `clientToken` of one stored kind named, within the app
/// environment the create that carried it addressed.
///
/// The one place the idempotency-token rule lives, in the one shape every stored
/// kind of this service holds it in: a `clientToken` names the record it created,
/// scoped to the (appId, environmentName) the create addressed; a retry reports
/// that record ([`Self::replayed`]); and the mapping is forgotten when the record
/// is removed ([`Self::release`]), so a token map cannot outlive the records its
/// entries name — the condition [`COMPONENT_QUOTA`] and [`FORM_QUOTA`] bound the
/// store under.
```

The other side, in the same file, `src/state.rs:208-216`:
```rust
/// How many themes the store holds before `CreateTheme` refuses with the
/// modelled `ServiceQuotaExceededException`.
///
/// Amplify UI Builder publishes no theme quota this emulator can quote, so this
/// is the emulator's OWN bound on the store rather than a claim about any
/// account's limit. It is set far above any workflow an emulator serves, and it
/// is what stops the theme state — the records and the client tokens that name
/// them — growing without end.
pub const THEME_QUOTA: usize = 1_000;
```

The theme really does hold one of these maps and really does release it on delete — `src/state.rs:1275-1294`:
```rust
    /// Remove the theme `id` names, and forget every client token that named it
    /// so the token map cannot outlive the record — the same way
    /// [`...::remove_component`]
    /// releases a component.
    pub fn remove_theme(
...
        self.theme_tokens.release(&key, id);
```
and `ClientTokens::release`'s own doc (`src/state.rs:408-410`) states the rule for all of them: "Every remove of every kind releases its tokens through here." `DeleteTheme`'s handler is what reaches it: `src/ops/delete_theme.rs:176-179` `store.remove_theme(&input.app_id, &input.environment_name, &input.id)`.

Coverage: `tests/all/client_token_bookkeeping.rs` exercises the replay/remember/release rule per kind and `tests/all/theme_deletion.rs` the theme delete, so both sides are exercised; nothing pins the census sentence.

## Steps to Reproduce

1. Open services/service-com-amazonaws-amplifyuibuilder-amplifyuibuilder/src/state.rs at line 360 and read `ClientTokens`' doc, ending "— the condition [`COMPONENT_QUOTA`] and [`FORM_QUOTA`] bound the store under."
2. Read `THEME_QUOTA` in the same file (lines 208-216): "it is what stops the theme state — the records and the client tokens that name them — growing without end."
3. Confirm the theme holds one of these maps and releases it on delete: `theme_tokens` on the state struct (around line 801) and `self.theme_tokens.release(&key, id)` in `remove_theme` (line 1292), reached from src/ops/delete_theme.rs:176.
4. The `ClientTokens` census names two of the three kinds whose quota docs state that condition, so the two docs disagree about which kinds the release rule bounds.
