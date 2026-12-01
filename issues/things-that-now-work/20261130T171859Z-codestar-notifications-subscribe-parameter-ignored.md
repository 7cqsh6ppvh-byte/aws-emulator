Issue-Severity: MEDIUM
Issue-Gap-Class: parameter-ignored
Issue-Commit: 38edd4e365188c5b39c7e4d72b688aa7ec95dc33

# A Subscribe token replayed after the address was re-typed answers 200 and drops the submitted Target, because register_target drops a subscription without forgetting the token that wrote it

_Filed: 2026-11-30T17:18:59Z_
_Operation: Subscribe | Class: parameter-ignored_

> _Note: this issue was identified against the code base at commit `38edd4e365188c5b39c7e4d72b688aa7ec95dc33`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`state::register_target` drops a rule's subscription INLINE when the same rule restates an address with another `TargetType` — it removes the rule from every other type's subscription and discards the emptied one — without going through `unregister_target`, which is the only function that calls `forget_idempotent_subscriptions`. So the `Subscribe` idempotency record that wrote the OLD (address, type) subscription survives the drop, even though the subscription it reports is no longer in the store.

Consequence: after `Subscribe` moves an address from `SNS` to `AWSChatbotSlack` on one rule, replaying the FIRST token with its original parameters takes the replay branch (`src/ops/subscribe.rs:190-206`) and answers 200 with the rule's ARN while writing nothing — the required, documented `Target` member the request carried is silently dropped and never stored, and the rule keeps the other type. The very same request WITHOUT the token (or with a fresh one) does perform the write (`existing.target_type = target.target_type.clone()`, `src/ops/subscribe.rs:235`). The caller is therefore told the `SNS` association exists while `DescribeNotificationRule` and `ListTargets` both report `AWSChatbotSlack`.

The same inline drop is reachable through `UpdateNotificationRule`: a `Targets` replacement that keeps an address but changes its type does not list that address in `removed` (`src/ops/update_notification_rule.rs:237-249`), so `unregister_target` is never called for it and the stale `Subscribe` record survives that path too.

The crate states the opposite invariant in three places (quoted below), and the four drop paths it enumerates omit this one.

## Evidence

The invariant the crate states for an idempotency record — `src/state.rs:123-133`:
```
    /// The `TargetAddress` the recorded call subscribed to `arn`, when what that call
    /// wrote was a SUBSCRIPTION rather than the resource itself.
    ///
    /// A record may only answer a replay while the write it reports is still in the
    /// store, so naming the subscription is what lets the store forget the record the
    /// moment that subscription is dropped — see
    /// [`...::unregister_target`].
```
The enumeration of the paths that drop a subscription, which omits `register_target`'s own type-change drop — `src/state.rs:238-241`:
```
    /// it lives here because every path that drops a subscription — `Unsubscribe`,
    /// `DeleteTarget`, a `Targets` replacement by `UpdateNotificationRule`, the removal
    /// of the rule itself — drops it through this one function.
```
`unregister_target` is the only caller of the forgetting helper — `src/state.rs:248-261`:
```
    pub fn unregister_target(&mut self, rule_arn: &str, address: &str) {
        if let Some(entry) = self.targets.get_mut(address) {
            ...
        }
        self.forget_idempotent_subscriptions(rule_arn, address);
    }
```
The inline drop in `register_target`, which calls nothing of the kind — `src/state.rs:187-190` and `:211-218`:
```
    /// A rule holds at most ONE subscription per address (see [`rule_targets_from`]), so a
    /// rule restating an address with another type MOVES between that address's
    /// subscriptions rather than holding two of them; the subscription it leaves behind
    /// lives on exactly as long as another rule still holds it.
...
        for (target_type, subscription) in entry.subscriptions.iter_mut() {
            if target_type != &target.target_type {
                subscription.rules.remove(rule_arn);
            }
        }
        entry
            .subscriptions
            .retain(|_, subscription| !subscription.rules.is_empty());
```
The replay branch that then answers without writing — `src/ops/subscribe.rs:190-206`:
```
        if let Some(token) = input.client_request_token.as_deref() {
            if let Some(previous) = store.idempotent_request(&region, Self::NAME, token) {
                if previous.fingerprint != fingerprint { ... }
                return Ok(SubscribeOutput {
                    arn: Some(previous.arn.clone()),
                });
            }
        }
```
and the record it reads, whose fingerprint is over the ARN, the TYPE and the address (`src/ops/subscribe.rs:171-175`) while `subscribed_address` names only the address (`src/ops/subscribe.rs:254-262`):
```
                st::IdempotentRequest {
                    arn: arn.clone(),
                    fingerprint,
                    // What this token wrote is the SUBSCRIPTION, so naming the address is
                    // what lets the store forget the token when that subscription is
                    // dropped: a replay then subscribes the address again instead of
                    // reporting an association the rule no longer carries.
                    subscribed_address: Some(target.target_address.clone()),
                }
```
Test coverage proving the gap is unpinned: the idempotency suite runs over exactly the three removal paths the doc enumerates — `tests/all/notification_rule_lifecycle.rs:2411-2436`:
```
const SUBSCRIPTION_REMOVALS: [(&str, SubscriptionRemoval, &str); 3] = [
    ("Unsubscribe, an SNS topic", SubscriptionRemoval::Unsubscribe, "SNS"),
    ("a forced DeleteTarget, a Slack client", SubscriptionRemoval::ForcedDeleteTarget, "AWSChatbotSlack"),
    ("a Targets replacement by UpdateNotificationRule, a Microsoft Teams client", SubscriptionRemoval::TargetsReplacedByUpdate, "AWSChatbotMicrosoftTeams"),
];

/// RULE: an idempotency record may answer a replay only while the write it reports is
/// still in the store, so dropping a subscription forgets the `Subscribe` tokens that
/// wrote it — the replayed token subscribes the address again instead of reporting an
/// association the rule no longer carries ...
```
and the test that does exercise a type change sends no token at all — `tests/all/list_targets.rs:946-948, 978-988`:
```
/// RULE: one rule holds at most one subscription per address, so re-subscribing an address
/// it already holds MOVES that rule's own subscription to the new type ...
            &json!({
                    "Arn": mover,
                    "Target": { "TargetType": target_type, "TargetAddress": SHARED },
                }),
```
So no test changes if the record is forgotten (or keyed by type) when the type-change path drops the subscription.

## Steps to Reproduce

1. POST /createNotificationRule signed for us-east-1 with Name "retype", Resource "arn:aws:codecommit:us-east-1:123456789012:MyRepo", DetailType BASIC, EventTypeIds ["codecommit-repository-pull-request-created"], Targets []. Note the returned Arn.
2. POST /subscribe with {"Arn": <Arn>, "Target": {"TargetType": "SNS", "TargetAddress": "arn:aws:sns:us-east-1:123456789012:shared"}, "ClientRequestToken": "t1"} — 200; the rule now holds the address under SNS.
3. POST /subscribe with the SAME Arn and address but {"TargetType": "AWSChatbotSlack"} and a different token "t2" — 200; register_target (src/state.rs:211-218) drops the SNS subscription inline, and forget_idempotent_subscriptions is never called, so the record for "t1" survives.
4. POST /describeNotificationRule with {"Arn": <Arn>}: Targets[0].TargetType is "AWSChatbotSlack" — the subscription token "t1" wrote is gone.
5. Replay step 2 verbatim (same Arn, same address, TargetType "SNS", token "t1"): the handler returns 200 with the Arn from the stale record (src/ops/subscribe.rs:190-206) and writes nothing.
6. POST /describeNotificationRule and /listTargets again: the address is still reported under "AWSChatbotSlack" — the replayed request's Target was dropped. Repeat step 5 with the token removed and the type IS set back to SNS, showing the replay turned a real write into a hollow 200.
