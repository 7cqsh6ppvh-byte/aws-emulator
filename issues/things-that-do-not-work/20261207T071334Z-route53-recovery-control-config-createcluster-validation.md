Issue-Severity: MEDIUM
Issue-Gap-Class: validation
Issue-Commit: e56a1a699b4ce562f7a6524b7be9669669f7b12d

# Creates store `Tags` without the tag-count and tag-key-length bounds TagResource enforces, leaving a resource past the stated ceiling

_Filed: 2026-12-07T07:13:34Z_
_Operation: CreateCluster | Class: validation_

> _Note: this issue was identified against the code base at commit `e56a1a699b4ce562f7a6524b7be9669669f7b12d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`crate::state` declares `MAX_TAGS_PER_RESOURCE` as "The most tags one resource carries at once" and `MAX_TAG_KEY_LENGTH` as "The longest tag KEY a resource holds", and `TagResource` refuses any request that would break either before it writes anything. The three creates that accept a `Tags` member — `CreateCluster`, `CreateControlPanel`, `CreateSafetyRule` — hand the map straight to `crate::state::tags_map` with no check at all.

The model does not cover the gap: the `Tags` map has no length constraint and its KEY targets the unconstrained `__string`, which is exactly why the crate applies these two bounds itself.

So a single `CreateCluster` can store a resource holding more than `MAX_TAGS_PER_RESOURCE` tags, and tag keys longer than `MAX_TAG_KEY_LENGTH`, both of which the crate's own invariant says cannot exist. The resulting state also contradicts itself: `ListTagsForResource` reports the oversized set, while `TagResource` then refuses EVERY later call on that resource — including re-tagging a key it already holds — because `merged.len() > MAX_TAGS_PER_RESOURCE` is already true.

## Evidence

The invariant — `src/state.rs:1515-1530`:
```
/// The most tags one resource carries at once.
///
/// AWS's tag restrictions state a maximum of 50 user-created tags per resource, so a
/// request that would leave a resource holding more is out of range
/// ([`too_many_tags_message`]). It also bounds caller-driven growth of the store, the
/// same reason the resource ceilings above exist.
pub const MAX_TAGS_PER_RESOURCE: usize = 50;

/// The longest tag KEY a resource holds.
///
/// AWS's tag restrictions state a maximum key length of 128 characters. The model puts no
/// `@length` on the map's key, which targets the service's unconstrained `__string`
/// ... so this is where that bound is applied
pub const MAX_TAG_KEY_LENGTH: usize = 128;
```

Enforced on the tag path — `src/ops/tag_resource.rs:184-198`:
```
        // A tag key is bounded here rather than by the model, which constrains the map's
        // values and not its keys — and before the store is reached, so an oversized key
        // is refused on its INPUT without a lookup.
        if let Some(length) = input
            .tags
            .keys()
            .map(|key| key.chars().count())
            .filter(|length| *length > crate::state::MAX_TAG_KEY_LENGTH)
            .max()
```
and `src/ops/tag_resource.rs:218-223`:
```
        if merged.len() > crate::state::MAX_TAGS_PER_RESOURCE {
            return Err(TagResourceErrorModeled::ValidationException(ValidationException {
                message: crate::state::too_many_tags_message(merged.len()),
```

Skipped on the create paths — `src/ops/create_cluster.rs:281`:
```
                tags: crate::state::tags_map(input.tags),
```
identically at `src/ops/create_control_panel.rs:283` and `src/ops/create_safety_rule.rs:338`; neither `MAX_TAGS_PER_RESOURCE` nor `MAX_TAG_KEY_LENGTH` appears in any create handler (`grep MAX_TAG src/ops` matches only `tag_resource.rs`).

The model leaves both unbounded — `smithy_query(query="shape",shape="__mapOf__stringMin0Max256PatternS")`: `{"type": "map", "key": "__string", "value": {"target": "__stringMin0Max256PatternS", "length": {"min": 0, "max": 256}, ...}}` — no map length, unconstrained key.

Test coverage: `tests/all/resource_tags.rs:490-491` states "RULE at its bound: a resource carries at most `MAX_TAGS` tags, so a request that would leave it holding more is refused `ValidationException` (400) and writes nothing" and `tests/all/resource_tags.rs:596` the key-length bound — both exercised only through the `tag()` helper (`POST /tags/{ResourceArn}`); `fixture()` (line 159) passes `Tags` on the creates but only three small maps.

## Steps to Reproduce

1. `POST /cluster` with `{"ClusterName":"overtagged","Tags":{ ...60 distinct keys... }}` -> observe 200 (expected: `ValidationException` 400, the refusal `TagResource` gives for the same resulting set).
2. `GET /tags/<cluster arn>` -> 60 tags reported, i.e. the resource holds more than `MAX_TAGS_PER_RESOURCE`.
3. `POST /tags/<cluster arn>` with `{"Tags":{"<one key the cluster already holds>":"v"}}` -> `ValidationException` 400 "A resource may carry at most 50 tags; this request would leave it with 60." — the resource can no longer be tagged at all.
4. `POST /cluster` with `{"ClusterName":"longkey","Tags":{"<a 500-character key>":"v"}}` -> observe 200, where `POST /tags/<arn>` with the same key answers "A tag key may be at most 128 characters; this request carries one of 500."
