Issue-Severity: MEDIUM
Issue-Gap-Class: error-response
Issue-Commit: 7e4f28b62d9878578ca31c5a438b8ef2593f7d7e

# The handler-applied TagMap maximum is refused in hand-written prose, contradicting this crate's own rule that a constraint a handler applies reads like one the walk applies

_Filed: 2026-12-03T20:29:36Z_
_Operation: TagResource | Class: error-response_

> _Note: this issue was identified against the code base at commit `7e4f28b62d9878578ca31c5a438b8ef2593f7d7e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`TagMap` carries exactly ONE modelled bound in this service: `@length 0..200` (`smithy_query(query="shape",shape="TagMap")` -> `"length": {"min": 0, "max": 200}`). This crate reports that one bound in TWO different message families, depending only on which layer happened to notice it:

* when the REQUEST map itself carries more than 200 entries, the centralized walk refuses it and this crate's own `override_refusal` formatter states it in the schema family's words — `[object has too many properties (found 201 but schema requires at most 200)]`;
* when the request map is within the bound but the MERGE would take the stored set past it, `TagResource` refuses it itself with prose this crate hand-writes — `"tags would take this resource past the maximum of 200 tags"` — which carries no `N validation error detected:` envelope, no `Value at 'tags' failed to satisfy constraint: …` clause, no `fieldList` requirement half rendered by the shared renderings, and never states the count.

That is the exact divergence the crate's own refusal-wording module declares cannot happen: `src/service/validation.rs` states that one rule covers every constrained member of every operation of this service, so "a constraint the walk applies and one a handler applies read alike". The crate already owns the renderer that satisfies that rule — `crate::state::pattern_validation_failure` routes a hand-applied `@pattern` through `aws_smithy_schema_server::Violation::message()` / `service_common::validation_message` precisely so a by-hand refusal is worded identically to a walk-applied one — and the merge-bound path does not call it; it calls `crate::state::field_validation_failure`, whose whole message is `format!("{member} {why}")`.

So a client that breaks the SAME modelled `TagMap` maximum gets two unrelated message families from one operation, and the two can drift independently.

## Evidence

Side A — the rule the crate states for its own refusals, services/service-com-amazonaws-notificationscontacts-notificationscontacts/src/service/validation.rs:23-26:
```
//! Nothing here is keyed to an operation or to a submitted value, so one rule covers every
//! constrained member of every operation of this service; the `@pattern`s this service has
//! to apply ITSELF (`crate::state::pattern_validation_failure`) are worded through the
//! same renderings, so a constraint the walk applies and one a handler applies read alike.
```

Side A2 — the walk's rendering of THIS bound, pinned by the crate's own unit test, src/service/validation.rs:102-115:
```
    /// A map over its entry maximum is stated by the schema layer, so its message is asked
    /// for before the per-member envelope and carries none of it.
    #[test]
    fn a_map_over_its_entry_maximum_is_stated_by_the_schema_layer() {
        let over = violation("tags", ViolationKind::MaxLength(200), Some("201 entries"));
        let stated =
            refused(&Refusal::Invalid(vec![over])).expect("a constraint refusal is stated");
        assert_eq!(
            stated.message,
            "[object has too many properties (found 201 but schema requires at most 200)]",
```
and on the wire, tests/all/refusal_wording.rs:316-334:
```
    for count in [MAX_TAGS + 1, MAX_TAGS + 7, 2 * MAX_TAGS] {
        let case = format!("a tag map of {count} entries on TagResource");
        let (status, body) = tag(&em, &arn, &generated(count)).await;
        ...
        let expected = too_many_properties(count, MAX_TAGS);
```

Side B — the handler applying the SAME modelled bound with its own prose, src/ops/tag_resource.rs:202-213:
```
        if contact.tags.len() + fresh_keys > crate::state::MAX_TAGS_PER_CONTACT {
            return Err(TagResourceErrorModeled::ValidationException(
                crate::state::field_validation_failure(
                    "tags",
                    &format!(
                        "would take this resource past the maximum of {} tags",
                        crate::state::MAX_TAGS_PER_CONTACT
                    ),
                ),
            )
            .into());
        }
```
That the bound it applies IS the modelled one, src/state.rs:113-119:
```
/// The most tags one email contact may carry at a time.
///
/// The modelled `TagMap` is `len 0..200` (`smithy_query(query="shape",shape="TagMap")`)
/// and `ListTagsForResourceResponse$tags` reports the stored set through that very
/// shape, so a set grown past the bound could not be reported: `TagResource` refuses a
/// merge that would exceed it rather than persisting one.
pub const MAX_TAGS_PER_CONTACT: usize = 200;
```
And what `field_validation_failure` renders — no envelope, no clause, no count, src/state.rs:763-772:
```
/// The modelled 400 blaming one named input member.
pub fn field_validation_failure(member: &str, why: &str) -> ValidationException {
    ValidationException {
        message: format!("{member} {why}"),
        reason: VALIDATION_REASON_FIELD.to_string(),
        field_list: Some(vec![ValidationExceptionField {
            name: member.to_string(),
            message: why.to_string(),
        }]),
    }
}
```
The renderer the rule points at, which this path skips, src/state.rs:812-832 (`pattern_validation_failure`): `let clause = violation.message(); ... ::service_common::validation_message::envelope_over(...)`.

Test coverage: the merge refusal is exercised by tests/all/resource_tag_writes.rs:534-543, which asserts ONLY the status and the error code and pins no message text:
```
        let (status, body) = tag(&em, &arn, &request).await;
        assert_eq!(
            status, 400,
            "case {case:?}: a merge past the maximum must be refused, got {status} / {body:?}"
        );
        assert_eq!(
            error_code(&body),
            "ValidationException",
```
so no existing test is tied to the current prose, while refusal_wording.rs:310-335 and validation.rs:105-115 pin the other family for the same bound.

## Steps to Reproduce

1. CreateEmailContact(name="full", emailAddress="full@example.com", tags={200 distinct key/value pairs}) -> 201, and note the returned arn.
2. TagResource(arn=<arn>, tags={"one-too-many": "x"}) -> 400 ValidationException whose message is "tags would take this resource past the maximum of 200 tags": no `N validation error detected:` envelope, no `Value at 'tags' failed to satisfy constraint: …` clause, and no count.
3. TagResource(arn=<arn>, tags={201 distinct key/value pairs}) -> 400 ValidationException whose message is "[object has too many properties (found 201 but schema requires at most 200)]" (pinned by tests/all/refusal_wording.rs:316-334).
4. Compare the two bodies: both refuse the same modelled `TagMap` `@length 0..200`, but only one is worded through the shared renderings that src/service/validation.rs:23-26 says every constraint refusal of this service — walk-applied or handler-applied — reads alike in.
