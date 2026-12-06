Issue-Severity: MEDIUM
Issue-Gap-Class: error-response
Issue-Commit: fda28f3dd3639e3dff21cc0d82d353c2b43db885

# TagResource judges the tags map before resolving resourceArn, so an absent resource is refused 400 ValidationException instead of the tagging not-found

_Filed: 2026-12-03T22:05:41Z_
_Operation: TagResource | Class: error-response_

> _Note: this issue was identified against the code base at commit `fda28f3dd3639e3dff21cc0d82d353c2b43db885`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

Every other write of this crate that names a resource resolves that resource against state FIRST and only then judges a member against a value domain the model does not express. `TagResource` is the one write that does the opposite: it calls `state::validate_tags("tags", &input.tags)` before it looks the `resourceArn` up with `guard.tags_of_mut(..)`.

The one check inside `validate_tags` that the boundary validator does NOT already make is the entry-count guard (`ensure_tag_capacity`, `MAX_TAGS`): `TagMap`'s key and value lengths are modelled (`TagKey` length 1..128, `TagValue` length 0..256), so an out-of-range key or value never reaches the handler, but `TagMap` itself carries no `length` trait, so a request carrying more than 50 entries does reach it.

Consequence: `POST /tags/{resourceArn}` with an ARN this store holds no resource under and a 51-entry `tags` map is answered HTTP 400 `ValidationException` ("Invalid Input - 'tags'. Tags must not contain more than 50 entries.") instead of the 404 the tagging surface answers for an ARN that resolves to nothing — the refusal `UntagResource`, `ListTagsForResource` and the crate's own stated rule give for exactly that ARN. The same request with a 1-entry map on the same ARN is a 404, so which refusal a client gets for a non-existent resource depends on how many tags it happened to send.

## Evidence

The crate's own rule, stated in its test suite — tests/all/missing_resource_precedes_member_value_domains.rs:6-13:
```
//! THE RULE: the resource a request is ABOUT is resolved against state first, so a request whose
//! identifier names no resource of this service is answered that resource class's not-found
//! refusal ... whatever the request's other members carry. A member's documented
//! value domain ... is this service's judgement about what an EXISTING resource
//! would be asked to do, so it is reached only once that resource is there
```

The sibling writes do it that way — src/ops/update_cluster.rs:197-208:
```
        // The cluster this request modifies is resolved FIRST: a `clusterArn` this service
        // holds no cluster under names nothing to update, so it is answered the not-found
        // of its class before any member value is judged ...
        let mut guard = store.lock();
        if !guard.clusters.contains_key(&input.cluster_arn) {
```
src/ops/create_cluster_snapshot.rs:163-181 resolves the cluster at :167 and only then calls `state::validate_tags("tags", tags)` at :179; src/ops/copy_cluster_snapshot.rs:185 resolves the snapshot before `validate_tags` at :197; src/ops/restore_cluster_from_snapshot.rs:181 resolves the snapshot before `validate_tags` at :212.

This handler does the reverse — src/ops/tag_resource.rs:151-163:
```
        // Caller-sized values are bounded BEFORE they are stored, so one request's
        // stored footprint is not caller-chosen.
        state::validate_tags("tags", &input.tags)
            .map_err(TagResourceErrorModeled::ValidationException)?;

        let mut guard = store.lock();
        let Some(tags) = guard.tags_of_mut(&input.resource_arn) else {
            ...
            return Err(state::tagged_resource_not_found());
        };
```
The reachable branch inside it — src/state.rs:1301-1306:
```
pub fn validate_tags(
    member: &str,
    tags: &::std::collections::HashMap<String, String>,
) -> Result<(), ValidationException> {
    let label = member_label(member);
    ensure_tag_capacity(member, tags.len())?;
```
and the model showing `TagMap` has no map-level length while its key/value do (`smithy_query(query="shape", shape="TagMap")`): `"key": {"target": "TagKey", "length": {"min": 1, "max": 128}, ...}, "value": {"target": "TagValue", "length": {"min": 0, "max": 256}}` — so only the entry count is left for the handler to judge.

Test coverage: tests/all/resource_tag_writes.rs:674 `writing_tags_on_an_absent_resource_is_a_not_found` sends only well-formed 1-entry maps (line 709 `let written = map(&[("Project", "lionfish")]);`), and tests/all/resource_tag_writes.rs:758 `a_write_past_the_published_maximum_number_of_tags_is_refused` only ever writes past the cap on a cluster that EXISTS (line 767 `create_cluster(...)`). Neither combination is pinned, and `missing_resource_precedes_member_value_domains.rs:192` (`rows()`) lists the opt-in, the cluster update, the snapshot copy, the snapshot create and the restore — not `TagResource`.

## Steps to Reproduce

1. Boot the emulator with the DocDB Elastic service registered and create one cluster so the store is not empty.
2. Pick a well-formed ARN no resource carries, e.g. arn:aws:docdb-elastic:eu-central-1:000000000000:cluster/00000000-0000-0000-0000-000000000009.
3. POST /tags/<percent-encoded ARN> with a body whose `tags` map carries 51 distinct keys, each key and value inside the modelled lengths.
4. Observe HTTP 400 ValidationException "Invalid Input - 'tags'. Tags must not contain more than 50 entries."
5. Repeat step 3 with a 1-entry `tags` map against the same ARN: HTTP 404 with the tagging surface's not-found. The resource is equally absent in both cases, so the refusal class must not depend on the tag count.
