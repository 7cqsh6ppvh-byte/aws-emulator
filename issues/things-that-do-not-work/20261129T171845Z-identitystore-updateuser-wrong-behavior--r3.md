Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: da2975cde305cc29851a838d9ff131fdc048420b

# UpdateUser refuses an AttributeOperation it cannot apply only after the store, the user and the Revision precondition, so a request invalid on its own face answers 404/409 instead of 400

_Filed: 2026-11-29T17:18:45Z_
_Operation: UpdateUser | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `da2975cde305cc29851a838d9ff131fdc048420b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`UpdateUser` resolves the request's `Operations` list LAST: it resolves the identity store, takes the state lock, looks the user up, checks the `Revision` precondition, and only then walks `input.operations` through `apply_attribute_operation`. So a request whose `AttributePath` this service does not own (or whose `AttributeValue` is the wrong JSON type / outside the member's modelled length) is NOT answered as the syntax error it is whenever anything earlier in that chain fails first:

* bad `AttributePath` + a `UserId` the store does not hold -> 404 `ResourceNotFoundException` (`User not found`), never the `ValidationException` the path earns;
* bad `AttributePath` + a stale `Revision` -> 409 `ConflictException`;
* bad `AttributePath` + an `IdentityStoreId` the account does not have -> 404 for the store.

This contradicts the rule this crate states for itself in three places, and the sibling that implements the very same `AttributeOperation` input does the opposite: `UpdateGroup` resolves the WHOLE operation list from the request alone — paths, value types, modelled `@length`/`@pattern`, and the reserved-name refusal — BEFORE it reaches `service_state`, `addressed_store_key` or the state lock, so an `UpdateGroup` carrying the same bad path against a group that does not exist answers 400. `GetUserId` and `GetGroupId` state the same rule explicitly for their own request-only member. The decoding `UpdateUser` defers is pure request inspection: `apply`/`optional_text`/`entries` read `input.operations` only and touch no state, so nothing forces it to happen behind the lookups.

This is distinct from the two FIXED `UpdateUser` issues (string-vs-number `Revision` comparison; the missing holder check on a `UserName` release) and from the OPEN one about the `extensions` path being refused at all: here the refusal is correct, its ORDER is not.

## Evidence

The rule, stated by this crate's own sibling that takes the identical `Operations` input — services/service-com-amazonaws-identitystore-awsidentitystore/src/ops/update_group.rs:316-320:
```rust
        // Resolved first, from the request alone: an operation this service cannot
        // apply refuses the whole request, so nothing below it is ever half-written.
        // The list itself is never empty — `AttributeOperations` is modelled
        // `@length(1..100)`, so the request boundary refuses one that is.
        let changes = planned_changes(&input.operations)?;
```
and only AFTER that does `UpdateGroup` touch state — update_group.rs:322-331:
```rust
        let state = crate::state::service_state(&*self.engine).ok_or_else(|| {
            UpdateGroupErrorModeled::InternalServerException(crate::state::store_unavailable())
        })?;
        ...
        let store_key =
            crate::state::addressed_store_key(&*self.engine, &input.identity_store_id)
                .map_err(UpdateGroupErrorModeled::ResourceNotFoundException)?;
        let mut state = state.lock();
```
The same rule spelled out as a general principle by two more handlers of this crate — src/ops/get_user_id.rs:165-168:
```rust
        // The identifier is understood BEFORE any state is touched: a path this service
        // resolves no user by is a syntax error in the request, which is a 400 whether
        // or not the identity store exists.
        let selector = UserSelector::from_identifier(&input.alternate_identifier)?;
```
and src/ops/get_group_id.rs:170-172:
```rust
        // reached, so an identifier this operation cannot interpret is refused as a bad
        // request whether or not the named store exists.
        let lookup = GroupLookup::from_identifier(&input.alternate_identifier)?;
```
What `UpdateUser` does instead — src/ops/update_user.rs:209-226 (store, lock, user) ... :233-240 (precondition) ... :242-253 (the operations, last):
```rust
        let store_key =
            crate::state::addressed_store_key(&*self.engine, &input.identity_store_id)
                .map_err(UpdateUserErrorModeled::ResourceNotFoundException)?;
        let mut state = state.lock();
        let user_not_found = || {
            UpdateUserErrorModeled::ResourceNotFoundException(crate::state::not_found(
                crate::state::ResourceKind::User,
            ))
        };
        let store = state
            .resolve_recorded_store_mut(&store_key)
            .ok_or_else(user_not_found)?;
        let user_key = crate::state::resource_key(&input.user_id);
        let stored = store
            .users
            .get(&user_key)
            .cloned()
            .ok_or_else(user_not_found)?;
```
```rust
        if let Some(expected) = input.revision.as_deref() {
            if !crate::state::revision_precondition_holds(expected, stored.revision) {
                return Err(UpdateUserErrorModeled::ConflictException(
                    crate::state::revision_conflict(expected, &stored.revision()),
                )
                .into());
            }
        }

        // The operations are applied to a COPY and committed only once every one of
        // them held, so a request that names an attribute path this service does not
        // update leaves the stored user exactly as it was.
        let mut updated = stored.clone();
        for operation in &input.operations {
            apply_attribute_operation(
                &mut updated,
                &operation.attribute_path,
                operation.attribute_value.as_ref(),
            )
            .map_err(UpdateUserErrorModeled::ValidationException)?;
        }
```
The deferred work needs no state: `fn apply(user, path, value)` (update_user.rs:378-460) reads only the request's path and document.

Test coverage: the refusal table pins only the live-user case, so nothing pins the order — tests/all/update_user_attributes.rs:775-785:
```rust
async fn an_invalid_operation_is_refused_and_changes_nothing() {
    let router = emulator();
    let case = "invalid operations";
    let user = create_user(&router, json!({ "UserName": user_name(case, 0) }), case).await;
    ...
    let rows: Vec<(&str, Value)> = vec![
        ("a path no user attribute has", set("nosuchattribute", json!("x"))),
```
every row is sent with the user created on line 778 and the valid `STORE`, and no row combines a bad path with a missing user or a stale `Revision`.

## Steps to Reproduce

1. Boot the emulator and address the seeded store (`state::SEED_IDENTITY_STORE_ID` = `d-9067f3a1c2`).
2. POST / with `X-Amz-Target: AWSIdentityStore.UpdateUser` and body `{"IdentityStoreId":"d-9067f3a1c2","UserId":"a1b2c3d4-5678-90ab-cdef-eeeeeeee1111","Operations":[{"AttributePath":"nosuchattribute","AttributeValue":"x"}]}` (a UserId no create minted) -> 404-class `ResourceNotFoundException` `User not found`.
3. POST / with `X-Amz-Target: AWSIdentityStore.UpdateGroup` and body `{"IdentityStoreId":"d-9067f3a1c2","GroupId":"a1b2c3d4-5678-90ab-cdef-eeeeeeee1111","Operations":[{"AttributePath":"nosuchattribute","AttributeValue":"x"}]}` (a GroupId no create minted) -> 400 `ValidationException` `Updates for AttributePath: nosuchattribute is not supported`: the sibling answers the request-only refusal, this one does not.
4. CreateUser to get a real `UserId`, then POST `UpdateUser` with `{"IdentityStoreId":"d-9067f3a1c2","UserId":"<id>","Revision":"99","Operations":[{"AttributePath":"nosuchattribute","AttributeValue":"x"}]}` -> 409 `ConflictException`, where the same request against a group answers 400.
5. Repeat step 2 with a value-level violation instead of a path one (`{"AttributePath":"displayName","AttributeValue":7}`) -> again the not-found, though `UpdateGroup` refuses the identical malformed value from the request alone via `planned_changes` -> `attribute_value` -> `attribute_text_value`.
