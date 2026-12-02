Issue-Severity: MEDIUM
Issue-Gap-Class: validation
Issue-Commit: 4154081471189cc3eb026b30e9d9d82b492f5fb9

# An AutoScalingGroup preference is accepted at a ResourceArn scope whose value is an EC2 instance ARN, storing a record no resource can ever inherit

_Filed: 2026-12-02T02:08:41Z_
_Operation: PutRecommendationPreferences | Class: validation_

> _Note: this issue was identified against the code base at commit `4154081471189cc3eb026b30e9d9d82b492f5fb9`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The model's `Scope` shape (and `PutRecommendationPreferences$scope`, which repeats it verbatim) states TWO conditions for an Auto Scaling group preference: the scope name must be `ResourceArn` AND the scope value must be the Auto Scaling group's ARN. `request_rejection` implements only the first half: it compares the scope NAME against `SCOPE_RESOURCE_ARN` and never looks at what the value names, while the shared `scope_rejection` admits either an EC2 instance ARN or an Auto Scaling group ARN for any `ResourceArn` scope (that is all `Scope$value` says generically).

So `PutRecommendationPreferences{resourceType: "AutoScalingGroup", scope: {name: "ResourceArn", value: <an EC2 instance ARN>}, lookBackPeriod: "DAYS_93"}` is answered 200 and STORED, although the rule the handler's own comment quotes refuses it. The record is then dead state: `records_applying_to_resource` first keeps only keys whose `resource_type` equals the resource's type, so the key is never considered for the instance the ARN names (type `Ec2Instance`); and for any Auto Scaling group `scope_precedence` matches a `ResourceArn` key only when `key.scope_value == arn`, so it is never considered for a group either. The stored record can apply to nothing, yet `GetRecommendationPreferences{resourceType: "AutoScalingGroup"}` reports it back as an Auto Scaling group preference set at that instance's ARN, so a caller is told a preference is in force that no recommendation will ever be generated under.

## Evidence

Smithy, `Scope` shape doc (also `PutRecommendationPreferencesRequest$scope`), quoted verbatim from smithy_query: "You cannot create recommendation preferences for Auto Scaling groups at the organization and account levels. You can create recommendation preferences for Auto Scaling groups only at the resource level by specifying a scope name of `ResourceArn` and a scope value of the Auto Scaling group Amazon Resource Name (ARN)."

The handler quotes that same sentence and then checks only the name — services/service-com-amazonaws-computeoptimizer-computeoptimizerservice/src/ops/put_recommendation_preferences.rs:348-359:
```
    // `scope`: "You cannot create recommendation preferences for Auto Scaling groups at
    // the organization and account levels. You can create recommendation preferences for
    // Auto Scaling groups only at the resource level by specifying a scope name of
    // ResourceArn and a scope value of the Auto Scaling group Amazon Resource Name (ARN)."
    ...
    if input.resource_type == crate::state::RESOURCE_TYPE_AUTO_SCALING_GROUP
        && scope_name != Some(crate::state::SCOPE_RESOURCE_ARN)
    {
        return Some(crate::state::AUTO_SCALING_GROUP_SCOPE_MESSAGE.to_string());
    }
```
The shared scope check it runs first admits either ARN form — src/state.rs:1208-1213:
```
        (Some(SCOPE_RESOURCE_ARN), Some(value)) if parse_resource_arn(value).is_none() => {
```
with `parse_resource_arn` accepting both kinds — src/state.rs:1163-1169: `("ec2", "instance") => RESOURCE_TYPE_EC2_INSTANCE, ("autoscaling", "autoScalingGroup") => RESOURCE_TYPE_AUTO_SCALING_GROUP`.

That the stored key can never apply — src/state.rs:4019-4025:
```
            .filter(|(key, _)| key.resource_type == resource_type)
            .filter_map(|(key, record)| {
                scope_precedence(key, resource_arn, account_id).map(|rank| (rank, record))
```
and src/state.rs:1226-1229: `(Some(SCOPE_RESOURCE_ARN), Some(value)) if value == arn => Some(0), _ => account_scope_precedence(...)`, whose `ResourceArn` arm falls through to `_ => None` (src/state.rs:1237-1242).

Test coverage: tests/all/client_refusal_wording.rs:242-304 only exercises the Organization/AccountId/absent scopes (`let scopes = [...]`, lines 251-261) and tests/all/harness.rs:1203-1209 always pairs `AutoScalingGroup` with `auto_scaling_group_arn("batch-tier")`, so nothing pins the accepted case.

## Steps to Reproduce

1. Start the emulator and call ComputeOptimizer UpdateEnrollmentStatus with status=Active.
2. Call PutRecommendationPreferences with {"resourceType":"AutoScalingGroup","scope":{"name":"ResourceArn","value":"arn:aws:ec2:us-east-1:000000000000:instance/i-0123456789abcdef0"},"lookBackPeriod":"DAYS_93"} — the request is answered 200 with an empty body, although the Scope documentation says an Auto Scaling group preference's scope value is the Auto Scaling group's ARN.
3. Call GetRecommendationPreferences with {"resourceType":"AutoScalingGroup"} — the record is reported back, scoped to the instance ARN.
4. Call GetEffectiveRecommendationPreferences for that same instance ARN and for any Auto Scaling group ARN — neither reports the stored DAYS_93, because the key matches no resource at all: the preference exists only as unreachable state.
