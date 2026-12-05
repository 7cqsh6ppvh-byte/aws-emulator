Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: dd2ce936f520df30d6f460ba37dade183dd57fe5

# A policy created with both DefaultPolicy and PolicyClass=MULTI_AVAILABILITY_ZONE_POLICY is stored as a hybrid: the MultiAvailabilityZone-only rules are skipped, CrossRegionCopyTargets is accepted, and the read reports DefaultPolicy: true for a MultiAvailabilityZone policy

_Filed: 2026-12-01T18:37:28Z_
_Operation: CreateLifecyclePolicy | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `dd2ce936f520df30d6f460ba37dade183dd57fe5`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

This crate treats "a default policy" and "a MultiAvailabilityZone policy" as two distinct kinds of policy (src/state.rs:1969-1972: "whose sentence names the MultiAvailabilityZone class beside the default ones, so a policy of any OTHER kind has nowhere to carry one of them"), and the model says the same: LifecyclePolicy$DefaultPolicy reports `false` when "the policy is a custom policy or a MultiAvailabilityZone policy".

But nothing on the create path decides between them. `is_default` is read from `DefaultPolicy`/`PolicyLanguage` alone (src/ops/create_lifecycle_policy.rs:219-220) and `PolicyClass` is "stored as it stands" (src/ops/create_lifecycle_policy.rs:585-588), so a single create may state both, and the record then carries `default_policy = true` AND `policy_class = Some(MULTI_AVAILABILITY_ZONE_POLICY)`. Three consequences, all of them wrong against text the crate itself quotes:

1. `DefaultPolicyOnlyRequest::violation` applies the "[Default policies only]" refusal only inside `if !self.default_396policy` (src/state.rs:1698-1704), so for such a policy `CrossRegionCopyTargets` is ACCEPTED — the one member whose model sentence tells a MultiAvailabilityZone policy to "Use CrossRegionCopyConfiguration instead", and which this crate's own test asserts "stays refused for one".
2. `MultiAvailabilityZoneOnlyRequest::violation` sees `multi_availability_zone = true`, so `CrossRegionCopyConfiguration` is accepted too. The record therefore holds BOTH cross-Region copy members, and `effective_policy_details` reports both (src/state.rs:879-888) — two mutually exclusive statements of the same setting on one policy.
3. `GetLifecyclePolicy` / `GetLifecyclePolicies` report `DefaultPolicy: true` beside `PolicyClass: MULTI_AVAILABILITY_ZONE_POLICY` (src/state.rs:1121,1125 and 1141,1143), which the modelled member says is reported `false` for a MultiAvailabilityZone policy.

The same hole exists on the update path, which feeds the identical structs from the stored policy (src/ops/update_lifecycle_policy.rs:255-295): an update of such a policy may state `CrossRegionCopyTargets` for the same reason.

## Evidence

Smithy, `smithy_query(query="shape", shape="LifecyclePolicy")`, member `DefaultPolicy`: "Indicates whether the policy is a default lifecycle policy or a custom lifecycle policy. <code>true</code> - the policy is a default policy. <code>false</code> - the policy is a custom policy **or a MultiAvailabilityZone policy**."

Smithy, `smithy_query(query="doc", shape="CreateLifecyclePolicyRequest", member="CrossRegionCopyTargets")`: "[Default policies only] Specifies destination Regions for snapshot or AMI copies. ... **[MultiAvailabilityZone policies only] Use <code>CrossRegionCopyConfiguration</code> instead.**"

The rule as this crate states it — services/service-com-amazonaws-dlm-dlm-20180112/tests/all/policy_class.rs:683-686:
```
/// RULE, the other member the class admits — `Exclusions` is "[Default and
/// MultiAvailabilityZone policies only]", so a policy of the class states and
/// reports it while the rest of that set, `CrossRegionCopyTargets` included,
/// stays refused for one ("Use CrossRegionCopyConfiguration instead").
```
and the case it covers (policy_class.rs:723-724) carries no `DefaultPolicy`, so only the custom-MAZ side is exercised:
```
    let others: Vec<(&str, &str, Value)> = vec![
        ("CrossRegionCopyTargets", "us-west-2", json!([{"TargetRegion": "us-east-1"}])),
```

The code that skips that rule for a default policy — services/service-com-amazonaws-dlm-dlm-20180112/src/state.rs:1698-1706:
```
    pub fn violation(&self) -> Option<InvalidRequestException> {
        if !self.default_policy {
            let refused = self.stated_names();
            if !refused.is_empty() {
                return Some(default_policy_only_parameters_refused(&refused));
            }
        }
        let duplicated = self.duplicated_body_names();
        (!duplicated.is_empty()).then(|| configuration_stated_twice(&duplicated))
```

The read projection contradicting its own comment — services/service-com-amazonaws-dlm-dlm-20180112/src/state.rs:879-887:
```
        details.cross_region_copy_targets = (!self.cross_region_copy_targets.is_empty())
            .then(|| self.cross_region_copy_targets.clone());
        details.exclusions = self.exclusions.clone();
        // A default policy states its cross-Region copies as
        // `CrossRegionCopyTargets` above; the member a MultiAvailabilityZone
        // policy states instead is refused for one, so it holds none and the
        // read reports none.
        details.cross_region_copy_configuration =
            self.cross_region_copy_configuration.clone();
```
The comment's premise ("refused for one") is false precisely for a default policy of that class, and the line under it reports the member anyway.

The create storing both facts unreconciled — src/ops/create_lifecycle_policy.rs:219-220 and 576-588:
```
        let is_default = input.default_policy.is_some()
            || policy_language_is_simplified(input.policy_details.as_ref());
...
            default_policy: is_default,
...
            policy_class: input.policy_class,
```

The same structs on the update path — src/ops/update_lifecycle_policy.rs:255-263:
```
        if let Some(refusal) = (crate::state::DefaultPolicyOnlyRequest {
            default_policy: policy.default_policy,
            body: input.default_policy_only_body_parameters(),
            details: input.policy_details.as_ref(),
            multi_availability_zone: crate::state::multi_availability_zone_policy(
                policy.policy_class.as_deref(),
            ),
```

Test coverage: tests/all/policy_class.rs exercises the class on custom policies and on "a default VOLUME policy, which states no class" (policy_class.rs:271-274) — no test in the crate states a reason for admitting a policy that is both a default policy and a MultiAvailabilityZone policy, and no comment claims one.

## Steps to Reproduce

1. POST /policies signed for us-east-1 with body {"ExecutionRoleArn": "arn:aws:iam::000000000000:role/AWSDataLifecycleManagerDefaultRole", "Description": "maz default", "State": "ENABLED", "DefaultPolicy": "VOLUME", "PolicyClass": "MULTI_AVAILABILITY_ZONE_POLICY", "CrossRegionCopyTargets": [{"TargetRegion": "us-west-2"}], "CrossRegionCopyConfiguration": {"CopyInterval": {"Interval": 1, "IntervalUnit": "HOURS"}, "Destinations": [{"TargetRegion": "eu-west-1"}]}}
2. Observe HTTP 200 and a minted PolicyId, although `CrossRegionCopyTargets` is the member the model tells a MultiAvailabilityZone policy to state as `CrossRegionCopyConfiguration` instead — the identical request without "DefaultPolicy": "VOLUME" is refused 400 InvalidRequestException naming CrossRegionCopyTargets (the case tests/all/policy_class.rs:723-724 pins)
3. GET /policies/{PolicyId} and observe `Policy.DefaultPolicy: true` reported beside `Policy.PolicyClass: "MULTI_AVAILABILITY_ZONE_POLICY"`, while LifecyclePolicy$DefaultPolicy documents `false` for "a custom policy or a MultiAvailabilityZone policy"
4. In the same response observe `Policy.PolicyDetails` reporting BOTH `CrossRegionCopyTargets` and `CrossRegionCopyConfiguration`, contradicting the comment at src/state.rs:882-885 that a default policy "holds none" of the latter "and the read reports none"
5. GET /policies?policyClass=MULTI_AVAILABILITY_ZONE_POLICY and GET /policies?defaultPolicyType=VOLUME and observe the same policy selected by both filters
6. PATCH /policies/{PolicyId} with {"CrossRegionCopyTargets": [{"TargetRegion": "ap-south-1"}]} and observe HTTP 200 — the update path skips the same rule for the same reason
