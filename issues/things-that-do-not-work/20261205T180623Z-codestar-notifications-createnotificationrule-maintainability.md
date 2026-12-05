Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: c02a490fd49584857c3c81d7f1adee88582b11cf

# CreateNotificationRule builds the per-rule tag-bound refusal text inline instead of through state::over_tag_limit(), the crate's declared single text for the class

_Filed: 2026-12-05T18:06:23Z_
_Operation: CreateNotificationRule | Class: maintainability_

> _Note: this issue was identified against the code base at commit `c02a490fd49584857c3c81d7f1adee88582b11cf`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`crate::state::over_tag_limit()` exists precisely so that every path refusing the per-rule tag bound states it identically; its doc comment says so. `TagResource` and `UntagResource` both call it. `CreateNotificationRule` instead re-formats the same sentence from the same constant inline, so the crate now holds two copies of the same bound-refusal rendering that can drift apart (a change to the helper's wording would silently leave the create path behind).

The two renderings are currently byte-identical ("A notification rule holds at most 50 tags"), so routing the create path through the existing helper changes no response and no test.

## Evidence

The helper and its stated purpose, `src/state.rs:1029-1035`:
```
/// How this service states that a request would take a notification rule past
/// [`MAX_TAGS_PER_RULE`], or names more tag keys than one rule can hold: ONE text for the
/// class, so every tagging path states the bound the same way. It interpolates the bound
/// itself and nothing of the request.
pub fn over_tag_limit() -> String {
    format!("A notification rule holds at most {MAX_TAGS_PER_RULE} tags")
}
```

The two paths that use it — `src/ops/tag_resource.rs:135-140`:
```
fn over_tag_limit() -> TagResourceError {
    TagResourceErrorModeled::LimitExceededException(LimitExceededException {
        message: Some(crate::state::over_tag_limit()),
    })
    .into()
}
```
and `src/ops/untag_resource.rs:136-141`:
```
fn over_tag_limit() -> UntagResourceError {
    UntagResourceErrorModeled::LimitExceededException(LimitExceededException {
        message: Some(crate::state::over_tag_limit()),
    })
    .into()
}
```

The second copy, `src/ops/create_notification_rule.rs:221-233`:
```
        if tags.len() > st::MAX_TAGS_PER_RULE {
            return Err(
                CreateNotificationRuleErrorModeled::LimitExceededException(
                    LimitExceededException {
                        message: Some(format!(
                            "A notification rule holds at most {} tags",
                            st::MAX_TAGS_PER_RULE
                        )),
                    },
                )
                .into(),
            );
        }
```
Both renderings expand to the same string for the same constant, so the duplication is invisible today and only observable once one of them is edited.

Test coverage that must stay unchanged: `tests/all/tag_resource.rs:572-636` (`a_rule_holds_a_bounded_number_of_tags`, which reads `codestar::state::MAX_TAGS_PER_RULE` and asserts `LimitExceededException`) and the untag bound rows in the same suite; no test asserts the create path's message text, so swapping the inline `format!` for `crate::state::over_tag_limit()` leaves every response and every test byte-identical.

## Steps to Reproduce

1. Open src/state.rs:1029-1035 and read the doc: `over_tag_limit()` is declared the ONE text for the per-rule tag bound, "so every tagging path states the bound the same way".
2. Observe src/ops/tag_resource.rs:137 and src/ops/untag_resource.rs:138 calling `crate::state::over_tag_limit()`.
3. Observe src/ops/create_notification_rule.rs:225-228 re-formatting the identical sentence from `st::MAX_TAGS_PER_RULE` inline instead of calling the helper — two copies of one rendering, which can drift the moment either is edited.
