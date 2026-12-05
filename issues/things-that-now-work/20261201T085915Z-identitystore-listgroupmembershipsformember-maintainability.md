Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: 222e0aa519229c19c689dd395c29c8a335eed9ec

# The by-member membership-index walk exists twice: IdentityStoreData::groups_of_member and the inline walk in ListGroupMembershipsForMember

_Filed: 2026-12-01T08:59:15Z_
_Operation: ListGroupMembershipsForMember | Class: maintainability_

> _Note: this issue was identified against the code base at commit `222e0aa519229c19c689dd395c29c8a335eed9ec`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`IdentityStoreData::groups_of_member` in the state module implements the walk from the store's by-member index into the membership records (`memberships_by_member.get(key)` -> `memberships.get(id)`), and its doc names `ListGroupMembershipsForMember` and `IsMemberInGroups` as the readers it exists for. Neither handler calls it: `ListGroupMembershipsForMember` re-implements the same two-index traversal inline, and `IsMemberInGroups` goes through `membership_of` (the by-GROUP index) instead. `grep -rn 'groups_of_member' services/service-com-amazonaws-identitystore-awsidentitystore` matches only the definition, so the helper has no call site and no test exercises it.

So the one computation "the membership records this store holds for this member" is written twice in this crate's own code, and one of the two copies is already drifting: its doc asserts a consumer relationship that does not exist, and nothing would catch it if the index layout (`memberships_by_member` holding ids in insertion order, pruned by `remove_membership`) changed under it. Collapsing the two — either by deleting the unreferenced helper or by moving the handler's traversal into the state module beside the indexes it reads — leaves every response and every existing test unchanged, since the unreferenced copy contributes to no response today.

## Evidence

Copy 1 — the state module's helper, documented as the one for these two operations, services/service-com-amazonaws-identitystore-awsidentitystore/src/state.rs:841-854:
```rust
    /// The member side of a membership as a SET of groups, for a reader asking which groups
    /// a user belongs to rather than for the membership records themselves
    /// (`ListGroupMembershipsForMember` is that reader's paged form, and
    /// `IsMemberInGroups` the one-group question): the two membership indexes this walks
    /// are this store's own, so a reader outside it does not depend on their layout.
    pub fn groups_of_member(&self, member_id: &str) -> BTreeSet<String> {
        self.memberships_by_member
            .get(&resource_key(member_id))
            .into_iter()
            .flatten()
            .filter_map(|membership_id| self.memberships.get(membership_id))
            .map(|membership| resource_key(&membership.group_id))
            .collect()
    }
```

Copy 2 — the same traversal written out in the handler the doc above names, services/service-com-amazonaws-identitystore-awsidentitystore/src/ops/list_group_memberships_for_member.rs:205-217:
```rust
        // The memberships naming this member, in the order they were created: the
        // store's by-member index (`memberships_by_member`) already holds their ids in
        // insertion order, which is what makes this listing — and therefore its
        // pagination — deterministic.
        let memberships: Vec<&crate::state::GroupMembershipRecord> = store
            .memberships_by_member
            .get(&member_key)
            .map(|ids| {
                ids.iter()
                    .filter_map(|id| store.memberships.get(id))
                    .collect()
            })
            .unwrap_or_default();
```

The other named reader does not use it either — services/service-com-amazonaws-identitystore-awsidentitystore/src/ops/is_member_in_groups.rs:201 goes through the by-group index instead:
```rust
                    membership_exists: store.membership_of(&group_key, &member_key).is_some(),
```

Proof the helper has no call site: `grep -rn 'groups_of_member' services/service-com-amazonaws-identitystore-awsidentitystore` returns only `src/state.rs:846` (the definition) — no handler and no test names it.

Tests that cover the surviving copy, so a collapse is verifiable without changing any expectation:
- services/service-com-amazonaws-identitystore-awsidentitystore/tests/all/list_group_memberships_for_member.rs:143 `a_members_listing_reports_its_memberships_in_creation_order`, :205 `a_member_id_is_also_accepted_as_the_users_arn`, :260 `deleting_a_membership_removes_it_from_the_members_listing`, :297 `a_member_this_identity_store_does_not_hold_is_reported_as_not_found`, :357 `a_page_request_outside_what_the_service_issued_or_models_is_refused`
- services/service-com-amazonaws-identitystore-awsidentitystore/tests/all/is_member_in_groups.rs:153 `every_requested_group_gets_its_own_answer_in_request_order`, :282 `a_check_follows_the_stored_memberships_and_changes_nothing`

## Steps to Reproduce

1. Run `grep -rn 'groups_of_member' services/service-com-amazonaws-identitystore-awsidentitystore` — the only match is the definition at src/state.rs:846; no handler or test calls it.
2. Read src/state.rs:841-854 — the doc says the helper exists for `ListGroupMembershipsForMember` ("that reader's paged form") and `IsMemberInGroups`.
3. Read src/ops/list_group_memberships_for_member.rs:205-217 — the handler walks `store.memberships_by_member` and `store.memberships` itself instead of calling the helper.
4. Read src/ops/is_member_in_groups.rs:201 — the other named reader uses `membership_of` (the by-group index), not the helper.
5. Conclude: the by-member index traversal is implemented twice, and the copy in the state module is unreferenced and unexercised, so the two can drift apart silently.
