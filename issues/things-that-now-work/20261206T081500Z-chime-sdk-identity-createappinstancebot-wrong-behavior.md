Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 9148351ce7ab1f81968b771e89b8863fc3c8e5f5

# Create-time Tags are sorted before the merge, so a repeated tag key resolves to a different value than TagResource gives for the same list

_Filed: 2026-12-06T08:15:00Z_
_Operation: CreateAppInstanceBot | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `9148351ce7ab1f81968b771e89b8863fc3c8e5f5`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`TagList` is a plain Smithy list with no `@uniqueItems`, so a request may legally carry the same tag `Key` twice with different `Value`s. The three create handlers canonicalise `Tags` by sorting the `(key, value)` pairs *before* handing them to the shared tag directory, while `TagResource` hands them over in request order. The directory's merge is last-write-wins over the iteration order it is given, so the two paths resolve a repeated key differently:

- `TagResource` with `Tags=[{Key:"env",Value:"prod"},{Key:"env",Value:"dev"}]` stores `env=dev` (the last pair in the request).
- `CreateAppInstanceBot` (and `CreateAppInstance`, `CreateAppInstanceUser`) with the same list sorts to `[("env","dev"),("env","prod")]` and stores `env=prod` — the lexicographically largest value, which has nothing to do with what the caller sent last.

The comment directly above the sort states the opposite rule: that the order is not observable and "sorting here changes nothing a caller can read back". That is only true while every key in the list is distinct; for a repeated key the sort is the sole thing that decides the stored value, so the comment's own rule is broken by the code under it. The sort is needed for the idempotency FINGERPRINT (a tag set is unordered), but the same re-ordered vector is then passed to the directory write, which is order-sensitive.

The same two lines appear in all three create handlers, so the divergence from `TagResource` is crate-wide; this is filed once against `CreateAppInstanceBot`.

## Evidence

Smithy model — duplicate keys are admitted input (no `@uniqueItems`):
smithy_query(query="shape",shape="TagList") -> {"shape_id": "com.amazonaws.chimesdkidentity#TagList", "type": "list", "length": {"min": 1, "max": 50}, "member": "Tag"}

The comment that states the rule, and the code under it that breaks it —
services/service-com-amazonaws-chimesdkidentity-chimeidentityservice/src/ops/create_app_instance_bot.rs:188-200:
```
        // `TagList` is `@length(min: 1)`, so the member is either absent or non-empty.
        // Sorted for the FINGERPRINT below, because a tag set is unordered: the same tags
        // in another order are the same request. The order is not observable — the shared
        // tag directory holds a resource's tags keyed by tag key and reports them in key
        // order — so sorting here changes nothing a caller can read back.
        let mut tags: Vec<(String, String)> = input
            .tags
            .clone()
            .unwrap_or_default()
            .into_iter()
            .map(|tag| (tag.key, tag.value))
            .collect();
        tags.sort();
```
...and the same re-ordered vector is what is written, at create_app_instance_bot.rs:328-330:
```
        if !tags.is_empty() {
            if let ::service_common::chime_tags::Tagged::TooManyTags(requested) =
                tag_directory.tag(&arn, tags)
```

The sibling path in the SAME crate that does NOT sort —
services/service-com-amazonaws-chimesdkidentity-chimeidentityservice/src/ops/tag_resource.rs:216-221:
```
        let pairs = input
            .tags
            .into_iter()
            .map(|tag| (tag.key, tag.value))
            .collect::<Vec<_>>();
        let outcome = tags.tag(&input.resource_arn, pairs);
```

Why the order decides the stored value (the merge is last-write-wins over the iteration order) —
services/common/src/chime_tags.rs:171-173 and :190-193:
```
    /// Apply `pairs` to `resource_arn`: a key the resource does not carry is added, and a
    /// key it already carries is RE-VALUED — tagging is a merge, not a replacement, so
    /// tags a previous call set are kept.
...
        let mut merged = self.tags.get(resource_arn).cloned().unwrap_or_default();
        for (key, value) in pairs {
            merged.insert(key, value);
        }
```

The identical sort+write pair also exists at create_app_instance.rs:175-186 / :270-272 and create_app_instance_user.rs:194-205 / :344-346.

Test coverage: services/service-com-amazonaws-chimesdkidentity-chimeidentityservice/tests/all/resource_tagging.rs exercises "two calls merging, the repeated key re-valued" (line 150) and "three create-time tags, one re-valued and one dropped" (line 265) — i.e. a key repeated across SEPARATE calls — but no case carries the same key twice inside ONE `Tags` list, so nothing pins the behaviour described here either way.

## Steps to Reproduce

1. CreateAppInstance to get an AppInstanceArn.
2. CreateAppInstanceBot under it with `Tags: [{"Key":"env","Value":"prod"},{"Key":"env","Value":"dev"}]` and a fresh ClientRequestToken.
3. ListTagsForResource with `arn=<the new AppInstanceBotArn>` — observe `env=prod`, the lexicographically largest value, not the last one the request carried.
4. Now TagResource on that same bot ARN with the identical list `[{"Key":"env","Value":"prod"},{"Key":"env","Value":"dev"}]`.
5. ListTagsForResource again — observe `env=dev`. The same two-pair list resolves to a different stored value depending on which of the crate's two write paths served it, contradicting the create handler's comment that "sorting here changes nothing a caller can read back".
6. Repeat with CreateAppInstance and CreateAppInstanceUser for the other two copies of the same code.
