Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: 9ffbc9f0b5991707a5d5c57e216ab629405bd8d1

# The create-time `Tags` rule (fingerprint canonicalisation + shared-directory write and rollback) is implemented three times

_Filed: 2026-12-06T07:11:03Z_
_Operation: CreateAppInstance | Class: maintainability_

> _Note: this issue was identified against the code base at commit `9ffbc9f0b5991707a5d5c57e216ab629405bd8d1`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

This crate has three creates that accept `Tags` — `CreateAppInstance`, `CreateAppInstanceUser` and `CreateAppInstanceBot` — and each one writes out the SAME two-part rule by hand:

1. **Canonicalisation for the idempotency fingerprint.** The `TagList` is flattened to `(key, value)` pairs and SORTED, because "a tag set is unordered: the same tags in another order are the same request", and each pair is then pushed into the `request_fingerprint` field list as two separate length-prefixed fields. The same ~16 lines (code AND the identical explanatory comment) appear in all three handlers.
2. **The directory write and its refusal.** `chime_tags::tag(&arn, tags)` is called under the tag-directory guard, `Tagged::TooManyTags(requested)` rolls the just-stored resource back out of this service's store and answers the modelled `ResourceLimitExceededException` with `RESOURCE_LIMIT_EXCEEDED_CODE` and `too_many_tags_message(requested, &arn)`. The same block appears in all three handlers, differing only in which removal undoes the create (`app_instances.remove` / `remove_user` / `remove_bot`) and in the error-enum name.

The crate already centralises the *wording* and the *code* of that refusal (`crate::state::too_many_tags_message`, `crate::state::RESOURCE_LIMIT_EXCEEDED_CODE`) and the fingerprint *hashing* (`crate::state::request_fingerprint`) for exactly this reason — the three copies are what is left over, and they are the parts that can drift. Specifically, the SORT is a computation no test exercises (no row of `a_reused_token_replays_only_an_identical_request` presents the same tags in a different order), so a copy that stopped sorting would make one create answer `ConflictException` for a retry that the other two replay, with every existing test still green.

The three copies can be collapsed into one helper on `crate::state` — one that canonicalises the pairs for the fingerprint, and one that performs the directory merge and reports `Err(requested)` so each handler keeps its own one-line rollback and its own error enum. Every response body and every existing test stays byte-for-byte unchanged.

## Evidence

Copy 1 — services/service-com-amazonaws-chimesdkidentity-chimeidentityservice/src/ops/create_app_instance.rs:175-198:
```
        // `TagList` is `@length(min: 1)`, so the member is either absent or non-empty.
        // Sorted for the FINGERPRINT below, because a tag set is unordered: the same tags
        // in another order are the same request. ...
        let mut tags: Vec<(String, String)> = input
            .tags
            .unwrap_or_default()
            .into_iter()
            .map(|tag| (tag.key, tag.value))
            .collect();
        tags.sort();
        ...
            for (key, value) in &tags {
                fields.push(Some(key.as_str()));
                fields.push(Some(value.as_str()));
            }
            crate::state::request_fingerprint(&fields)
```
and create_app_instance.rs:270-289:
```
        if !tags.is_empty() {
            if let ::service_common::chime_tags::Tagged::TooManyTags(requested) =
                tag_directory.lock().tag(&arn, tags)
            {
                let _refused = state.app_instances.remove(&arn);
                return Err(
                    CreateAppInstanceErrorModeled::ResourceLimitExceededException(
                        ResourceLimitExceededException {
                            code: Some(crate::state::RESOURCE_LIMIT_EXCEEDED_CODE.to_string()),
                            message: Some(crate::state::too_many_tags_message(requested, &arn)),
```

Copy 2 — src/ops/create_app_instance_user.rs:194-231 (the same comment verbatim, the same `tags.sort();` at :205, the same pair-push loop at :226-229) and create_app_instance_user.rs:343-360:
```
        let mut tag_directory = tag_directory.lock();
        if !tags.is_empty() {
            if let ::service_common::chime_tags::Tagged::TooManyTags(requested) =
                tag_directory.tag(&arn, tags)
            {
                let _refused = state.remove_user(&arn);
                return Err(
                    CreateAppInstanceUserErrorModeled::ResourceLimitExceededException(
                        ResourceLimitExceededException {
                            code: Some(crate::state::RESOURCE_LIMIT_EXCEEDED_CODE.to_string()),
                            message: Some(crate::state::too_many_tags_message(requested, &arn)),
```

Copy 3 — src/ops/create_app_instance_bot.rs:188-227 (the same comment verbatim, `tags.sort();` at :200, the same pair-push loop at :222-225) and create_app_instance_bot.rs:327-345:
```
        let mut tag_directory = tag_directory.lock();
        if !tags.is_empty() {
            if let ::service_common::chime_tags::Tagged::TooManyTags(requested) =
                tag_directory.tag(&arn, tags)
            {
                let _refused = state.remove_bot(&arn);
                return Err(
                    CreateAppInstanceBotErrorModeled::ResourceLimitExceededException(
                        ResourceLimitExceededException {
                            code: Some(crate::state::RESOURCE_LIMIT_EXCEEDED_CODE.to_string()),
                            message: Some(crate::state::too_many_tags_message(requested, &arn)),
```

The crate already states that this refusal must be answered in ONE place — src/state/tagging_arn.rs:58-65:
```
/// One function because the shared directory refuses such a write the same way wherever it
/// is made — it stores nothing — and every route of this service that writes tags has to
/// report that refusal: the tagging call itself and each create that carries `Tags`.
```
so the message is shared while the branch that produces it is written three times.

Existing tests that cover all three copies and must stay unchanged:
- tests/all/resource_tagging.rs:455 `create_time_tags_answer_to_the_per_resource_maximum_the_tagging_routes_do`, which drives the 50-tag create for `TaggedCreate::Instance`, `TaggedCreate::User` and `TaggedCreate::Bot` (resource_tagging.rs:465-541) and asserts the refusal wording at resource_tagging.rs:546-553.
- tests/all/resource_tagging.rs:251 `tags_supplied_at_create_time_are_listed_and_can_be_changed`.
- tests/all/token_reuse_and_deleted_refusals.rs:149 `a_reused_token_replays_only_an_identical_request`, whose tag rows (`"a tag value changed"`, `"a tag added"`, `"the tags left out"` at token_reuse_and_deleted_refusals.rs:184-202 and `"a different tag set"` at :306-309) cover the fingerprint half — but no row reorders an unchanged tag set, so the duplicated `tags.sort()` is uncovered.

## Steps to Reproduce

1. Open src/ops/create_app_instance.rs:175-198, src/ops/create_app_instance_user.rs:194-231 and src/ops/create_app_instance_bot.rs:188-227 side by side: the tag flatten + `tags.sort()` + fingerprint-pair-push block and its explanatory comment are the same text three times.
2. Open src/ops/create_app_instance.rs:270-289, src/ops/create_app_instance_user.rs:343-360 and src/ops/create_app_instance_bot.rs:327-345: the `Tagged::TooManyTags(requested)` branch, the rollback and the `ResourceLimitExceededException { RESOURCE_LIMIT_EXCEEDED_CODE, too_many_tags_message(..) }` refusal are the same block three times, differing only in the removal call and the enum name.
3. Delete the `tags.sort();` line from ONE copy only (e.g. create_app_instance_bot.rs:200) and re-run `cargo test -p service-com-amazonaws-chimesdkidentity-chimeidentityservice`: every test still passes, yet `CreateAppInstanceBot` now answers `ConflictException` for a retry that presents the same tags in a different order while `CreateAppInstance` and `CreateAppInstanceUser` replay it — the drift the shared `too_many_tags_message`/`request_fingerprint` helpers exist to prevent.
4. Confirm the refusal half is already meant to live in one place: src/state/tagging_arn.rs:58-65 says every route of this service that writes tags — "the tagging call itself and each create that carries `Tags`" — reports that one refusal.
