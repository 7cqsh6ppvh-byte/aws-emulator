Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: d7cb387e87bf4c6063b5978e32f9c0454b811cfd

# A replayed Subscribe token answers 200 after the subscription's TargetType was replaced, without re-applying it

_Filed: 2026-11-30T19:53:45Z_
_Operation: Subscribe | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `d7cb387e87bf4c6063b5978e32f9c0454b811cfd`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The crate's idempotency record for `Subscribe` identifies the write it may replay by the rule ARN plus the target ADDRESS only (`IdempotentRequest::subscribed_address`), while the crate's own unit of a subscription is the (address, TargetType) pair. A later call that re-types the same address on the same rule (another `Subscribe` with a different `TargetType`, or an `UpdateNotificationRule` that replaces `Targets` keeping the address with another type) MOVES the registry subscription between types and overwrites `RuleTarget::target_type`, but it drops no address, so `unregister_target` / `forget_idempotent_subscriptions` is never called and the token keeps its memory.

Replaying the original `Subscribe` request then takes the early-return branch and answers HTTP 200 with the rule ARN while persisting NOTHING: the rule keeps the new type, so the association the replayed request asked for (address X with type SNS) does not exist after a success. The identical request WITHOUT the token would have set the type back. The handler's own comment and the suite that pins this rule both state the opposite invariant — a record may answer a replay only while the write it reports is still in the store, otherwise the replay must perform the write again.

## Evidence

The stated invariant, src/ops/subscribe.rs:256-262 (comment on the record it writes): "What this token wrote is the SUBSCRIPTION, so naming the address is what lets the store forget the token when that subscription is dropped: a replay then subscribes the address again instead of reporting an association the rule no longer carries."

The same rule in the test suite, tests/all/notification_rule_lifecycle.rs:2447-2451: "RULE: an idempotency record may answer a replay only while the write it reports is still in the store, so dropping a subscription forgets the `Subscribe` tokens that wrote it — the replayed token subscribes the address again instead of reporting an association the rule no longer carries". The `SUBSCRIPTION_REMOVALS` table it loops over covers `Unsubscribe`, `DeleteTarget`, a `Targets` replacement that DROPS the address, and rule removal — no row re-types a kept address.

What a subscription IS in this crate, src/state.rs:96-99: "The rules that subscribe ONE address with ONE `TargetType` — the unit a target listing reports, since a `TargetSummary` carries exactly one type for the address it names." And src/state.rs:188-191: "a rule restating an address with another type MOVES between that address's subscriptions rather than holding two of them".

The move that forgets nothing, src/state.rs:212-219 (inside `register_target`):
```
for (target_type, subscription) in entry.subscriptions.iter_mut() {
    if target_type != &target.target_type { subscription.rules.remove(rule_arn); }
}
entry.subscriptions.retain(|_, subscription| !subscription.rules.is_empty());
```
No call to `forget_idempotent_subscriptions` on this path, and the only forget is keyed on the address alone, src/state.rs:409-411:
```
ledger.retain(|_, record| {
    record.arn != rule_arn || record.subscribed_address.as_deref() != Some(address)
});
```

The type overwrite plus the stale replay, src/ops/subscribe.rs:230-235 `Some(existing) => existing.target_type = target.target_type.clone(),` and src/ops/subscribe.rs:191-205:
```
if let Some(previous) = store.idempotent_request(&region, Self::NAME, token) {
    if previous.fingerprint != fingerprint { ... }
    return Ok(SubscribeOutput { arn: Some(previous.arn.clone()) });
}
```

## Steps to Reproduce

1. POST /createNotificationRule with Name="retype-demo", Resource=arn:aws:codecommit:us-east-1:123456789012:MyRepo, DetailType=BASIC, EventTypeIds=["codecommit-repository-pull-request-created"], Targets=[] — note the returned Arn R.
2. POST /subscribe with {"Arn": R, "Target": {"TargetType": "SNS", "TargetAddress": X}, "ClientRequestToken": "t"} where X=arn:aws:sns:us-east-1:123456789012:topic — 200.
3. POST /subscribe with {"Arn": R, "Target": {"TargetType": "AWSChatbotSlack", "TargetAddress": X}} (no token) — 200; DescribeNotificationRule now reports X with TargetType=AWSChatbotSlack and ListTargets reports X only under AWSChatbotSlack, so the (X, SNS) subscription written in step 2 is gone from the store.
4. Replay step 2's request byte-for-byte (same token, same parameters) — 200 with Arn R.
5. POST /describeNotificationRule with {"Arn": R}: X is still reported with TargetType=AWSChatbotSlack. The replay answered success but persisted nothing, where the same request without `ClientRequestToken` would have set the type back to SNS.
