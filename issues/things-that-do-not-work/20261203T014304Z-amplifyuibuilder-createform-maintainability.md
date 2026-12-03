Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: 10c324f4b5ee875226e4e7bda22f944fc9219893

# The clientToken replay/remember/release rule is written out once per stored kind instead of once over the store's one collection shape

_Filed: 2026-12-03T01:43:04Z_
_Operation: CreateForm | Class: maintainability_

> _Note: this issue was identified against the code base at commit `10c324f4b5ee875226e4e7bda22f944fc9219893`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

This crate holds one idempotency-token rule — "a `clientToken` names the record it created, scoped to the (appId, environmentName) the create addressed; a retry reports that record; the mapping is forgotten when the record is removed, so the token map cannot outlive the record" — and implements it FOUR times in `src/state.rs`, once per stored kind (component, form, theme, codegen job): four identical `*_tokens.get(&(key.clone(), token.to_string()))?` + per-kind record lookups, four identical `*_tokens.insert((key, token), id)` writers, and three byte-identical `retain(|(token_key, _), token_id| !(*token_key == key && token_id == id))` release predicates in `remove_component` / `remove_form` / `remove_theme`. The copies can drift: a fifth kind, or a change to the key shape or to the release predicate, has to be made in three or four places, and a kind whose copy is forgotten silently keeps a token map that outlives its records (exactly what `COMPONENT_QUOTA`'s and `FORM_QUOTA`'s own docs promise cannot happen).

The crate has already factored every other per-kind rule of this same shape into ONE generic helper parameterised by "which collection to search and where the record carries its id/name" — `record_named`, `classify_id_miss`, `mint_unused_id`, `page_of`/`PagedRecord`. The token bookkeeping is the one remaining per-kind rule not factored that way. A single generic helper over the `HashMap<(EnvironmentKey, String), String>` token map plus a record-collection accessor would leave every response and every existing test unchanged: no status, body, message or stored value moves, because the lookups, the insert and the retain predicate are already identical.

## Evidence

Copy 1 — component, `services/service-com-amazonaws-amplifyuibuilder-amplifyuibuilder/src/state.rs:856-866`:
```rust
    pub fn replayed_component(&self, key: &EnvironmentKey, token: &str) -> Option<&StoredComponent> {
        let id = self
            .component_tokens
            .get(&(key.clone(), token.to_string()))?;
        self.component(&key.0, &key.1, id)
    }
    /// Remember that `token` created the component `id` in that app environment.
    pub fn remember_token(&mut self, key: EnvironmentKey, token: String, id: String) {
        self.component_tokens.insert((key, token), id);
    }
```
and its release, `src/state.rs:849-850`:
```rust
        self.component_tokens
            .retain(|(token_key, _), token_id| !(*token_key == key && token_id == id));
```

Copy 2 — form, `src/state.rs:982-990`:
```rust
    pub fn replayed_form(&self, key: &EnvironmentKey, token: &str) -> Option<&StoredForm> {
        let id = self.form_tokens.get(&(key.clone(), token.to_string()))?;
        self.form(&key.0, &key.1, id)
    }
    /// Remember that `token` created the form `id` in that app environment.
    pub fn remember_form_token(&mut self, key: EnvironmentKey, token: String, id: String) {
        self.form_tokens.insert((key, token), id);
    }
```
and its release, `src/state.rs:1019-1020`:
```rust
        self.form_tokens
            .retain(|(token_key, _), token_id| !(*token_key == key && token_id == id));
```

Copy 3 — theme, `src/state.rs:1235-1243` (`replayed_theme` / `remember_theme_token`) and its release, `src/state.rs:1228-1229`:
```rust
        self.theme_tokens
            .retain(|(token_key, _), token_id| !(*token_key == key && token_id == id));
```

Copy 4 — codegen job, `src/state.rs:1127-1141`:
```rust
        let id = self
            .codegen_job_tokens
            .get(&(key.clone(), token.to_string()))?;
        self.codegen_job(&key.0, &key.1, id)
...
        self.codegen_job_tokens.insert((key, token), id);
```

The crate's own stated convention for exactly this shape, `src/state.rs:1424-1431` (doc of `mint_unused_id`):
```text
    /// The one place the minting rule lives: every resource of this service that
    /// is addressed by (appId, environmentName, id) mints its id the same way, so
    /// the per-kind methods above ([`Self::mint_component_id`] and its
    /// counterparts) differ only in which collection they search and where the
    /// record carries its id — the same shape [`classify_id_miss`] and
    /// [`record_named`] factor the two sibling rules into.
```
and `src/state.rs:1569-1573` (doc of `record_named`): "The one place the name-conflict lookup lives ... the per-kind methods above ... differ only in which collection they search and where the record carries its name."

Call sites that must keep answering identically: `src/ops/create_form.rs:195-203` (`store.replayed_form(&key, token)`) and `:265-267` (`store.remember_form_token(...)`); `src/ops/create_component.rs:225-233`, `:298-300`; `src/ops/create_theme.rs:184-192`, `:250-252`; `src/ops/start_codegen_job.rs:182-190`, `:240-242`.

Existing tests that pin the behaviour (all must stay green and unchanged): `tests/all/form_lifecycle.rs:429` ("`clientToken` is an `@idempotencyToken`: the same token always names the form it first …"), `tests/all/component_lifecycle.rs:458`, `tests/all/theme_lifecycle.rs:472`, `tests/all/codegen_job_lifecycle.rs:613`, `tests/all/form_delete.rs:654` (`a_client_token_is_released_with_the_form_it_created`), `tests/all/theme_deletion.rs:416` (`deleting_a_theme_releases_the_client_token_that_created_it`), `tests/all/resource_name_uniqueness.rs:508-552`, `tests/all/emulator_store_bound_refusals.rs:551-571`.

## Steps to Reproduce

1. Open services/service-com-amazonaws-amplifyuibuilder-amplifyuibuilder/src/state.rs and read `replayed_component`/`remember_token` (lines 856-866), `replayed_form`/`remember_form_token` (982-990), `replayed_theme`/`remember_theme_token` (1235-1243) and `replayed_codegen_job`/`remember_codegen_job_token` (1127-1141): four copies of one lookup and one insert, differing only in which token map and which record collection they touch.
2. Read the release side in `remove_component` (849-850), `remove_form` (1019-1020) and `remove_theme` (1228-1229): the same `retain` predicate three times, byte for byte.
3. Compare with the doc of `mint_unused_id` (1424-1431) and of `record_named` (1569-1573), which state that every per-kind rule of this store is factored into ONE helper that differs only in "which collection they search and where the record carries its id".
4. Observe that changing the token-key shape or the release predicate today requires editing three or four sites, and that a kind whose release copy is omitted keeps token entries that outlive their records — the condition COMPONENT_QUOTA's doc (state.rs:137-139) and FORM_QUOTA's doc (state.rs:190-192) say cannot occur.
