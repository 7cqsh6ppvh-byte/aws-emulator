Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: f00d16e8e471e07ac6d35ff544ac03f5d21434a7

# UpdateNotificationRule bumps LastModifiedTimestamp for a request that changes nothing, breaking the rule the crate states for every other rule mutator

_Filed: 2026-11-28T21:37:17Z_
_Operation: UpdateNotificationRule | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `f00d16e8e471e07ac6d35ff544ac03f5d21434a7`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

Every member of `UpdateNotificationRuleRequest` except `Arn` is optional (OPERATIONS.md:116 — `Arn` ... required, then `Name`, `Status`, `EventTypeIds`, `Targets`, `DetailType` all optional), so `{"Arn": "<rule arn>"}` is a legal request that asks for no change at all. The handler applies each `if let Some(..)` patch (none of them fire) and then assigns a fresh instant unconditionally, so a no-op call — and equally a call that re-states the values the rule already holds, e.g. `{"Arn": arn, "Status": "ENABLED"}` on an already-ENABLED rule — leaves the stored rule reporting a `LastModifiedTimestamp` that moved while nothing about the rule changed. `DescribeNotificationRule` serves that field, so the fabricated modification is observable to the next caller.

This contradicts a rule this crate states twice in its own comments and that three sibling mutators of the same struct follow: a write that modified nothing must leave `last_modified_timestamp` alone. `TagResource` guards the assignment behind `if merged != rule.tags`, `UntagResource` behind `if removed`, `Unsubscribe` behind `if detached`, and `DeleteTarget` only touches the rules that actually carried the address. `UpdateNotificationRule` is the one rule mutator that writes the instant whether or not it wrote anything else.

## Evidence

The unconditional write — `src/ops/update_notification_rule.rs:262-278`:
```
            if let Some(name) = input.name.clone() {
                rule.name = name;
            }
            if let Some(status) = input.status.clone() {
                rule.status = status;
            }
            if let Some(detail_type) = input.detail_type.clone() {
                rule.detail_type = detail_type;
            }
            if let Some(event_type_ids) = input.event_type_ids.clone() {
                rule.event_type_ids = event_type_ids;
            }
            if let Some(targets) = new_targets.clone() {
                rule.targets = targets;
            }
            rule.last_modified_timestamp = st::now_timestamp();
```
(no `if` guards that last line, and nothing above it refuses a request that carries only `Arn`).

The rule the crate states, with both quotes from this same crate:
`src/ops/tag_resource.rs:226-234`:
```
        // Tagging MODIFIES the rule, so a call that leaves it holding a different map
        // moves the instant the rule reports as the one it was most recently updated at —
        // the same step every other mutator of a stored rule in this crate takes. A call
        // that leaves the map exactly as it was modified nothing, so it leaves that
        // instant alone too, which is what keeps a repeated request at the same state.
        if merged != rule.tags {
            rule.tags = merged;
            rule.last_modified_timestamp = st::now_timestamp();
        }
```
`src/ops/untag_resource.rs:204-210`:
```
        // Removing a key MODIFIES the rule, so the instant it reports as the one it was
        // most recently updated at moves to this write — the same step every other
        // mutator of a stored rule in this crate takes. A call that removed nothing
        // modified nothing, so that instant stays where it was.
        if removed {
            rule.last_modified_timestamp = st::now_timestamp();
        }
```
The two other siblings that guard the same field:
`src/ops/unsubscribe.rs:182-186`:
```
            let detached = rule.targets.len() != before;
            if detached {
                rule.last_modified_timestamp = st::now_timestamp();
            }
```
`src/ops/delete_target.rs:173-178`:
```
        for arn in &subscribed {
            if let Some(rule) = store.rule_in_region_mut(&region, arn) {
                rule.targets
                    .retain(|target| target.target_address != input.target_address);
                rule.last_modified_timestamp = modified_at;
            }
```
The write is observable — `src/ops/describe_notification_rule.rs:228`: `last_modified_timestamp: Some(rule.last_modified_timestamp),` and the member the model describes, `smithy_query(query="doc",shape="DescribeNotificationRuleResult",member="LastModifiedTimestamp")`: "The date and time the notification rule was most recently updated, in timestamp format."

Test coverage: `tests/all/notification_rule_lifecycle.rs:1375-1427` (`update_mutates_only_the_members_it_is_given`) asserts `LastModifiedTimestamp must be bumped`, but every one of its six rows is a patch that really changes something (`"status only"`, `"detail type only"`, `"name only"`, `"event type ids only"`, `"targets only"`, `"several members at once"` — lines 1380-1396); no row sends `Arn` alone or re-states a held value, so no test pins the no-op case. The no-op side IS pinned for the tagging paths — `tests/all/tag_resource.rs:782` ("an unchanged tag map leaves LastModifiedTimestamp alone") and `tests/all/tag_resource.rs:905` ("removing nothing leaves LastModifiedTimestamp alone") — which is the rule `UpdateNotificationRule` breaks.

## Steps to Reproduce

1. POST /createNotificationRule with a well-formed body (e.g. Name=`noop-case`, Resource=`arn:aws:codecommit:us-east-1:123456789012:MyRepo`, DetailType=`BASIC`, EventTypeIds=[`codecommit-repository-comments-on-commits`], Targets=[]); note the returned `Arn`.
2. POST /describeNotificationRule with `{"Arn": arn}` and record `LastModifiedTimestamp`.
3. Sleep a few milliseconds so the clock is observably different (as tests/all/notification_rule_lifecycle.rs:1408 does).
4. POST /updateNotificationRule with `{"Arn": arn}` — every other member is optional, so this asks for no change. It answers 200 with `{}`.
5. POST /describeNotificationRule again: `Name`, `Status`, `DetailType`, `EventTypes` and `Targets` are all identical, but `LastModifiedTimestamp` has moved.
6. Repeat step 4 with `{"Arn": arn, "Status": "ENABLED"}` on the already-ENABLED rule: same result. Compare with POST /tagResource re-supplying the tag map the rule already holds, or POST /unsubscribe for an address the rule does not carry, both of which leave `LastModifiedTimestamp` where it was.
