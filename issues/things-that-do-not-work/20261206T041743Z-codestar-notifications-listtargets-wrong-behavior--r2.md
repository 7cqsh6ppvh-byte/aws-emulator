Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 3ed0786432622ce64c1ef908e8427bbd9ed3385f

# ListTargets narrows the account-wide target registry to the request's region, so a target DeleteTarget refuses to delete is invisible at the same endpoint

_Filed: 2026-12-06T04:17:43Z_
_Operation: ListTargets | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `3ed0786432622ce64c1ef908e8427bbd9ed3385f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

This crate holds a notification-rule target as an ACCOUNT-wide resource: the registry is keyed by `TargetAddress` alone, and `DeleteTarget` both counts and drops an address's associations across every region of the account. `ListTargets` is the one operation that reports that registry, and it alone narrows it to the subscriptions held by rules of the REQUEST'S region (`targets_in_region_order`). The two handlers therefore contradict each other at one and the same endpoint: for an address only another region's rule subscribes to, `ListTargets` reports no such target at all, while `DeleteTarget` at that same endpoint refuses the request with `ValidationException` "The target was not deleted because it is used by 2 notification rules." A caller served by that endpoint is told the target is in use by rules it cannot enumerate through the only listing the API offers, and the listing the model describes as being "for an Amazon Web Services account" omits it. Either the listing is account-wide (matching the registry, DeleteTarget and the model sentence) or the refusal count is regional — the crate currently does both, and the regional half is the listing.

## Evidence

Smithy (ListTargets operation documentation, via smithy_query(query="doc",shape="ListTargets")): "Returns a list of the notification rule targets for an Amazon Web Services account."

Smithy (DeleteTargetRequest$ForceUnsubscribeAll): "If set to TRUE, all associations between that target and every notification rule in your Amazon Web Services account are deleted."

Account-wide side, in this crate:
- src/state.rs:36-38: "The account-wide target registry, keyed by `TargetAddress`. A target exists for the account (with its own status), independently of how many rules use it."
- src/state.rs:287-293: "The ARNs of the rules of the ACCOUNT that subscribe to `address` ... an address's associations are held \"with every notification rule in your Amazon Web Services account\" — so the subscribers of one address are exactly the rules the registry entry names, with no region among them to narrow by." (`pub fn rules_subscribed_to`, src/state.rs:294)
- src/ops/delete_target.rs:161-167: "// Every rule of the ACCOUNT subscribing to the address, resolved once." / `let subscribed = store.rules_subscribed_to(&input.target_address);` / `if !subscribed.is_empty() && !input.force_unsubscribe_all { return Err(invalid(target_still_in_use(subscribed.len()))); }` with the text at src/ops/delete_target.rs:106-110: "The target was not deleted because it is used by {rules} {noun}."

Regional side, same crate:
- src/ops/list_targets.rs:178-179: `let matching: Vec<(u64, TargetSummary)> = store` / `.targets_in_region_order(&region)`
- src/state.rs:507-510: "A target listing is served by a regional endpoint, like every other listing this service answers, so a subscription only rules of another region hold is not among them." (`pub fn targets_in_region_order`)

Both sides are pinned by tests, which is what makes the contradiction observable rather than theoretical:
- tests/all/delete_target.rs:411-414: "RULE: the associations that refuse an unauthorised delete are the account's too, so an address only rules of OTHER regions subscribe to is refused rather than answered with a success that deletes nothing, and the refusal counts every subscribing rule of the account." (test `an_address_in_use_in_another_region_is_refused_without_the_force_member`, which signs the delete for `ca-central-1`, a region holding no subscriber, and asserts 400)
- tests/all/list_targets.rs:1068-1072: "// A region with no rule at all reports nothing for the address." ... "case {case:?}: an unused region reports no target, got {listed:?}" (test `each_region_reports_only_the_types_its_own_rules_subscribe`)

## Steps to Reproduce

1. Create a notification rule signed for us-east-1 and subscribe the target address arn:aws:sns:us-east-1:123456789012:cross-region-topic to it.
2. Create a second rule signed for eu-west-1 and subscribe the same address to it.
3. POST /listTargets signed for ca-central-1 (a region holding no rule): the response lists no target for that address (src/ops/list_targets.rs:179 -> state::targets_in_region_order filters to the signing region).
4. POST /deleteTarget signed for ca-central-1 with {"TargetAddress": "arn:aws:sns:us-east-1:123456789012:cross-region-topic"}: the response is 400 ValidationException "The target was not deleted because it is used by 2 notification rules..." (src/ops/delete_target.rs:163-167).
5. Observe that the same endpoint simultaneously reports that the target does not exist and that it is used by two notification rules.
