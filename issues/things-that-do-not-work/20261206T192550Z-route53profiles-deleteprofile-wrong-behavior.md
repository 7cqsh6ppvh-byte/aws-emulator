Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 7386f1230cfaf94ffa815b4ab0690c1c89b63b61

# DeleteProfile leaves the Profile's resource associations in the store, dangling on a Profile that no longer exists

_Filed: 2026-12-06T19:25:50Z_
_Operation: DeleteProfile | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `7386f1230cfaf94ffa815b4ab0690c1c89b63b61`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`DeleteProfile` removes the Profile record, its tag entry and its idempotency tokens, but nothing removes the entries of `profile_resource_associations` that name the deleted Profile, and the handler does not refuse while any exists (its only conflict check, `association_blocking_profile`, looks at `profile_associations` — the VPC associations — alone).

The invariant that a resource association names a Profile the store holds is enforced on the way IN by the sibling `AssociateResourceToProfile` handler, but is not maintained on the way out, so after a delete the crate's own readers disagree about the same records:

* `GetProfileResourceAssociation` still answers 200 with an association whose `ProfileId` names a Profile that `GetProfile` now reports as `ResourceNotFoundException`;
* `UpdateProfileResourceAssociation` still mutates that record and reports it as "an update of the Profile" that no longer exists;
* `ListProfileResourceAssociations` for the very same `ProfileId` refuses with `ResourceNotFoundException`, so the records are simultaneously readable one-by-one and unlistable;
* the orphaned records keep occupying the store's ceiling (`MAX_PROFILE_RESOURCE_ASSOCIATIONS`), which `AssociateResourceToProfile` refuses new associations against, for the rest of the process lifetime unless a caller happens to remember each (ProfileId, ResourceArn) pair and calls `DisassociateResourceFromProfile` on a Profile that is already gone.

The same handler already states and applies the "nothing outlives the Profile" rule for the other two things that hang off a Profile (its tags and its client tokens); the resource associations are the one dependent store it skips.

## Evidence

The delete path removes everything except the resource associations — src/ops/delete_profile.rs:183-190:
```
        let mut removed = store
            .profiles
            .remove(&input.profile_id)
            .expect("the Profile just found in the store");
        store.tags.remove(&removed.arn);
        // An idempotency token never outlives the Profile it minted, so the id is not
        // resurrected by a replay of the create that minted it.
        store.forget_client_tokens_for(&input.profile_id);
```
and its only conflict check covers VPC associations only — src/ops/delete_profile.rs:169-178: "A Profile still associated with a resource cannot be deleted" / `if let Some(blocking) = store.association_blocking_profile(&input.profile_id)`, whose helper is documented as scanning just the VPC associations — src/state.rs:773-777: `self.profile_associations.values().find(|association| association.profile_id == profile_id)`.

The invariant the delete breaks is the one the sibling associate handler enforces — src/ops/associate_resource_to_profile.rs:183-192:
```
        // The Profile named has to exist: a resource association can only name a
        // Profile this account holds.
        if !store.profiles.contains_key(&input.profile_id) {
            return Err(
                AssociateResourceToProfileErrorModeled::ResourceNotFoundException(
                    crate::state::profile_not_found(&input.profile_id),
```

The two readers of the orphaned records disagree — src/ops/get_profile_resource_association.rs:181-190 reads it straight out of the map and answers 200:
```
        let association = store
            .profile_resource_associations
            .get(&input.profile_resource_association_id)
```
while src/ops/list_profile_resource_associations.rs:202-211 refuses the same `ProfileId`:
```
        // The Profile is a required path label, so a Profile this account does not
        // hold is an id that names nothing rather than an empty listing.
        if !store.profiles.contains_key(&input.profile_id) {
            return Err(
                ListProfileResourceAssociationsErrorModeled::ResourceNotFoundException(
                    crate::state::profile_not_found(&input.profile_id),
```

Nothing in the crate removes those entries: the only `profile_resource_associations.remove(..)` in `src/` is src/ops/disassociate_resource_from_profile.rs:196, and the store ceiling they keep consuming is src/state.rs:493-499 (`MAX_PROFILE_RESOURCE_ASSOCIATIONS`), enforced at src/ops/associate_resource_to_profile.rs:239-241.

Test coverage: no test deletes a Profile that holds resource associations — `tests/all/profile_lifecycle.rs:41` only covers "`DeleteProfile` refuses with `ConflictException` while the Profile still has associations" (VPC associations), and `tests/all/resource_association_lifecycle.rs` / `resource_association_listing.rs` never call `DeleteProfile`.

## Steps to Reproduce

1. CreateProfile(Name="p1", ClientToken="t1") and note the returned Profile Id.
2. AssociateResourceToProfile(ProfileId=<id>, ResourceArn="arn:aws:route53resolver:us-east-1:<account>:firewall-rule-group/rslvr-frg-1", Name="res1") and note the returned resource-association Id.
3. DeleteProfile(ProfileId=<id>) — it succeeds (no VPC association blocks it) and reports the Profile DELETING.
4. GetProfile(ProfileId=<id>) — ResourceNotFoundException: the Profile is gone.
5. GetProfileResourceAssociation(ProfileResourceAssociationId=<resource association id>) — still 200, reporting ProfileId=<the deleted Profile>; UpdateProfileResourceAssociation on it still succeeds.
6. ListProfileResourceAssociations(ProfileId=<id>) — ResourceNotFoundException, so the same record is readable but unlistable, and it still counts against MAX_PROFILE_RESOURCE_ASSOCIATIONS.
