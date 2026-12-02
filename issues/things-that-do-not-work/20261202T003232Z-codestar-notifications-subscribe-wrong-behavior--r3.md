Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: d33f9669607e6bbf12c37aad8245eaf7bc4a56ae

# Subscribe bumps LastModifiedTimestamp for a re-stated subscription that changes nothing, skipping the no-change guard its sibling mutators apply

_Filed: 2026-12-02T00:32:32Z_
_Operation: Subscribe | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `d33f9669607e6bbf12c37aad8245eaf7bc4a56ae`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`Subscribe` upserts the submitted target on the stored rule: an address the rule already carries keeps its single subscription and only has its `TargetType` re-stated. When the request re-states exactly what the rule already holds (same `TargetAddress`, same `TargetType`), nothing about the stored rule changes — `rule.targets` is byte-identical, and `register_target` keeps the existing subscription and its registration sequence — yet the handler assigns a fresh `last_modified_timestamp` unconditionally, outside the match that decides whether anything was written.

That contradicts the rule this crate states in its own comments and that its other mutators of the same struct follow: a write that modified nothing must leave `last_modified_timestamp` alone. `TagResource` guards the assignment behind `if merged != rule.tags`, `UntagResource` behind `if removed`, `Unsubscribe` — the direct counterpart of this very operation — behind `if detached`, and `DeleteTarget` only touches the rules that actually carried the address. `Subscribe` is the one target mutator with no guard, so a repeated subscribe of an unchanged target fabricates a modification that `DescribeNotificationRule` then serves to the next caller (the model describes the member as "The date and time the notification rule was most recently updated").

The path is reachable without any idempotency token: a tokenless `Subscribe` (or one with a fresh token) of an address+type the rule already holds runs straight through the `Some(existing)` branch. Only a replayed `ClientRequestToken` short-circuits earlier.

## Evidence

The unconditional write — `src/ops/subscribe.rs:230-246`:
```
            match rule
                .targets
                .iter_mut()
                .find(|existing| existing.target_address == target.target_address)
            {
                Some(existing) => existing.target_type = target.target_type.clone(),
                None => {
                    if rule.targets.len() >= st::MAX_TARGETS_PER_RULE {
                        return Err(misconfigured(format!(
                            "A notification rule carries at most {} targets",
                            st::MAX_TARGETS_PER_RULE
                        )));
                    }
                    rule.targets.push(target.clone());
                }
            }
            rule.last_modified_timestamp = st::now_timestamp();
```
(the last line is reached by both arms, including the arm that re-states a type the rule already holds).

The rule this crate states, from this same crate — `src/ops/tag_resource.rs:226-234`:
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
`src/ops/untag_resource.rs:230-236`:
```
        // Removing a key MODIFIES the rule, so the instant it reports as the one it was
        // most recently updated at moves to this write — the same step every other
        // mutator of a stored rule in this crate takes. A call that removed nothing
        // modified nothing, so that instant stays where it was.
        if removed {
            rule.last_modified_timestamp = st::now_timestamp();
        }
```
The direct counterpart operation, which does guard it — `src/ops/unsubscribe.rs:179-186`:
```
            let before = rule.targets.len();
            rule.targets
                .retain(|target| target.target_address != input.target_address);
            let detached = rule.targets.len() != before;
            if detached {
                rule.last_modified_timestamp = st::now_timestamp();
            }
```
That a re-stated subscription really writes nothing else — `src/state.rs:205-217` (`register_target`): "A subscription the registry already holds keeps the position it entered the registration order at ... a newly subscribed (address, type) pair takes the next position." with `let sequence = match held { Some(sequence) => sequence, None => self.take_sequence() };`, and `entry.subscriptions.entry(...).or_insert_with(...).rules.insert(rule_arn.to_string())` inserting into a set that already contains the ARN.

The write is observable — `src/ops/describe_notification_rule.rs:228`: `last_modified_timestamp: Some(rule.last_modified_timestamp),` for the member the model documents as `smithy_query(query="doc",shape="DescribeNotificationRuleResult",member="LastModifiedTimestamp")`: "The date and time the notification rule was most recently updated, in timestamp format."

Test coverage: no suite pins the Subscribe no-op case. `grep LastModifiedTimestamp tests/` yields only `tests/all/tag_resource.rs:692-908` — which pins BOTH sides for the tagging paths (`:785` "an unchanged tag map leaves LastModifiedTimestamp alone", `:908` "removing nothing leaves LastModifiedTimestamp alone") — and `tests/all/notification_rule_lifecycle.rs:2026` (`update_mutates_only_the_members_it_is_given`), whose six rows at `:1983-1999` all change something. The subscribe suites (`tests/all/notification_rule_lifecycle.rs:2658-2719`, `:1900-1974`) assert the attached address list and the error classes only, never the timestamp.

## Steps to Reproduce

1. POST /createNotificationRule with Name="subscribe-noop", Resource="arn:aws:codecommit:us-east-1:123456789012:MyRepo", DetailType="BASIC", EventTypeIds=["codecommit-repository-comments-on-commits"], Targets=[] -> 200; note the returned Arn.
2. POST /subscribe with {"Arn": arn, "Target": {"TargetType": "SNS", "TargetAddress": "arn:aws:sns:us-east-1:123456789012:topic"}} (no ClientRequestToken) -> 200. This is the real modification.
3. POST /describeNotificationRule with {"Arn": arn} and record LastModifiedTimestamp.
4. Sleep a few milliseconds so the clock is observably different (as tests/all/notification_rule_lifecycle.rs:2011 does).
5. POST /subscribe again with the IDENTICAL body (same address, same type, still no token) -> 200. The rule already holds that exact subscription, so nothing is added and no type changes.
6. POST /describeNotificationRule again: Targets, Name, Status, DetailType and EventTypes are all identical, but LastModifiedTimestamp has moved.
7. Compare with the siblings: POST /unsubscribe for an address the rule does not carry, POST /tagResource re-supplying the tag map the rule already holds, and POST /untagResource naming a key the rule does not hold all leave LastModifiedTimestamp where it was.
