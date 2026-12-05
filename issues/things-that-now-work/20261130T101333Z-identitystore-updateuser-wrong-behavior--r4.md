Issue-Severity: LOW
Issue-Gap-Class: wrong-behavior
Issue-Commit: e9627f8f708f407f139bd3f90607a532d58731c6

# Only UpdateGroup emits the emulator::audit access record; the crate's seven other state-changing handlers emit none

_Filed: 2026-11-30T10:13:33Z_
_Operation: UpdateUser | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `e9627f8f708f407f139bd3f90607a532d58731c6`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

UpdateGroup is the single handler in this crate that attributes a state change on the `emulator::audit` tracing target, and the comment above it states the rule in terms of a CLASS of operation, not of UpdateGroup: "The access record for a state-changing operation: who, what, which resource and the outcome." Seven other handlers of this crate are state-changing operations and emit nothing: UpdateUser (the direct sibling — same `Operations`/`Revision` contract, applied to the other resource, and it already holds `ctx` for `caller_principal`), CreateUser, CreateGroup, CreateGroupMembership, DeleteUser, DeleteGroup and DeleteGroupMembership. The three deletes do not even take the request context (`_ctx`), so there is nothing in them that could name the caller.

The consequence is that a consumer subscribed to the `emulator::audit` target sees exactly one of this service's eight writes: who renamed a group is recorded, while who created a user, joined a user to a group, or deleted a user, a group or a membership is unattributable. The asymmetry is also invisible to the crate's own suites: `tests/all/audit_principal_identifier.rs` pins the `CreatedBy`/`UpdatedBy` RESPONSE members, not the access record, so nothing holds the eight write paths to one rule.

## Evidence

The rule, stated for a class of operation, and the only place it is applied — `src/ops/update_group.rs:209-211`:
```
/// The `target` the audit record this operation emits carries, so a consumer can
/// select the access trail without reading the rest of the emulator's traces.
const AUDIT_TARGET: &str = "emulator::audit";
```
and `src/ops/update_group.rs:443-459`:
```
        // The access record for a state-changing operation: who, what, which resource
        // and the outcome. Metadata only — `DisplayName` and `Description` are
        // `@sensitive`, so which attributes changed is recorded and their values are
        // not, ...
        ::tracing::info!(
            target: AUDIT_TARGET,
            operation = Self::NAME,
            caller = ?::emulator_server::extract_akid(&ctx.parts().headers),
            ...
            outcome = "updated",
            "identity store group updated",
        );
```
The sibling that commits the identical kind of change and records nothing — `src/ops/update_user.rs:281-316`:
```
        updated.record_update(::std::time::SystemTime::now());
        updated.updated_by = Some(updated_by);
        ...
        store.users.insert(user_key, updated);
        Ok(output)
```
The deletes do not even receive the caller's request — `src/ops/delete_user.rs:162-166` and `src/ops/delete_user.rs:214-215`:
```
    async fn handle(
        &self,
        input: Self::Input,
        _ctx: &smithy_server_runtime::OperationContext<'_>,
    ) -> Result<Self::Output, Self::Error> {
...
        store.remove_user(&user_key);
        Ok(DeleteUserOutput {})
```
(`src/ops/delete_group.rs:174-178`, `src/ops/delete_group_membership.rs:154-158` are the same `_ctx` signature; `src/ops/create_user.rs:331-335`, `src/ops/create_group.rs:269-277` and `src/ops/create_group_membership.rs:274-280` commit and return with no record.)

That UpdateGroup is the ONLY emitter is mechanical: `grep -n 'tracing::' services/service-com-amazonaws-identitystore-awsidentitystore/src` matches `src/ops/update_group.rs:449` and nothing else.

Test coverage: `tests/all/audit_principal_identifier.rs:3-9` pins only the response members ("RULE: every audit member this service reports — `CreatedBy` and `UpdatedBy` on a user, a group and a group membership ..."), so no suite pins the access record for any of the eight writes.

## Steps to Reproduce

1. Run the emulator with a subscriber attached to the `emulator::audit` tracing target.
2. Call CreateUser, then UpdateUser (an `Operations` entry naming `displayName`), then DeleteUser against the seeded identity store.
3. Observe no `emulator::audit` record for any of the three calls.
4. Call UpdateGroup on a group in the same store and observe the one `emulator::audit` record this crate emits (operation/caller/identity_store/group/attributes/revision/outcome).
5. Compare with src/ops/update_group.rs:443 ('The access record for a state-changing operation'), which states the rule for state-changing operations in general.
