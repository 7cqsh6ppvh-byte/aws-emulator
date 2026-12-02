Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 1346a049102c9f5e6b96624a0603c99f45b0d532

# Two stale "[... only]" admission tables refuse configuration the model admits: Exclusions.ExcludeTags for a VOLUME policy, and CopyTags for a MultiAvailabilityZone policy

_Filed: 2026-12-02T03:47:21Z_
_Operation: UpdateLifecyclePolicy | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `1346a049102c9f5e6b96624a0603c99f45b0d532`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

Both write paths screen a request's configuration against two hand-built tables of "which policies may state this member", each derived from a quoted model sentence. Two of those quotations no longer match the model in this repo, and the code built on them refuses configuration the model documents as valid. Both tables are shared by `UpdateLifecyclePolicy` (src/ops/update_lifecycle_policy.rs:255-267 and :379-391) and `CreateLifecyclePolicy` (src/ops/create_lifecycle_policy.rs:231-248 and :445-457), so one fix per table covers both handlers.

CAUSE 1 — `Exclusions$ExcludeTags` is refused for every policy that targets volumes. `src/state/target_resource_type.rs` lists it as a member admitted for INSTANCE targets only, on the strength of a sentence the model does not carry: the module doc claims the member opens "[Default policies for EBS-backed AMIs only]" and reads "Specifies whether to exclude volumes that have specific tags". The model's actual sentence names no resource type at all — it restricts the member by policy KIND (default / MultiAvailabilityZone) and explicitly covers both resources ("the volumes or instances to exclude"). The model does make the distinction where it means it: the two sibling members `ExcludeBootVolumes` and `ExcludeVolumeTypes` do open "... for EBS snapshots only", which is what makes a VOLUME-target restriction right for THEM and wrong for `ExcludeTags`. Consequence: a default policy for EBS snapshots (`DefaultPolicy: VOLUME`, the kind the model documents as "creates snapshots of all volumes in the Region") can never exclude tagged volumes — the create is refused 400 InvalidRequestException, and an update adding the member to such a stored policy is refused too, leaving the policy unchanged.

CAUSE 2 — `CopyTags` is refused for a MultiAvailabilityZone policy. `DefaultPolicyOnlyParameters` is documented in src/state.rs as a set in which "every member below opens `[Default policies only]`, except `Exclusions`", and `DefaultPolicyOnlyRequest::admitted_nowhere` therefore clears exactly one member — `exclusions` — when the policy carries the MultiAvailabilityZone class. But `CreateLifecyclePolicyRequest$CopyTags` and `PolicyDetails$CopyTags` both open "[Default and MultiAvailabilityZone policies only]" in the model, exactly like `Exclusions`. So a MultiAvailabilityZone policy that states `CopyTags` — in the request body or inside `PolicyDetails` — is refused with "The parameter CopyTags is supported for default policies only.", although the member's own sentence admits it for that class.

In both cases nothing is stored and nothing is reported: the request is refused before the first write, so the caller has no way to configure a documented member of a documented policy.

## Evidence

MODEL, cause 1 — `smithy_query(query="doc", shape="Exclusions", member="ExcludeTags")`:
  "[Default and MultiAvailabilityZone policies only] Specifies the tags of the volumes or instances to exclude. Resources that have any of the specified tags are not targeted by the policy."
contrast the siblings, `smithy_query(query="shape", shape="Exclusions")`:
  `ExcludeBootVolumes`: "[Default and MultiAvailabilityZone policies for EBS snapshots only] Indicates whether to exclude volumes that are attached to instances as the boot volume"
  `ExcludeVolumeTypes`: "[Default and MultiAvailabilityZone policies for EBS snapshots only] Specifies the volume types to exclude"

CODE, cause 1 — services/service-com-amazonaws-dlm-dlm-20180112/src/state/target_resource_type.rs:59-62 (the sentence the table is built on, which the model does not carry):
```
//! * `Exclusions$ExcludeTags` — "[Default policies for EBS-backed AMIs only]
//!   Specifies whether to exclude volumes that have specific tags", so the
//!   policies that take it are the default policies for EBS-backed AMIs, which
//!   target instances.
```
and the table entry it produces, src/state/target_resource_type.rs:175-180:
```
    RestrictedMember {
        name: "ExcludeTags",
        admitted: INSTANCES_ONLY,
        container: None,
        stated: exclude_tags_stated,
    },
```
with `INSTANCES_ONLY` (:111) = `&[INSTANCE_TARGET]`, walked by `refused`/`admits` (src/state/configuration_members.rs:76-96) and reported by `target_resource_type_violation` (src/state/target_resource_type.rs:196-204). `UpdateLifecyclePolicy` runs it at src/ops/update_lifecycle_policy.rs:379-391 (`default_policy_resource_type: policy.default_policy_type.as_deref()`), `CreateLifecyclePolicy` at src/ops/create_lifecycle_policy.rs:445-457.

MODEL, cause 2 — `smithy_query(query="doc", shape="CreateLifecyclePolicyRequest", member="CopyTags")`:
  "[Default and MultiAvailabilityZone policies only] Indicates whether the policy should copy tags from the source resource to the snapshot or AMI. If you do not specify a value, the default is false."
and `smithy_query(query="shape", shape="PolicyDetails")`, member `CopyTags`: "[Default and MultiAvailabilityZone policies only] Indicates whether the policy should copy tags from the source resource to the snapshot or AMI."

CODE, cause 2 — services/service-com-amazonaws-dlm-dlm-20180112/src/state.rs:1505-1509:
```
/// `[... only]` sentence on each is what says which policies take it: every
/// member below opens `[Default policies only]`, except `Exclusions`, which is
/// "[Default and MultiAvailabilityZone policies only]" and is therefore the one
/// of them a MultiAvailabilityZone policy may state as well
```
and the single-member exemption it drives, src/state.rs:1725-1733:
```
    fn admitted_nowhere(
        &self,
        mut stated: DefaultPolicyOnlyParameters,
    ) -> DefaultPolicyOnlyParameters {
        if self.multi_availability_zone {
            stated.exclusions = false;
        }
        stated
    }
```
while `copy_tags` is a member of that same set (src/state.rs:1519-1527, read from the body at :1622-1624 and from the structure at :1539) and the refusal is `default_policy_only_parameters_refused` → "The {parameter} ... {is} supported for default policies only." (src/state.rs:1977-1998). Reached from `UpdateLifecyclePolicy` at src/ops/update_lifecycle_policy.rs:255-267 (`multi_availability_zone: crate::state::multi_availability_zone_policy(policy.policy_class.as_deref())`) and from `CreateLifecyclePolicy` at src/ops/create_lifecycle_policy.rs:231-248.

TEST COVERAGE (pins the wrong behaviour, with the misquote as its stated reason) — tests/all/policy_configuration_validation.rs:1601-1608:
```
/// Source: `smithy_query(query="shape", shape="Exclusions")` —
/// ... and `ExcludeTags` ("Specifies whether to exclude volumes that have
/// specific tags") opens "[Default policies for EBS snapshots only]".
```
(rows at :1644-1658 give `ExcludeTags` `admitted: "INSTANCE"`), asserted for a create at :1776-1787 and :1806 (`assert_refused_for_target(case, &answer, "VOLUME", &["ExcludeTags"])`) and for an update by `an_update_refuses_an_exclusion_the_default_policy_kind_does_not_admit` (:1823-1854). The CopyTags side is pinned by the crate's own "one of them" claim in tests/all/policy_class.rs:683-686: "`Exclusions` is \"[Default and MultiAvailabilityZone policies only]\", so a policy of the class states and reports it while the rest of that set ... stays refused for one".

## Steps to Reproduce

1. Cause 1, create: POST /policies with {"ExecutionRoleArn": "arn:aws:iam::000000000000:role/AWSDataLifecycleManagerDefaultRole", "Description": "snapshot default", "State": "ENABLED", "DefaultPolicy": "VOLUME", "Exclusions": {"ExcludeTags": [{"Key": "backup", "Value": "never"}]}} and observe 400 InvalidRequestException "The following parameter(s) are invalid for Resource Type {VOLUME}: ExcludeTags", although Exclusions$ExcludeTags is documented "[Default and MultiAvailabilityZone policies only] Specifies the tags of the volumes or instances to exclude" with no resource-type restriction
2. Cause 1, update: POST /policies with {"...": "...", "DefaultPolicy": "VOLUME"} (accepted), then PATCH /policies/{PolicyId} with {"Exclusions": {"ExcludeTags": [{"Key": "backup", "Value": "never"}]}} and observe the same 400; GET /policies/{PolicyId} shows PolicyDetails.Exclusions unchanged
3. Cause 2, create: POST /policies with {"ExecutionRoleArn": "arn:aws:iam::000000000000:role/AWSDataLifecycleManagerDefaultRole", "Description": "maz", "State": "ENABLED", "PolicyClass": "MULTI_AVAILABILITY_ZONE_POLICY", "CopyTags": true, "PolicyDetails": {"PolicyType": "EBS_SNAPSHOT_MANAGEMENT", "ResourceTypes": ["VOLUME"], "TargetTags": [{"Key": "tier", "Value": "prod"}], "Schedules": [{"CreateRule": {"Interval": 24, "IntervalUnit": "HOURS"}, "RetainRule": {"Count": 3}}]}} and observe 400 InvalidRequestException "The parameter CopyTags is supported for default policies only.", although CreateLifecyclePolicyRequest$CopyTags is documented "[Default and MultiAvailabilityZone policies only]"
4. Cause 2, update: create the same policy without CopyTags (accepted), then PATCH /policies/{PolicyId} with {"CopyTags": true} and observe the same refusal, with the stored policy left unchanged
5. Compare with the Exclusions member of the same set, which IS admitted for the class (tests/all/policy_class.rs:683-686), showing the exemption list in src/state.rs:1725-1733 is one member short
