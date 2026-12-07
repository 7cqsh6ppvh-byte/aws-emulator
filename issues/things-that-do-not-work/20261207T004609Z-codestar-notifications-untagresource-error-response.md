Issue-Severity: LOW
Issue-Gap-Class: error-response
Issue-Commit: ddad8d42725979e9ef5e5e84c2ad7421c4148744

# The rule-ARN authorization census holds 6 of the 8 operations that apply the check — ListTagsForResource and UntagResource are omitted

_Filed: 2026-12-07T00:46:09Z_
_Operation: UntagResource | Class: error-response_

> _Note: this issue was identified against the code base at commit `ddad8d42725979e9ef5e5e84c2ad7421c4148744`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

Eight handlers in this crate run the same resource-based authorization check on the `Arn` they are given (`st::is_notification_rule_arn` -> 403 `AccessDeniedException`), and each of them states in its own header comment that the check is the one "which every operation addressing a rule by ARN applies before it looks one up".

The suite that asserts that rule — `tests/all/rule_arn_authorization.rs` — declares in its module doc that it crosses the malformed-ARN table with "every operation that carries the member", and its `RULE_ARN_OPERATIONS` table is commented "Every operation that names a notification rule by ARN". That table holds only 6 of the 8: `DescribeNotificationRule`, `DeleteNotificationRule`, `UpdateNotificationRule`, `Subscribe`, `Unsubscribe`, `TagResource`. `ListTagsForResource` and `UntagResource` — both of which do apply the check, at `src/ops/list_tags_for_resource.rs:151` and `src/ops/untag_resource.rs:197` — are absent, so the stated rule is asserted over a strict subset of the code that implements it.

The omission matters most for `UntagResource`, whose `Arn` is the only one of the eight that arrives as an `@httpLabel` in the URI (`POST /untagResource/{Arn}`) rather than in the JSON body, so its 403 answer travels a different plumbing path from every row the table does cover; nothing asserts that a value outside the notification-rule ARN form submitted on that path is answered 403 `AccessDeniedException` with `state::not_authorized_for`'s text. `ListTagsForResource`'s 403 answer is likewise unasserted (its suite covers only the well-formed-but-absent 404 case). Either handler's authorization branch could be deleted or reworded and the whole test target would still pass, while the three comments quoted below keep asserting that all eight paths answer alike.

## Evidence

The claim, in the suite that owns the rule:

- `tests/all/rule_arn_authorization.rs:5-12`: "//! The RULE: every operation that addresses a notification rule by ARN runs the resource-based authorization check FIRST, before it looks anything up — so a value outside the notification-rule ARN form ... the answer is HTTP 403 `AccessDeniedException` over fixed text either side of the ARN exactly as submitted."
- `tests/all/rule_arn_authorization.rs:14-18`: "//! Each suite asserts that rule over a TABLE: the rows differ in WHICH field of the ARN form the value breaks (the resource type, the service namespace, the partition, the region, the account, the resource prefix, trailing whitespace inside the id, no ARN at all) **crossed with every operation that carries the member**, rather than pinning the one malformed value an issue happened to quote."
- `tests/all/rule_arn_authorization.rs:54-63`, the census itself:
```rust
/// Every operation that names a notification rule by ARN, with a body that carries that
/// ARN and is otherwise well formed, so the ARN is the only thing under test.
const RULE_ARN_OPERATIONS: &[(&str, &str)] = &[
    ("DescribeNotificationRule", "/describeNotificationRule"),
    ("DeleteNotificationRule", "/deleteNotificationRule"),
    ("UpdateNotificationRule", "/updateNotificationRule"),
    ("Subscribe", "/subscribe"),
    ("Unsubscribe", "/unsubscribe"),
    ("TagResource", "/tagResource"),
];
```

The two operations the census omits, which apply exactly the same check:

- `src/ops/untag_resource.rs:194-199`:
```rust
        // Resource authorization comes FIRST, before any lookup: an `Arn` outside the
        // notification-rule form names no resource of this service, so nothing can
        // authorize the caller for it. A well-formed ARN no rule holds is the 404 below.
        if !st::is_notification_rule_arn(&input.arn) {
            return Err(not_authorized(&input.arn));
        }
```
- `src/ops/list_tags_for_resource.rs:148-153`: the same three-line comment and the same `if !st::is_notification_rule_arn(&input.arn) { return Err(not_authorized(&input.arn)); }`.
- `src/ops/untag_resource.rs:74-77` (repeated verbatim at `src/ops/list_tags_for_resource.rs:59-62`): "`AccessDeniedException` is widened in through `extra_errors`: this SERVICE models the shape (`@httpError 403` ...) and it is the answer the resource-based authorization check gives an `Arn` that names no notification rule, **which every operation addressing a rule by ARN applies before it looks one up**."

The eight handlers that apply it (`grep -rn is_notification_rule_arn src/ops/`): `update_notification_rule.rs:172`, `describe_notification_rule.rs:170`, `list_tags_for_resource.rs:151`, `untag_resource.rs:197`, `delete_notification_rule.rs:146`, `unsubscribe.rs:154`, `subscribe.rs:174`, `tag_resource.rs:196` — eight paths, six rows.

Existing coverage for the two omitted operations does not reach the 403: `tests/all/list_tags_for_resource.rs:486-506` asserts only the well-formed-but-absent answer (404 `ResourceNotFoundException` over `no_resource(&arn)`) for `ListTagsForResource` and `UntagResource`, and `tests/all/rule_arn_authorization.rs:209-227` (the companion well-formed table) omits both as well.

## Steps to Reproduce

1. Read `tests/all/rule_arn_authorization.rs:5-18`: the suite states the rule holds for "every operation that addresses a notification rule by ARN" and says the table is "crossed with every operation that carries the member".
2. Read the table it crosses at `tests/all/rule_arn_authorization.rs:56-63`: six operations.
3. Run `grep -rn 'is_notification_rule_arn' src/ops/`: eight handlers apply the check, including `src/ops/list_tags_for_resource.rs:151` and `src/ops/untag_resource.rs:197`.
4. Confirm neither omitted operation is covered elsewhere for the 403: `tests/all/list_tags_for_resource.rs:486-506` asserts 404 `ResourceNotFoundException` only, and `tests/all/rule_arn_authorization.rs:209-227` lists five operations for the well-formed-absent case.
5. Note that `UntagResource` carries its `Arn` as an `@httpLabel` (`POST /untagResource/{Arn}`, OPERATIONS.md:108-109), so its 403 path is the one row of the census that is not exercised by any body-carried ARN row either.
