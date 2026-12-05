Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: c90768fce1eab1dd28134ae256d7de797eeb70ba

# The stored-record-to-modelled-shape rendering exists twice for users and twice for groups, against the state module's own stated rule

_Filed: 2026-12-05T11:05:51Z_
_Operation: DescribeUser | Class: maintainability_

> _Note: this issue was identified against the code base at commit `c90768fce1eab1dd28134ae256d7de797eeb70ba`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`crate::state` states in its module header that it holds "the record-to-modelled-shape conversions … so the operation files agree on one implementation of each instead of carrying a copy apiece that can drift", and it provides exactly those conversions: `User::to_user` and `Group::to_group`.

`ListUsers` and `ListGroups` call them. `DescribeUser` and `DescribeGroup` do not: each builds its response by re-applying the same per-member rules inline — `modeled_list` on every list member, `Some(DateTime::from(..))` on both timestamps, `Some(user_status)` unconditionally, `requested_extensions(input.extensions)` for the extension map, and the plain clone for every other member. That is the copy apiece the header says must not exist: 28 members duplicated for the user and 11 for the group, with the same rules applied in both copies.

The two copies produce byte-identical bodies today — the test rows below pin that — so this is a LOW, no-behaviour-change finding. The cost is drift: a member added to `User`/`Group`, or a change to how one renders (the empty-`Name` rule that an earlier fix had to add at the create door is the kind of rule that lives here), has to be made in two places, and a change made in only one is a `DescribeUser` and a `ListUsers` that disagree about the same stored record. The fix is to render the record once through the existing `to_user`/`to_group` conversion and map that one value into the operation's own output shape, leaving every response byte and every existing test unchanged.

## Evidence

The rule the crate states for itself — services/service-com-amazonaws-identitystore-awsidentitystore/src/state.rs:5-10:
```rust
//! Besides the state struct itself this module holds the helpers the identity-store
//! handlers share — identifier resolution (every id member also accepts the
//! resource's ARN), ARN and id minting, the records the resources persist as, the
//! record-to-modelled-shape conversions, the list cursor codec and the modelled
//! failures — so the operation files agree on one implementation of each instead of
//! carrying a copy apiece that can drift.
```

Copy 1 — the shared conversion, services/service-com-amazonaws-identitystore-awsidentitystore/src/state.rs:344-377 (`User::to_user`, called by `ListUsers`):
```rust
    pub fn to_user(
        &self,
        identity_store_id: &str,
        requested_extensions: Option<&[String]>,
    ) -> crate::ops::types::User {
        crate::ops::types::User {
            identity_store_id: identity_store_id.to_string(),
            user_id: self.user_id.clone(),
            user_arn: self.user_arn.clone(),
            revision: self.revision(),
            user_name: self.user_name.clone(),
            external_ids: modeled_list(&self.external_ids),
            name: self.name.clone(),
...
            user_status: Some(self.user_status.clone()),
            photos: modeled_list(&self.photos),
...
            created_at: Some(::aws_smithy_types::DateTime::from(self.created_at)),
            created_by: self.created_by.clone(),
            updated_at: Some(::aws_smithy_types::DateTime::from(self.updated_at)),
            updated_by: self.updated_by.clone(),
            extensions: self.requested_extensions(requested_extensions),
        }
    }
```

Copy 2 — the same rules re-applied inline, services/service-com-amazonaws-identitystore-awsidentitystore/src/ops/describe_user.rs:244-276:
```rust
        Ok(DescribeUserOutput {
            identity_store_id: store.identity_store_id.clone(),
            user_id: user.user_id.clone(),
            user_arn: user.user_arn.clone(),
            revision: user.revision(),
            user_name: user.user_name.clone(),
            external_ids: crate::state::modeled_list(&user.external_ids),
            name: user.name.clone(),
...
            user_status: Some(user.user_status.clone()),
            photos: crate::state::modeled_list(&user.photos),
...
            created_at: Some(::aws_smithy_types::DateTime::from(user.created_at)),
            created_by: user.created_by.clone(),
            updated_at: Some(::aws_smithy_types::DateTime::from(user.updated_at)),
            updated_by: user.updated_by.clone(),
            extensions: user.requested_extensions(input.extensions.as_deref()),
        })
```

The same pair for groups — services/service-com-amazonaws-identitystore-awsidentitystore/src/state.rs:519-532 (`Group::to_group`, called by `ListGroups`):
```rust
    pub fn to_group(&self, identity_store_id: &str) -> crate::ops::types::Group {
        crate::ops::types::Group {
            identity_store_id: identity_store_id.to_string(),
            group_id: self.group_id.clone(),
            group_arn: self.group_arn.clone(),
            revision: self.revision(),
            display_name: self.display_name.clone(),
            external_ids: modeled_list(&self.external_ids),
            description: self.description.clone(),
            created_at: Some(::aws_smithy_types::DateTime::from(self.created_at)),
            updated_at: Some(::aws_smithy_types::DateTime::from(self.updated_at)),
            created_by: self.created_by.clone(),
            updated_by: self.updated_by.clone(),
        }
    }
```
and services/service-com-amazonaws-identitystore-awsidentitystore/src/ops/describe_group.rs:208-220:
```rust
        Ok(DescribeGroupOutput {
            identity_store_id: store.identity_store_id.clone(),
            group_id: group.group_id.clone(),
            group_arn: group.group_arn.clone(),
            revision: group.revision(),
            display_name: group.display_name.clone(),
            external_ids: crate::state::modeled_list(&group.external_ids),
            description: group.description.clone(),
            created_at: Some(::aws_smithy_types::DateTime::from(group.created_at)),
            updated_at: Some(::aws_smithy_types::DateTime::from(group.updated_at)),
            created_by: group.created_by.clone(),
            updated_by: group.updated_by.clone(),
        })
```

Test coverage that pins the two copies to one answer (so a consolidation must keep every byte):
- services/service-com-amazonaws-identitystore-awsidentitystore/tests/all/list_users.rs:292-305 — whole-body equality between the listed `User` and `DescribeUser`:
```rust
        // The listing and the single-resource read are the SAME record: `DescribeUser`'s
        // response and the `User` object the list reports carry the same members, so a
        // listing that synthesised anything would differ here.
        let described = ok(
            &router,
            "DescribeUser",
            json!({ "IdentityStoreId": STORE, "UserId": user_id }),
            case,
        )
        .await;
        assert_eq!(
            item, &described,
            "case {case:?}: expected the listed user to match DescribeUser"
        );
```
- services/service-com-amazonaws-identitystore-awsidentitystore/tests/all/list_groups.rs:272-285 — the same per-member agreement for groups:
```rust
        for member in GROUP_MEMBERS {
            assert_eq!(
                described.get(*member).unwrap_or(&Value::Null),
                group.get(*member).unwrap_or(&Value::Null),
                "case {case:?}: expected ListGroups and DescribeGroup to agree on {member}"
            );
        }
```
- services/service-com-amazonaws-identitystore-awsidentitystore/tests/all/identity_store_lifecycle.rs:38-56 (`PROFILE_MEMBERS`) drives every profile member through create → describe/list, and tests/all/list_users.rs:618-651 covers the extension map.

## Steps to Reproduce

1. Open services/service-com-amazonaws-identitystore-awsidentitystore/src/state.rs and read the module header at lines 5-10: the state module holds "the record-to-modelled-shape conversions … so the operation files agree on one implementation of each instead of carrying a copy apiece that can drift".
2. Read `User::to_user` (state.rs:344-379) and `Group::to_group` (state.rs:519-533) — the conversions that header names, used by `ListUsers` (ops/list_users.rs:225) and `ListGroups` (ops/list_groups.rs:216).
3. Read ops/describe_user.rs:244-276 and ops/describe_group.rs:208-220: each re-applies the identical per-member rules (`modeled_list`, `Some(DateTime::from(..))`, `Some(user_status)`, `requested_extensions`) inline instead of calling those conversions — a second copy of the rendering for each resource.
4. Confirm the copies are behaviourally identical today, i.e. nothing may change: tests/all/list_users.rs:302-305 asserts the listed `User` equals the whole `DescribeUser` body, and tests/all/list_groups.rs:279-285 asserts `ListGroups` and `DescribeGroup` agree member by member.
5. Observe the drift surface: adding a member to `crate::state::User`/`Group`, or changing how one renders, requires editing both copies; editing only `to_user`/`to_group` leaves `DescribeUser`/`DescribeGroup` reporting a different view of the same stored record.
