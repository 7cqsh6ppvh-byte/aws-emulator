Issue-Severity: LOW
Issue-Gap-Class: wrong-behavior
Issue-Commit: e97df056800f4bf10d7ae9c63ef6f09e500fc4bd

# GetGroupId's external-id lookup resolves through hash-map iteration order, while its GetUserId sibling deliberately makes the identical lookup deterministic

_Filed: 2026-12-02T00:08:40Z_
_Operation: GetGroupId | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `e97df056800f4bf10d7ae9c63ef6f09e500fc4bd`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`GetGroupId` and `GetUserId` take the same modelled `AlternateIdentifier` union and both resolve its `ExternalId` variant by scanning the store's records, because neither external-id pair is an indexed uniqueness claim in this crate. `GetUserId` guards that scan: it picks the earliest-created match with ties broken by `UserId` (`earliest_user`), and its own doc says why — so that a store holding two matches "answers the same user on every call instead of following the hash map's iteration order". `GetGroupId` calls `IdentityStoreData::group_by_external_id`, which is a bare `self.groups.values().find(..)` over a `HashMap`, so the group it answers for two matching records is whichever the hash map happens to yield first and can differ between calls in one process. The two helpers also state contradictory premises about the same situation: the state helper asserts that "An external id pair identifies at most one resource, so the scan's answer does not depend on the order the groups are walked in", while the user-side sibling is written precisely for "a store that does hold two matches". Nothing in this crate enforces the uniqueness the state helper assumes — there is no external-id index and no conflict check — so the assumption is not maintained anywhere. The crate already owns the ordering this lookup needs (`IdentityStoreData::groups_in_order`, creation time then `GroupId`), so the deterministic choice is a helper this crate has and this path does not call. Latent today, because no modelled operation of this slice writes a resource's `ExternalIds` (both record docs say so), so the non-deterministic branch is reached only once a provisioning path stores one — which both helpers are explicitly written to be ready for.

## Evidence

The sibling that normalises, and its stated reason:
`services/service-com-amazonaws-identitystore-awsidentitystore/src/ops/get_user_id.rs:275-279` — "The other two are not indexed uniqueness claims in this slice, so they scan and take the EARLIEST-created match (ties broken by `UserId`): a store that does hold two matches answers the same user on every call instead of following the hash map's iteration order."
`src/ops/get_user_id.rs:298-302` — `Self::ExternalId(issuer, id) => earliest_user(store.users.values().filter(|user| { user.external_ids.iter().any(|external| external.issuer == *issuer && external.id == *id) })),`
`src/ops/get_user_id.rs:328-336` — "fn earliest_user<'store>(... ) -> Option<&'store crate::state::User> { candidates.min_by(|left, right| { left.created_at.cmp(&right.created_at).then_with(|| left.user_id.cmp(&right.user_id)) }) }"

The path that skips it:
`src/ops/get_group_id.rs:267-270` — `match *self { Self::ExternalId { issuer, id } => store.group_by_external_id(issuer, id), Self::DisplayName(display_name) => store.group_by_display_name(display_name), }`
`src/state.rs:687-694` — "pub fn group_by_external_id(&self, issuer: &str, id: &str) -> Option<&Group> { self.groups.values().find(|group| { group.external_ids.iter().any(|external| external.issuer == issuer && external.id == id) }) }"

The two contradictory premises, both in this crate:
`src/state.rs:681-683` — "An external id pair identifies at most one resource, so the scan's answer does not depend on the order the groups are walked in."
vs `src/ops/get_user_id.rs:277-279` — "a store that does hold two matches answers the same user on every call instead of following the hash map's iteration order".

The ordering helper this crate already has and this path does not use:
`src/state.rs:819-827` — "pub fn groups_in_order(&self) -> Vec<&Group> { ... groups.sort_by(|left, right| { left.created_at.cmp(&right.created_at).then_with(|| left.group_id.cmp(&right.group_id)) }); ..."

Why it is latent (both records document the same thing):
`src/state.rs:285-287` — "External ids are set by an identity provider's provisioning, which no modelled operation of this slice performs, so this stays empty until one does."
`src/state.rs:407` — "Empty for the same reason as [`User::external_ids`]."

No test in `tests/all/get_group_id.rs` or `tests/all/get_user_id.rs` pins a reason for the asymmetry; the group suite exercises the `displayName` unique-attribute path, which is index-backed.

## Steps to Reproduce

1. Read `src/ops/get_user_id.rs:275-279` and `:328-336`: the external-id scan for users is reduced to the earliest-created match so the answer does not depend on hash-map order.
2. Read `src/ops/get_group_id.rs:267-270` and the helper it calls, `src/state.rs:687-694`: the external-id scan for groups is a bare `HashMap::values().find(..)` with no ordering.
3. Compare the two stated premises — `src/state.rs:681-683` ("identifies at most one resource, so the scan's answer does not depend on the order") against `src/ops/get_user_id.rs:277-279` ("a store that does hold two matches") — and observe the crate holds no external-id index or conflict check that would make the first premise true.
4. Observe `src/state.rs:819-827` already provides `groups_in_order` (creation time, then `GroupId`), the deterministic order this lookup would need, and that `group_by_external_id` does not use it.
