Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: 09186d3293151cd634f4407b201881fa6ccfef8e

# The remove-record-and-release-its-tokens routine is written out once per stored kind instead of once over the store's one collection shape

_Filed: 2026-12-06T02:15:29Z_
_Operation: DeleteComponent | Class: maintainability_

> _Note: this issue was identified against the code base at commit `09186d3293151cd634f4407b201881fa6ccfef8e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The store removes a record of a (appId, environmentName)-keyed collection in five steps — build the environment key, find the record's position by id, remove it, drop the collection entry when it became empty, and release that kind's `clientToken` mappings for the removed id. That five-step routine is written out THREE times, once per deletable kind (`remove_component`, `remove_form`, `remove_theme`), differing only in which collection is searched and which `ClientTokens` map is released. The three copies can drift: a copy that forgets the empty-entry prune or the `release` call would leave the store holding an entry nothing can reach or a token map naming a record the store no longer holds — exactly the invariant the crate's quota docs rely on.

This crate has already factored its other sibling per-kind rules into one place and says so in the state module (the miss classification, the name lookup, the id mint and the whole `clientToken` bookkeeping each live once, generic over `HashMap<EnvironmentKey, Vec<T>>` plus an id accessor). The remove path is the remaining per-kind rule that is not factored, and it is the one that both mutates the collection map and calls into the factored token map.

The fix is a pure refactor: one generic remove helper (the same shape `mint_unused_id` and `classify_id_miss` already take — the collection accessor plus `record_id`) that the three per-kind methods delegate to. Every response and every existing test stays byte-for-byte unchanged.

## Evidence

Three copies of the same routine in this crate's own state module:

`services/service-com-amazonaws-amplifyuibuilder-amplifyuibuilder/src/state.rs:904-921`:
```rust
    pub fn remove_component(
        &mut self, app_id: &str, environment_name: &str, id: &str,
    ) -> Option<StoredComponent> {
        let key = (app_id.to_string(), environment_name.to_string());
        let components = self.components.get_mut(&key)?;
        let index = components.iter().position(|component| component.id == id)?;
        let removed = components.remove(index);
        if components.is_empty() { self.components.remove(&key); }
        self.component_tokens.release(&key, id);
        Some(removed)
    }
```

`src/state.rs:1073-1088`:
```rust
    pub fn remove_form(
        &mut self, app_id: &str, environment_name: &str, id: &str,
    ) -> Option<StoredForm> {
        let key = (app_id.to_string(), environment_name.to_string());
        let forms = self.forms.get_mut(&key)?;
        let index = forms.iter().position(|form| form.id == id)?;
        let removed = forms.remove(index);
        if forms.is_empty() { self.forms.remove(&key); }
        self.form_tokens.release(&key, id);
        Some(removed)
    }
```

`src/state.rs:1279-1294`: `remove_theme` repeats the same five steps over `self.themes` / `self.theme_tokens`.

The crate states the factoring rule it follows for its other per-kind rules — `src/state.rs:1487-1494`:
"The one place the minting rule lives: every resource of this service that is addressed by (appId, environmentName, id) mints its id the same way, so the per-kind methods above ([`Self::mint_component_id`] and its counterparts) differ only in which collection they search and where the record carries its id — the same shape [`classify_id_miss`] and [`record_named`] factor the two sibling rules into."

The comment above each remove even points at the sibling copy rather than at a shared helper — `src/state.rs:1070-1072`: "and forget every client token that named it so the token map cannot outlive the record (the same bookkeeping [`Self::remove_component`] does)", and `src/state.rs:1275-1278`: "the same way [`...::remove_component`] releases a component".

Existing coverage that must stay unchanged: `tests/all/component_lifecycle.rs` (delete then re-read), `tests/all/form_delete.rs`, `tests/all/theme_deletion.rs`, and `tests/all/client_token_bookkeeping.rs`, whose rule 4 is "The mapping is released with the record: once the record a token named is deleted, that token mints a NEW record — and deleting one record releases only its own token, not a sibling's" (`tests/all/client_token_bookkeeping.rs:19-21`).

## Steps to Reproduce

1. Open services/service-com-amazonaws-amplifyuibuilder-amplifyuibuilder/src/state.rs and read `remove_component` (lines 904-921), `remove_form` (lines 1073-1088) and `remove_theme` (lines 1279-1294) side by side: the same five steps, differing only in the collection and the token map named.
2. Read the doc of `mint_unused_id` (lines 1483-1494) and of `ClientTokens` (lines 360-379): the crate states that every per-kind rule of this store lives once, generic over the collection accessor and the record's id accessor.
3. Note that no such single place exists for the remove path, so the prune-the-empty-entry step and the `release` step are each repeated three times and can drift independently.
4. Refactor the three methods onto one generic helper and re-run `tests/all/component_lifecycle.rs`, `form_delete.rs`, `theme_deletion.rs` and `client_token_bookkeeping.rs`: all must pass unchanged.
