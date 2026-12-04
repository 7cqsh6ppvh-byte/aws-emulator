Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: d96f094e87c8fc134d15d105d51e93191ec07254

# Rule-name uniqueness is enforced per region, while the model and the service's own refusal state it is per account

_Filed: 2026-11-30T16:09:00Z_
_Operation: CreateNotificationRule | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `d96f094e87c8fc134d15d105d51e93191ec07254`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`CreateNotificationRule` checks the name-uniqueness index with a key that includes the request's signing REGION (`st::rule_name_key(&region, &input.name)`), so the very same `Name` can be created once per region and only a second create in the SAME region is refused. The model documents the scope as the ACCOUNT, and the text this service answers the conflict with — the crate's own `RULE_NAME_ALREADY_IN_USE` constant, returned by this handler — says the same thing: names must be unique "within an AWS account". So the handler refuses a request citing an account-wide rule it does not implement, and accepts the duplicate name it says it forbids as soon as the caller signs for another region. `UpdateNotificationRule`'s rename check keys the same index the same way, so the rename path diverges from the documented scope identically.

## Evidence

Model (smithy_query doc, CreateNotificationRuleRequest$Name): "The name for the notification rule. Notification rule names must be unique in your Amazon Web Services account." and smithy_query doc, ResourceAlreadyExistsException: "A resource with the same name or ID already exists. Notification rule names must be unique in your Amazon Web Services account."

Handler, services/service-com-amazonaws-codestarnotifications-codestarnotifications-20191015/src/ops/create_notification_rule.rs:287-301:
```
        if store
            .rule_names
            .contains_key(&st::rule_name_key(&region, &input.name))
        {
            return Err(
                CreateNotificationRuleErrorModeled::ResourceAlreadyExistsException(
                    ResourceAlreadyExistsException {
                        message: Some(st::RULE_NAME_ALREADY_IN_USE.to_string()),
```
The key is region-scoped — src/state.rs:468-472:
```
pub fn rule_name_key(region: &str, name: &str) -> String {
    format!("{region}\u{1f}{name}")
```
and src/state.rs:19-23 states the chosen scope: "`Name` -> rule ARN, keyed per REGION: a notification rule is a regional resource, so the name it must be unique against is the one taken in the region the request was signed for."

The other side of the repo inconsistency — the message this same handler returns, src/state.rs:668-672:
```
pub const RULE_NAME_ALREADY_IN_USE: &str =
    "The notification rule was not created because another notification rule already \
     exists with the same name. Notification rule names must be unique within an AWS \
     account. ...";
```
The same region-scoped key is used by the rename path, src/ops/update_notification_rule.rs:223-233 (`store.rule_names.contains_key(&st::rule_name_key(&region, name))` -> `invalid(st::RULE_NAME_ALREADY_IN_USE)`).

Test coverage: tests/all/notification_rule_lifecycle.rs:1537-1555 pins the current per-region behaviour ("case {region:?}: the same name is free in each region" for us-east-1/eu-west-1/ap-southeast-2, 409 only for the second create in one region); tests/all/error_message_rules.rs:33-37 pins the account-wide wording of the refusal. The reason the test states ("A notification rule is a REGIONAL resource", line 1522) is exactly what the quoted model sentences contradict.

## Steps to Reproduce

1. Sign a CreateNotificationRule request for us-east-1: POST /createNotificationRule {"Name":"shared-name","Resource":"arn:aws:codecommit:us-east-1:123456789012:MyRepo","DetailType":"BASIC","EventTypeIds":["codecommit-repository-pull-request-created"],"Targets":[]} => 200 with an Arn.
2. Send the identical body signed for eu-west-1 => 200 and a second rule carrying the same Name, although the model says "Notification rule names must be unique in your Amazon Web Services account".
3. Send the identical body signed for us-east-1 again => 409 ResourceAlreadyExistsException whose message states "Notification rule names must be unique within an AWS account" — the account-wide rule step 2 just violated.
