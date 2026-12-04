Issue-Severity: LOW
Issue-Gap-Class: wrong-behavior
Issue-Commit: 3a1b86733997b4d4772a92ec94e1cfba82607b3e

# UpdateIdentityStore registers an identity-store record, breaking the crate's stated invariant that only a create adds one

_Filed: 2026-11-30T19:35:12Z_
_Operation: UpdateIdentityStore | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `3a1b86733997b4d4772a92ec94e1cfba82607b3e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`crate::state` documents one invariant about the `stores` map twice, in the field doc and on the registration helper itself: an entry is added by a CREATE and by nothing else, so an entry exists only where a resource was created. `UpdateIdentityStore` breaks it — it takes the state lock and calls `register_store_mut`, so an update of the network configuration materialises a permanent record for an identity store in which nothing was ever created.

The record is observable: while IAM Identity Center has answered nothing about the account, `ListIdentityStores` reports exactly the stores this emulator holds a record of (`state.recorded_store_keys()`), so a store that only ever received an `UpdateIdentityStore` is thereafter reported by the listing even though no resource was created in it — the case the field doc says cannot arise. The same entry also occupies one of the record slots the same doc says the map is bounded by, which is counted against the later creates that the doc says are the only writes that may add one.

The two sides disagree about which writes may register a store; one of them has to move. `UpdateIdentityStore`'s own comment acknowledges that it takes the create path ("the same registration a create of a resource in the store goes through"), while the helper it calls says it is reached only by "a write that STORES A NEW RESOURCE".

## Evidence

The invariant, stated on the field — services/service-com-amazonaws-identitystore-awsidentitystore/src/state.rs:843-854:
```rust
    /// An entry is a store something has written to, not the set of stores that exist:
    /// WHICH identity stores exist is IAM Identity Center's answer ([`addressed_store_key`]),
    /// and an entry here appears the first time a resource is CREATED in one
    /// ([`ComAmazonawsIdentitystoreAwsidentitystoreState::register_store_mut`]).
    /// A store with no entry holds nothing, which is what a read of it reports.
    ///
    /// The map is BOUNDED on both axes: an entry is added only by
    /// [`ComAmazonawsIdentitystoreAwsidentitystoreState::register_store_mut`] (a create,
    /// never a read, an update or a delete) and never past [`MAX_IDENTITY_STORES`], while
```
and restated on the helper — src/state.rs:939-948:
```rust
    /// [`Self::resolve_store`] for a write that STORES A NEW RESOURCE: the store's
    /// record, registered on first use.
    ///
    /// A create has to persist into the store it names, so the record is materialised
    /// here rather than left to a later call — registering it is how the first
    /// `CreateUser`/`CreateGroup` addressed to a store this account has becomes readable.
    /// This is the ONLY path that adds an entry, which is what bounds the map: an entry
    /// appears only where a resource was created, and never past
    /// [`MAX_IDENTITY_STORES`]
```
The update that adds one anyway — src/ops/update_identity_store.rs:188-197:
```rust
        let mut state = state.lock();
        // A configuration has to OUTLIVE the request that set it, so the store's record is
        // materialised here — the same registration a create of a resource in the store
        // goes through, with the same single refusal: one more store record than this
        // emulator holds.
        let store = state.register_store_mut(&store_key).map_err(|quota| {
            UpdateIdentityStoreErrorModeled::InternalServerException(
                crate::state::store_record_unavailable(quota),
            )
        })?;
```
Why the extra entry is observable — src/ops/list_identity_stores.rs:176-178:
```rust
        let store_keys = crate::state::stores_in_listing_order(
            account_stores.unwrap_or_else(|| state.recorded_store_keys()),
        );
```
with src/state.rs:985-987:
```rust
    pub fn recorded_store_keys(&self) -> Vec<String> {
        self.stores.keys().cloned().collect()
    }
```
Test coverage: the identity-store listing suite builds the stores it expects by CREATING a resource in each one (tests/all/identity_store_lifecycle.rs:1950-1958 — "`ListIdentityStores` reports the stores this emulator holds a record of, so two more stores are written to" followed by `create_group(&router, &store, ...)`), and `grep -n 'ListIdentityStores\|UpdateIdentityStore' tests/all/*.rs` shows no suite that pins what the listing reports after an `UpdateIdentityStore` — so nothing pins the registering-on-update behaviour either way.

## Steps to Reproduce

1. Boot the emulator with this service mounted and no IAM Identity Center instance recorded, so `account_identity_store_keys` answers nothing and every well-formed IdentityStoreId resolves.
2. POST / with `X-Amz-Target: AWSIdentityStore.ListIdentityStores` and body `{}` → the listing reports only the seeded store `d-9067f3a1c2`.
3. POST / with `X-Amz-Target: AWSIdentityStore.UpdateIdentityStore` and body `{"IdentityStoreId":"d-00000000a1","NetworkConfiguration":{"VpceAccessRequired":false}}` → 200. No user, group or membership was ever created in `d-00000000a1`.
4. POST / with `X-Amz-Target: AWSIdentityStore.ListIdentityStores` and body `{}` again → `d-00000000a1` is now reported, i.e. the `stores` map holds an entry for a store in which no resource was created, which src/state.rs:845-854 states cannot happen ("an entry here appears the first time a resource is CREATED in one" / "a create, never a read, an update or a delete").
