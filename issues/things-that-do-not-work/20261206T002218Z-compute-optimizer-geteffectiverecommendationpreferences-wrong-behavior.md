Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 658395eecde1182c35aa1cc5f2a6ee7e05ae474c

# externalMetricsPreference is resolved from the resource scope, although its own member doc limits it to the account and organization level

_Filed: 2026-12-06T00:22:18Z_
_Operation: GetEffectiveRecommendationPreferences | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `658395eecde1182c35aa1cc5f2a6ee7e05ae474c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

GetEffectiveRecommendationPreferences resolves EVERY output member through one scope-precedence walk that puts a `ResourceArn`-scoped record FIRST. That is correct for `enhancedInfrastructureMetrics`, `lookBackPeriod`, `utilizationPreferences` and `preferredResources`, whose model docs each say the member "Considers all applicable preferences that you might have set at the resource, account, and organization level".

It is wrong for `externalMetricsPreference`, the one member whose model doc names a NARROWER set of scopes: "Considers all applicable preferences that you might have set at the account and organization level" — no resource level. A `PutRecommendationPreferences` that stores `externalMetricsPreference` at a `ResourceArn` scope (which that write accepts: its only documented restriction is `resourceType=Ec2Instance`, and `request_rejection` enforces exactly that) is then reported back by this operation as the preference in effect, and it also OVERRIDES the account-level and organization-level records the member says are the ones considered. Where only a resource-scoped record exists, the member appears in the response at all, although no account- or organization-level preference was ever set — the condition the same doc says must answer with the member absent ("If the preference isn't applied to the recommendations already, then this object doesn't appear in the response").

The crate already holds the account-and-organization-only precedence this member needs, as its own separate helper pair (`account_scope_precedence` / `records_for_account`), used for resource types no `ResourceArn` scope can name — so no new rule has to be invented; the resolution of this one field has to read that list instead of the resource-first one.

## Evidence

The Smithy sentence that limits this member, GetEffectiveRecommendationPreferencesResponse$externalMetricsPreference (smithy_query query="doc"):

  "The provider of the external metrics recommendation preference. Considers all applicable preferences that you might have set at the account and organization level."
  "If the preference is applied in the latest recommendation refresh, an object with a valid source value appears in the response. If the preference isn't applied to the recommendations already, then this object doesn't appear in the response."

Contrast the sibling member of the SAME response, GetEffectiveRecommendationPreferencesResponse$enhancedInfrastructureMetrics, which does include the resource level:

  "Considers all applicable preferences that you might have set at the resource, account, and organization level."

The handler applies the resource-inclusive reading to every field — services/service-com-amazonaws-computeoptimizer-computeoptimizerservice/src/ops/get_effective_recommendation_preferences.rs:275-284:
```
        // "Considers all applicable preferences that you might have set at the resource,
        // account, and organization level": each field independently takes the value from
        // the most specific scope that sets it, and the service's documented default where
        // no record sets it. The resolution lives in `crate::state`
        // ([`crate::state::ComAmazonawsComputeoptimizerComputeoptimizerserviceState::effective_preferences`])
        ...
        let effective = guard.effective_preferences(&input.resource_arn, resource);
```
and reports the field straight off that one resolution — get_effective_recommendation_preferences.rs:295:
```
            external_metrics_preference: effective.external_metrics_preference,
```

The resolution that field comes from reads the resource-first list — src/state.rs:4241 and src/state.rs:4254-4257:
```
        let applicable = self.records_applying_to_resource(resource_arn, resource_type, account_id);
...
            external_metrics_preference: effective(|record| {
                record.external_metrics_preference.is_some()
            })
            .and_then(|record| record.external_metrics_preference.clone()),
```
and a `ResourceArn`-scoped record ranks ahead of everything in that list — src/state.rs:1226-1231:
```
fn scope_precedence(key: &PreferenceKey, arn: &str, account_id: &str) -> Option<u8> {
    match (key.scope_name.as_deref(), key.scope_value.as_deref()) {
        (Some(SCOPE_RESOURCE_ARN), Some(value)) if value == arn => Some(0),
        _ => account_scope_precedence(key, account_id),
    }
}
```

The write accepts such a record: PutRecommendationPreferences' only restriction on this member is the resource TYPE, not the scope — src/ops/put_recommendation_preferences.rs:382-387 and :567-569:
```
        (
            "ExternalMetricsPreference",
            input.external_metrics_preference.is_some(),
            EXTERNAL_METRICS_RESOURCE_TYPES,
            EXTERNAL_METRICS_RESOURCE_TYPES,
        ),
...
/// The `ResourceType` values an `externalMetricsPreference` may be set for: "This
/// preference can only be set for the Ec2Instance resource type."
const EXTERNAL_METRICS_RESOURCE_TYPES: &[&str] = &[crate::state::RESOURCE_TYPE_EC2_INSTANCE];
```

The account-and-organization-only precedence the crate ALREADY states, which this field is not resolved through — src/state.rs:1233-1244 and src/state.rs:4096-4105:
```
/// [`scope_precedence`] for a resource no `ResourceArn` scope can name — a `ResourceArn`
/// scope's "value must be the Amazon Resource Name (ARN) of an EC2 instance or an Auto
/// Scaling group" (`Scope$value`), so for any other resource type only the account-level
/// and organization-level records apply, in the same order they do above.
fn account_scope_precedence(key: &PreferenceKey, account_id: &str) -> Option<u8> {
...
    /// The stored records that apply to a resource of `resource_type` owned by
    /// `account_id`, MOST SPECIFIC FIRST — [`records_applying_to`] for a resource type no
    /// `ResourceArn` scope can name (see [`account_scope_precedence`]).
    pub fn records_for_account(
```

Test coverage: the current (resource-first) behaviour for THIS member is pinned, with no reason stated beyond the generic precedence, at tests/all/enrollment_and_preferences.rs:578-581:
```
    assert_eq!(
        effective["externalMetricsPreference"]["source"], "Dynatrace",
        "resource over account: the resource level value is reported, got {effective}"
    );
```
That assertion is the one the quoted model sentence contradicts, so it has to move with the fix. The member's absence when no record sets it is pinned separately and stays correct: tests/all/effective_status_preference_is_always_reported.rs:213-214 and tests/all/enrollment_and_preferences.rs:595-598.

## Steps to Reproduce

1. Boot the emulator with the Compute Optimizer service mounted and opt the account in: UpdateEnrollmentStatus(status=Active).
2. Pick an EC2 instance ARN I of the emulator account, e.g. arn:aws:ec2:us-east-1:<account>:instance/i-0123456789abcdef0.
3. Store an ACCOUNT-level external metrics preference: PutRecommendationPreferences {"resourceType":"Ec2Instance","scope":{"name":"AccountId","value":"<account>"},"externalMetricsPreference":{"source":"Datadog"}}.
4. Store a RESOURCE-level one for I: PutRecommendationPreferences {"resourceType":"Ec2Instance","scope":{"name":"ResourceArn","value":I},"externalMetricsPreference":{"source":"Dynatrace"}} — accepted 200.
5. Call GetEffectiveRecommendationPreferences {"resourceArn": I}.
6. Observe externalMetricsPreference.source = "Dynatrace" — the resource-level record. The member's own documentation says the value considers only the preferences set "at the account and organization level", so the account-level "Datadog" is what this member resolves to.
7. Now delete the account-level record (DeleteRecommendationPreferences with scope AccountId and recommendationPreferenceNames=["ExternalMetricsPreference"]) and re-read: the member is still reported as "Dynatrace", although no account- or organization-level preference is set at all and the same doc says the object then "doesn't appear in the response".
