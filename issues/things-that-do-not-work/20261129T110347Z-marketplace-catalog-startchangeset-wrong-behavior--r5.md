Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 3ba10e70324cd09083b2e661b5aeb6da1040504a

# Entity revision counts applied CHANGES, not change sets, so one change set can bump it twice

_Filed: 2026-11-29T11:03:47Z_
_Operation: StartChangeSet | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `3ba10e70324cd09083b2e661b5aeb6da1040504a`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`EntityRecord::revision` is documented as the count of change sets that have applied a change to the entity, and it is what the reported `EntityIdentifier` (`<id>@<revision>`) is built from. But `apply_changes` increments it once per CHANGE inside the loop over the change set's changes, not once per change set.

A single change set may legitimately carry two changes against the SAME entity: the uniqueness rule `StartChangeSet` enforces is per `(entity, change type)` pair, so two changes with DIFFERENT change types against one entity are accepted. When such a change set succeeds with `Intent=APPLY`, `apply_changes` walks both changes and advances that one entity's revision by 2, so `DescribeEntity` reports `<id>@2` even though exactly one change set has been applied to it — contradicting the field's own stated meaning and the identifier the reads hand back.

The same loop also restamps `last_modified_date` per change, but that is idempotent (every change of one change set is stamped with the same `due` instant); only the revision accumulates.

## Evidence

The rule the field states — `services/service-com-amazonaws-marketplacecatalog-awsmpseymour/src/state.rs:1361`:

```
    /// How many change sets have applied a change to this entity. It is what
    /// makes `EntityIdentifier` (`<id>@<revision>`) move when the entity does.
    pub revision: u32,
```

The code under it — `services/service-com-amazonaws-marketplacecatalog-awsmpseymour/src/state.rs:2535` and `:2564` (inside `apply_changes`):

```
        for change in changes {
            let entity_id = change.entity_id.clone();
            ...
                entry.revision = entry.revision.saturating_add(1);
```

That two changes of ONE change set may reach one entity — `services/service-com-amazonaws-marketplacecatalog-awsmpseymour/src/ops/start_change_set.rs:653`:

```
            // "Within a single ChangeSet, you can't start the same change type
            // against the same entity multiple times" — judged here on the
            // entity the changes RESOLVED to as well as above on the one each
            // named, ...
            if !claimed_entities.insert((entity_id.clone(), change.change_type.clone())) {
```

so the refusal keys on the (entity, change type) PAIR and a second change with another change type against the same entity is accepted.

Test coverage: `tests/all/change_set_lifecycle.rs:583` pins "one applied change leaves the entity at revision 1" and `tests/all/change_set_lifecycle.rs:871` pins "a second applied change moves the entity to revision 2" — both using ONE change per change set (see the request bodies at `tests/all/change_set_lifecycle.rs:310-389`, where every multi-change case targets distinct entities). No test exercises two changes of one change set against one entity, so nothing pins the current per-change increment.

## Steps to Reproduce

1. POST /StartChangeSet with Catalog=AWSMarketplace and ChangeSet=[{ChangeType:"CreateProduct", Entity:{Type:"AmiProduct@1.0"}, Details:"{\"ProductTitle\":\"first\"}"}]; wait for the change set to reach SUCCEEDED.
2. GET /DescribeEntity?catalog=AWSMarketplace&entityId=<the created id> — EntityIdentifier is `<id>@1` after one change set, as documented.
3. POST /StartChangeSet with ONE change set carrying TWO changes against that same entity under different change types, e.g. ChangeSet=[{ChangeType:"UpdateInformation", Entity:{Type:"AmiProduct@1.0", Identifier:"<id>"}, Details:"{\"ProductTitle\":\"second\"}"}, {ChangeType:"AddRevisions", Entity:{Type:"AmiProduct@1.0", Identifier:"<id>"}, Details:"{\"Versions\":[{\"Name\":\"v1\"}]}"}] — accepted (the pair rule only forbids the same change type twice).
4. Wait for SUCCEEDED, then GET /DescribeEntity?catalog=AWSMarketplace&entityId=<id>.
5. Expected per the field's documented meaning: EntityIdentifier `<id>@2` (two change sets have applied a change). Actual: `<id>@3`, because the revision was advanced once per change.
