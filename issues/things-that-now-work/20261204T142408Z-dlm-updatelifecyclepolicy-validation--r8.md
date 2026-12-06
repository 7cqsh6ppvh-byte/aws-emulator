Issue-Severity: MEDIUM
Issue-Gap-Class: validation
Issue-Commit: 46c78d0e4813dc5b8157a6f32d24c63e5e2e0b9e

# An update that states no PolicyDetails judges its body-level Exclusions against no target resource type, so a policy stores an exclusion the create refuses for it

_Filed: 2026-12-04T14:24:08Z_
_Operation: UpdateLifecyclePolicy | Class: validation_

> _Note: this issue was identified against the code base at commit `46c78d0e4813dc5b8157a6f32d24c63e5e2e0b9e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

Both write paths screen the configuration a request states against the resource type the policy TARGETS (`WrittenConfiguration::target_resource_type_violation`). The create feeds that rule the target the request states; the update feeds it only `policy.default_policy_type` (the DEFAULT-policy copy of the target) plus the REQUEST's replacement structure — never the target a non-default policy keeps inside its stored `PolicyDetails.ResourceTypes`.

So for an update that states NO `PolicyDetails` (a legal request: `PolicyId` is the only required member and every configuration member is optional), `targets()` comes back EMPTY for every policy that is not a default policy, and `target_resource_type_violation` returns `None` before looking at anything. The body-level `Exclusions` the same request then writes into the record is therefore stored unjudged — the one body-level configuration member a non-default policy may legally state, which the MultiAvailabilityZone class admits.

Result: the configuration the CREATE refuses for a policy (400 InvalidRequestException, "invalid for Resource Type {INSTANCE}") is accepted by an UPDATE of the very same policy, is written to the record, and is reported by every later read. The same handler's own comment claims the opposite — that the two facts the rule is judged on are "the policy's OWN" — and the helper it calls documents its target reading as "the same reading a stored policy's target is reported by (`LifecyclePolicyRecord::target_resource_types`)", which DOES read the stored `PolicyDetails.ResourceTypes`.

The policy-type half has the same hole (`managed_policy_type` falls back to `EBS_SNAPSHOT_MANAGEMENT` instead of the stored type when the request carries no structure, because `carry_over_policy_type` is only called for a request that states one), although no member of that table is readable from the request body today.

## Evidence

CODE, the update's own claim it then breaks — services/service-com-amazonaws-dlm-dlm-20180112/src/ops/update_lifecycle_policy.rs:365-386:
```
        // And, by the same rule as at create, which configuration members the
        // policy this update writes may state at all: a request may state none
        // that the resource type the policy TARGETS or the type it MANAGES
        // admits nowhere ("the set of valid parameters depends on the
        // combination of policy type and target resource type"), so an accepted
        // policy cannot be mutated into a shape AWS would never have created.
        // Both facts are the policy's OWN, neither of which an update can change
        // ...
        let configuration = crate::state::WrittenConfiguration {
            default_policy_resource_type: policy.default_policy_type.as_deref(),
            body_exclusions: input.exclusions.as_ref(),
            details: input.policy_details.as_ref(),
        };
```
`policy.default_policy_type` is `None` for every policy that is not a default policy (src/state.rs:805-811: "`DefaultPolicyTypeValues` (`INSTANCE` | `VOLUME`) for a default policy"), and `details` is `None` for a request that states no replacement configuration.

CODE, the rule then returning early — src/state/target_resource_type.rs:196-219:
```
    pub fn target_resource_type_violation(&self) -> Option<InvalidRequestException> {
        let targets = self.targets();
        if targets.is_empty() {
            return None;
        }
```
and `targets()`, whose own doc claims the reading it does not do:
```
    /// Every resource type the policy this request writes targets: the one kind
    /// of default policy it is, else the types its configuration's
    /// `ResourceTypes` names. ... the same reading a stored policy's target is
    /// reported by ([`super::LifecyclePolicyRecord::target_resource_types`]).
    fn targets(&self) -> Vec<&str> {
        if let Some(resource_type) = self.default_policy_resource_type {
            return vec![resource_type];
        }
        self.details
            .and_then(|details| details.resource_types.as_deref())
```

CODE, the sibling reading that DOES cover a custom policy — src/state.rs:1049-1057:
```
    pub fn target_resource_types(&self) -> Vec<String> {
        if self.default_policy {
            return self.default_policy_type.iter().cloned().collect();
        }
        self.policy_details
            .as_ref()
            .and_then(|details| details.resource_types.clone())
            .unwrap_or_default()
    }
```

CODE, the create judging the same body member against the target — src/ops/create_lifecycle_policy.rs:445-457:
```
        let configuration = crate::state::WrittenConfiguration {
            default_policy_resource_type: default_policy_kind.as_deref(),
            body_exclusions: input.exclusions.as_ref(),
            details: input.policy_details.as_ref(),
        };
        if let Some(refusal) = configuration
            .target_resource_type_violation()
```
(for a create the target comes from the request's own `PolicyDetails.ResourceTypes`, so `ExcludeBootVolumes` — `admitted: VOLUMES_ONLY`, src/state/target_resource_type.rs:163-168 — is refused for an INSTANCE-targeting policy.)

CODE, the unjudged write — src/ops/update_lifecycle_policy.rs:521-524:
```
        if let Some(exclusions) = input.exclusions {
            policy.exclusions = Some(exclusions);
            wrote_a_member = true;
        }
```
and the read that reports it, src/state.rs:860-865 (`reported.exclusions = self.exclusions.clone();`).

CODE, the same hole on the policy-type half — src/state/policy_type.rs:280-292:
```
    /// On an update the type the addressed policy holds is carried onto a
    /// replacement configuration stating none
    /// ([`super::carry_over_policy_type`]) before this runs, so the type read
    /// here is the policy's own either way.
    fn managed_policy_type(&self) -> &str {
        if let Some(resource_type) = self.default_policy_resource_type {
            return default_policy_managed_type(Some(resource_type));
        }
        self.details
            .and_then(|details| details.policy_type.as_deref())
            .unwrap_or(SNAPSHOT_POLICY_TYPE)
```
while that carry-over only runs for a request that carries a structure, src/ops/update_lifecycle_policy.rs:336-338:
```
        if let Some(details) = input.policy_details.as_mut() {
            crate::state::carry_over_policy_type(policy, details);
        }
```

TEST COVERAGE — the body-level `Exclusions` of a policy that is NOT a default policy is created and judged in tests/all/policy_class.rs:687-719 (`a_policy_of_the_class_states_the_exclusions_of_that_set_and_none_of_the_rest`, body `{"ExcludeBootVolumes": true, "ExcludeVolumeTypes": ["gp2"]}` on a VOLUME-targeting MultiAvailabilityZone policy), but that case never PATCHes the policy; the only update-side exclusion test, tests/all/policy_configuration_validation.rs:1823-1848, loops over `DEFAULT_POLICY_KINDS` alone (`create_request(case, json!({"DefaultPolicy": kind}))`), i.e. exactly the case where `policy.default_policy_type` is `Some`. The non-default body-only update path is untested.

## Steps to Reproduce

1. POST /policies signed for us-east-1 with {"ExecutionRoleArn": "arn:aws:iam::000000000000:role/AWSDataLifecycleManagerDefaultRole", "Description": "maz ami policy", "State": "ENABLED", "PolicyClass": "MULTI_AVAILABILITY_ZONE_POLICY", "Exclusions": {"ExcludeBootVolumes": true}, "PolicyDetails": {"PolicyType": "IMAGE_MANAGEMENT", "ResourceTypes": ["INSTANCE"], "TargetTags": [{"Key": "backup", "Value": "weekly"}], "Schedules": [{"Name": "weekly", "CreateRule": {"CronExpression": "cron(0 12 * * ? *)"}, "RetainRule": {"Count": 2}}]}} and observe 400 InvalidRequestException "The following parameter(s) are invalid for Resource Type {INSTANCE}: ExcludeBootVolumes" — the create judges the body-level exclusion against the target
2. POST the same body WITHOUT the "Exclusions" member and observe 200 with a PolicyId
3. PATCH /policies/{PolicyId} signed for us-east-1 with {"Exclusions": {"ExcludeBootVolumes": true}} (no PolicyDetails) and observe 200 instead of the same 400: src/state/target_resource_type.rs:198-200 returned early because `targets()` was empty (policy.default_policy_type is None and the request carries no PolicyDetails)
4. GET /policies/{PolicyId} and observe Policy.PolicyDetails.Exclusions.ExcludeBootVolumes = true on a policy whose PolicyDetails.ResourceTypes is ["INSTANCE"] — the exact combination step 1 refuses, now stored and reported
5. Repeat step 3 against a DEFAULT policy (create with {"DefaultPolicy": "INSTANCE"}, then PATCH {"Exclusions": {"ExcludeBootVolumes": true}}) and observe the 400 the update DOES answer, because that path alone receives the stored target via `default_policy_resource_type`
