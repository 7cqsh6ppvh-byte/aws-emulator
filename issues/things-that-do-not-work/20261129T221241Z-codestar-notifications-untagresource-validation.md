Issue-Severity: MEDIUM
Issue-Gap-Class: validation
Issue-Commit: 4851634cb9e8c14735939503aca788a138b8f19a

# UntagResource is the one tagging path that never applies the crate's reserved-tag-key test

_Filed: 2026-11-29T22:12:41Z_
_Operation: UntagResource | Class: validation_

> _Note: this issue was identified against the code base at commit `4851634cb9e8c14735939503aca788a138b8f19a`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`crate::state` states that the reserved-prefix test is applied by every tagging path of this service, and it supplies both halves of that rule as helpers: `is_reserved_tag_key` (the test) and `reserved_tag_keys` (the one refusal text for the class). `CreateNotificationRule` and `TagResource` both reach them through `rule_tags_from`. `UntagResource` — the third path that takes tag keys from a caller — calls neither: its handler checks only how MANY keys were named and then removes them by key, so `UntagResource?tagKeys=aws:owner` is answered 200 while `TagResource` with the very same key is refused 400 with the reserved-keys sentence. The handler skips a helper the crate already has, on exactly the input class the crate says that helper exists for, so the two tagging paths disagree about whether `aws:`-prefixed keys may be named at all.

## Evidence

The rule the crate states for the class, in the module both other tagging paths read it from:

services/service-com-amazonaws-codestarnotifications-codestarnotifications-20191015/src/state.rs:904-909
```
/// Whether a submitted tag key carries [`RESERVED_TAG_KEY_PREFIX`] — the one test every
/// tagging path applies to a key.
pub fn is_reserved_tag_key(key: &str) -> bool {
```
services/service-com-amazonaws-codestarnotifications-codestarnotifications-20191015/src/state.rs:911-914
```
/// How this service states that a request named tag keys it keeps for itself: ONE text
/// for the class, so every tagging path words the refusal the same way. The only variable
/// part is the list of submitted keys that carry the reserved prefix, in key order.
pub fn reserved_tag_keys(keys: &[String]) -> String {
```
The sibling that applies it — services/service-com-amazonaws-codestarnotifications-codestarnotifications-20191015/src/ops/tag_resource.rs:194-197:
```
        // The documented key rule ("Tag key names cannot start with \"aws\"") is the one
        // the create path applies to the same map, so it is applied — and worded — by the
        // same helper.
        let supplied = st::rule_tags_from(Some(&input.tags)).map_err(invalid)?;
```
The path that does not — services/service-com-amazonaws-codestarnotifications-codestarnotifications-20191015/src/ops/untag_resource.rs:176-203 (the only key-level work is the count bound, then removal; `is_reserved_tag_key` / `reserved_tag_keys` are never called in this file):
```
        if input.tag_keys.len() > st::MAX_TAGS_PER_RULE {
            return Err(over_tag_limit());
        }
        ...
        let mut removed = false;
        for key in &input.tag_keys {
            removed |= rule.tags.remove(key).is_some();
        }
```
Test coverage of the rule exists only for the two paths that apply it: tests/all/tag_resource.rs:351 `a_tag_key_carrying_the_reserved_prefix_is_refused_in_the_services_words` and tests/all/tag_resource.rs:509 `the_create_path_states_the_same_reserved_key_refusal` (and tests/all/notification_rule_lifecycle.rs:623 `a_reserved_tag_key_is_refused_and_an_allowed_one_is_kept`). No test exercises `aws:`-prefixed keys through `/untagResource/{Arn}`.

## Steps to Reproduce

1. POST /createNotificationRule with a valid Name/Resource/DetailType/EventTypeIds/Targets and no Tags; keep the returned Arn.
2. POST /tagResource with {"Arn": <arn>, "Tags": {"aws:owner": "x"}} — observe HTTP 400 ValidationException carrying "One or more of the following tag keys is reserved: [aws:owner]. Tag keys cannot begin with the characters \"aws:\". ..." (state.rs:914-921).
3. POST /untagResource/<url-encoded arn>?tagKeys=aws:owner — observe HTTP 200 and an empty body: the same reserved key is accepted by the sibling tagging path, which never calls is_reserved_tag_key.
