Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: ce27716db548c44d204f324387b5ab57a1ba441f

# The stored-membership-to-modelled-shape rendering exists twice, against the state module's own stated rule

_Filed: 2026-12-07T06:14:51Z_
_Operation: DescribeGroupMembership | Class: maintainability_

> _Note: this issue was identified against the code base at commit `ce27716db548c44d204f324387b5ab57a1ba441f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`crate::state` states in its module header that it holds "the record-to-modelled-shape conversions … so the operation files agree on one implementation of each instead of carrying a copy apiece that can drift", and it provides exactly that conversion for a membership: `GroupMembershipRecord::to_group_membership`.

`ListGroupMemberships` and `ListGroupMembershipsForMember` call it. `DescribeGroupMembership` does not: its handler re-applies the identical per-member rules inline — the store's own `identity_store_id`, the record's `membership_id`/`membership_arn`/`group_id`, `modeled_member_id()` for the member union, `Some(DateTime::from(..))` on both timestamps, and the plain clone of `created_by`/`updated_by`. That is the copy apiece the header says must not exist: the same nine values rendered by the same rules in two places.

This is the remaining third copy of the pattern already filed and fixed for the other two resource kinds (issue `20261205T110551Z-identitystore-describeuser-maintainability`, "The stored-record-to-modelled-shape rendering exists twice for users and twice for groups"), which was resolved by rendering the record once through the shared conversion and mapping that one value into the operation's own output shape (`impl From<super::types::Group> for DescribeGroupOutput`, `impl From<super::types::User> for DescribeUserOutput`). Nothing equivalent exists for the membership.

The two copies produce identical bodies today — an existing test asserts that member by member — so this is a LOW, no-behaviour-change finding. The cost is drift: a change to how a stored membership renders (a new member on `GroupMembership`, or a rule like the empty-`Name` rule that had to be added at a user's rendering) has to be made in two places, and a change made in only one leaves `DescribeGroupMembership` and `ListGroupMemberships` reporting different views of the same stored record. The fix is to render the record once through the existing `to_group_membership` conversion and move that one value into `DescribeGroupMembershipOutput`, leaving every response byte and every existing test unchanged.

## Evidence

The rule the crate states for itself — services/service-com-amazonaws-identitystore-awsidentitystore/src/state.rs:5-11:
```rust
//! Besides the state struct itself this module holds the helpers the identity-store
//! handlers share — identifier resolution (every id member also accepts the
//! resource's ARN), ARN and id minting, the records the resources persist as, the
//! record-to-modelled-shape conversions, the list cursor codec and the modelled
//! failures — so the operation files agree on one implementation of each instead of
//! carrying a copy apiece that can drift.
```

Copy 1 — the shared conversion, services/service-com-amazonaws-identitystore-awsidentitystore/src/state.rs:653-666:
```rust
    /// This record as the modelled `GroupMembership` a list or describe reports.
    pub fn to_group_membership(&self, identity_store_id: &str) -> GroupMembership {
        GroupMembership {
            identity_store_id: identity_store_id.to_string(),
            membership_id: self.membership_id.clone(),
            membership_arn: self.membership_arn.clone(),
            group_id: Some(self.group_id.clone()),
            member_id: Some(self.modeled_member_id()),
            created_at: Some(::aws_smithy_types::DateTime::from(self.created_at)),
            updated_at: Some(::aws_smithy_types::DateTime::from(self.updated_at)),
            created_by: self.created_by.clone(),
            updated_by: self.updated_by.clone(),
        }
    }
```
Its own doc says it is what "a list or describe reports". The two listings call it — services/service-com-amazonaws-identitystore-awsidentitystore/src/ops/list_group_memberships.rs:209:
```rust
            |membership| membership.to_group_membership(&store.identity_store_id),
```
and services/service-com-amazonaws-identitystore-awsidentitystore/src/ops/list_group_memberships_for_member.rs:225:
```rust
            |membership| membership.to_group_membership(&store.identity_store_id),
```

Copy 2 — the same rules re-applied inline, services/service-com-amazonaws-identitystore-awsidentitystore/src/ops/describe_group_membership.rs:204-220:
```rust
        Ok(DescribeGroupMembershipOutput {
            identity_store_id: store.identity_store_id.clone(),
            membership_id: membership.membership_id.clone(),
            membership_arn: membership.membership_arn.clone(),
            group_id: membership.group_id.clone(),
            member_id: membership.modeled_member_id(),
            created_at: Some(::aws_smithy_types::DateTime::from(membership.created_at)),
            updated_at: Some(::aws_smithy_types::DateTime::from(membership.updated_at)),
            // The audit members come from the RECORD, exactly as the timestamps beside
            // them do: `CreateGroupMembership` records the principal that created the
            // membership, so this read reports the same value `ListGroupMemberships`
            // reports for the same record rather than a second answer for one resource.
            created_by: membership.created_by.clone(),
            updated_by: membership.updated_by.clone(),
        })
```
The inline comment itself states the invariant the second copy must uphold by hand ("this read reports the same value `ListGroupMemberships` reports for the same record rather than a second answer for one resource") — which is precisely what the shared conversion exists to guarantee by construction.

Contrast with the sibling reads, which already go through the shared conversion plus a mechanical move into their own output shape — services/service-com-amazonaws-identitystore-awsidentitystore/src/ops/describe_group.rs:208-211:
```rust
        // The stored record renders through the ONE conversion `crate::state` holds for
        // it, so this read and `ListGroups` report the same stored group identically by
        // construction.
        Ok(group.to_group(&store.identity_store_id).into())
```
and services/service-com-amazonaws-identitystore-awsidentitystore/src/ops/describe_user.rs:250-252:
```rust
        Ok(user
            .to_user(&store.identity_store_id, input.extensions.as_deref())
            .into())
```

Test coverage that pins the two membership copies to one answer (so a consolidation must keep every byte) — services/service-com-amazonaws-identitystore-awsidentitystore/tests/all/identity_store_lifecycle.rs:1259-1274:
```rust
/// The members a `DescribeGroupMembership` response and a `ListGroupMemberships` entry
/// both carry, from the two modelled shapes
/// (`smithy_query(query="operation",operation="DescribeGroupMembership")` and
/// `smithy_query(query="shape",shape="GroupMembership")`). Both report the same stored
/// record, so they must agree on every one of them.
const SHARED_MEMBERSHIP_MEMBERS: &[&str] = &[
    "IdentityStoreId",
    "MembershipId",
    "MembershipArn",
    "GroupId",
    "MemberId",
    "CreatedAt",
    "UpdatedAt",
    "CreatedBy",
    "UpdatedBy",
];
```
and the assertion that drives it, tests/all/identity_store_lifecycle.rs:1450-1457:
```rust
        for member_name in SHARED_MEMBERSHIP_MEMBERS {
            assert_eq!(
                body[*member_name], listed[*member_name],
                "case {case:?}: expected the describe and the listing to agree on \
                 {member_name}, got {} and {}",
                body[*member_name], listed[*member_name]
            );
        }
```
(`a_created_membership_is_described_exactly_as_it_was_stored`, six rows, tests/all/identity_store_lifecycle.rs:1309-1466). `tests/all/list_group_memberships_for_member.rs` and `tests/all/group_membership_lookup.rs` cover the listing side of the same records.

## Steps to Reproduce

1. Open services/service-com-amazonaws-identitystore-awsidentitystore/src/state.rs and read the module header at lines 5-11: the state module holds "the record-to-modelled-shape conversions … so the operation files agree on one implementation of each instead of carrying a copy apiece that can drift".
2. Read `GroupMembershipRecord::to_group_membership` (state.rs:653-666) — the conversion that header names, whose own doc says it is what "a list or describe reports".
3. Observe its callers: ops/list_group_memberships.rs:209 and ops/list_group_memberships_for_member.rs:225 both call it; ops/describe_group_membership.rs:204-220 does not — it re-applies the same nine per-member rules inline.
4. Compare with the two sibling reads that were already consolidated: ops/describe_group.rs:208-211 and ops/describe_user.rs:250-252 render through `to_group()`/`to_user()` and then `.into()` their own output shape, so only the membership read still carries a second copy.
5. Confirm the copies are behaviourally identical today, i.e. nothing may change: tests/all/identity_store_lifecycle.rs:1450-1457 asserts `DescribeGroupMembership` and the `ListGroupMemberships` entry agree on every member of `SHARED_MEMBERSHIP_MEMBERS` (tests/all/identity_store_lifecycle.rs:1259-1274).
6. Observe the drift surface: adding a member to `GroupMembership`, or changing how a stored membership renders, requires editing both copies; editing only `to_group_membership` leaves `DescribeGroupMembership` reporting a different view of the same stored record than the two listings do.
