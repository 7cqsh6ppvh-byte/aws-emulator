Issue-Severity: MEDIUM
Issue-Gap-Class: error-response
Issue-Commit: d20b9e69773cf3447cf2aedd997714432f8fbc70

# The member-admission refusals name a nested PolicyDetails member by its bare shape member name, breaking the crate's own one-convention parameter-naming rule

_Filed: 2026-12-01T02:04:06Z_
_Operation: CreateLifecyclePolicy | Class: error-response_

> _Note: this issue was identified against the code base at commit `d20b9e69773cf3447cf2aedd997714432f8fbc70`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

This crate states ONE convention for how an `InvalidRequestException` names a refused parameter: the model's own member name, qualified by the structure that carries it, with a list element subscripted onto its collection — `PolicyDetails.Schedules`, `PolicyDetails.Schedules[1].CreateRule.Interval`. Three of the four refusal families follow it: the pre-handler constraint walk (`crate::service::parameter_name`), the `[Default policies only]` refusals (`DefaultPolicyOnlyParameters::stated_names(POLICY_DETAILS_PREFIX)`) and the custom-policy-only refusal (`custom_policy_only_parameters_in_policy_details`, which prefixes every name with `POLICY_DETAILS_PREFIX`), as do the schedule-rule refusals (`schedule_path` + the nested member).

The fourth family — the two member-admission tables that judge which members the policy's TARGET resource type and its POLICY TYPE admit — names the very same members BARE. `WrittenConfiguration::refused` maps each refused table entry through `member.name.to_string()` with no prefix and no path, so `parameters_invalid_for` renders `Schedules`, `ResourceTypes`, `TargetTags`, `Parameters`, `EventSource`, `Actions`, `ResourceLocations`, `Scripts`, `Location`, `Target`, `ShareRules`, `FastRestoreRule`, `DeprecateRule`, `ArchiveRule`, `NoReboot`, `ExcludeBootVolume`, `ExcludeDataVolumeTags`, `ExcludeBootVolumes`, `ExcludeVolumeTypes`, `ExcludeTags`.

The consequences are concrete, on one operation:

1. SEVEN member names are reachable from BOTH families on the same operation and are spelled two ways. `PolicyDetails$Schedules` is reported as `PolicyDetails.Schedules` when it is refused for the KIND of policy (`custom_policy_only_violation`) and as `Schedules` when it is refused for the policy TYPE (`policy_type_violation`). The same holds for `ResourceTypes`, `ResourceLocations`, `TargetTags`, `Parameters`, `EventSource` and `Actions`.
2. A member nested two or three levels down is unlocatable. `CreateRule$Scripts` is refused as `Scripts`, while the schedule-rule refusals on the same operation name its sibling as `PolicyDetails.Schedules[1].CreateRule.Interval`. A caller reading `Scripts` is given neither the schedule nor the rule to correct — and unlike every other schedule refusal in the crate, the message does not even name the schedule.
3. Three of the bare names are AMBIGUOUS in the model. `DeprecateRule` is matched by `deprecate_rule_stated`, whose own comment says one table entry judges both `Schedule$DeprecateRule` and `CrossRegionCopyRule$DeprecateRule`; `Target` is matched by `copy_rule_target_stated` on `CrossRegionCopyRule$Target`, while the model also declares `CrossRegionCopyAction$Target`; `ArchiveRule` carries a nested `RetainRule.RetentionArchiveTier`. The refusal cannot tell the caller which occurrence it refused.

The defect is the naming, not the class or status: these refusals are correctly `InvalidRequestException` / 400 / `Code: InvalidParameter`. The two write paths share the one helper, so both answer the inconsistent names; it is filed on CreateLifecyclePolicy because that is the path that refuses first and the one whose refusal a caller meets before any policy exists.

## Evidence

The rule the crate states for itself — services/service-com-amazonaws-dlm-dlm-20180112/src/state.rs:1627-1639:
```
/// How a parameter name this service reports points at ONE element of a
/// collection: the collection member's own name, SUBSCRIPTED by the key that
/// picks the element out of it ...
///
/// Every layer that names a refused parameter spells an element through here —
/// the constraint walk's path as `crate::service` renders it, and the
/// cross-member rules below — so one element of one collection is named one way
/// in `Message` and in `RequiredParameters` whichever of them refused the
/// request, and a caller needs one convention to find the field it must correct.
pub fn collection_element(collection: &str, key: &str) -> String {
    format!("{collection}[{key}]")
}
```
and the prefix that carries the other half of it — state.rs:1364-1368:
```
/// The prefix [`DefaultPolicyOnlyParameters::stated_names`] qualifies a member
/// stated inside the `PolicyDetails` configuration structure with, so a refusal
/// tells a caller WHERE it stated the parameter. ...
pub const POLICY_DETAILS_PREFIX: &str = "PolicyDetails.";
```

SIDE A — the family that FOLLOWS the convention, state.rs:1862-1881 (`custom_policy_only_parameters_in_policy_details`):
```
    [
        (RESOURCE_TYPES_MEMBER, details.resource_types.is_some()),
        ("ResourceLocations", details.resource_locations.is_some()),
        ("TargetTags", details.target_tags.is_some()),
        (SCHEDULES_MEMBER, details.schedules.is_some()),
        ("Parameters", details.parameters.is_some()),
        ("EventSource", details.event_source.is_some()),
        ("Actions", details.actions.is_some()),
    ]
    .into_iter()
    .filter(|(_, stated)| *stated)
    .map(|(name, _)| format!("{POLICY_DETAILS_PREFIX}{name}"))
```
and the schedule refusals, state.rs:2141-2146:
```
fn schedule_path(position: usize) -> String {
    collection_element(
        &format!("{POLICY_DETAILS_PREFIX}{SCHEDULES_MEMBER}"),
        &element_key(position),
    )
}
```
used at state.rs:2386-2392 to name `format!("{path}.CreateRule")` + `Interval` / `IntervalUnit`.

SIDE B — the family that BREAKS it, src/state/configuration_members.rs:86-96:
```
    pub(super) fn refused(&self, table: &[RestrictedMember], stated: &[&str]) -> Vec<String> {
        table
            .iter()
            .filter(|member| {
                self.judged(table, member, stated)
                    && (member.stated)(self)
                    && !member.admits(stated)
            })
            .map(|member| member.name.to_string())
            .collect()
    }
```
rendered verbatim into the message, configuration_members.rs:141-151:
```
pub(super) fn parameters_invalid_for(
    deciding_member: &str,
    stated: &[&str],
    parameters: &[String],
) -> InvalidRequestException {
    invalid_request(format!(
        "The following parameter(s) are invalid for {deciding_member} {{{}}}: {}",
        stated.join(", "),
        parameters.join(", ")
    ))
}
```
The names fed to it are bare — src/state/policy_type.rs:149-252 declares `name: RESOURCE_TYPES_MEMBER` (line 151), `name: "ResourceLocations"` (157), `name: "TargetTags"` (163), `name: SCHEDULES_MEMBER` (169), `name: "Location"` (175), `name: "Scripts"` (181), `name: "FastRestoreRule"` (187), `name: "Target"` (193), `name: "ShareRules"` (199), `name: "DeprecateRule"` (205), `name: "ArchiveRule"` (211), `name: PARAMETERS_MEMBER` (217), `name: "ExcludeBootVolume"` (223), `name: "NoReboot"` (229), `name: "ExcludeDataVolumeTags"` (235), `name: "EventSource"` (241), `name: "Actions"` (247); and src/state/target_resource_type.rs:132-181 declares `name: "VariableTags"` (134), `name: "Scripts"` (142), `name: "ArchiveRule"` (146), `name: "ExcludeBootVolume"` (152), `name: "ExcludeDataVolumeTags"` (158), `name: "ExcludeBootVolumes"` (164), `name: "ExcludeVolumeTypes"` (170), `name: "ExcludeTags"` (176).

The ambiguity of a bare name, admitted in the crate — src/state/policy_type.rs:72-75:
```
//! * `Schedule$DeprecateRule` and `CrossRegionCopyRule$DeprecateRule` — both
//!   "[Custom AMI policies only] The AMI deprecation rule", one for the schedule
//!   and one "for cross-Region AMI copies created by the rule". They are one
//!   member name to correct, so one entry judges both;
```
and the predicate that matches either — src/state/configuration_members.rs:217-226:
```
pub(super) fn deprecate_rule_stated(configuration: &WrittenConfiguration<'_>) -> bool {
    configuration.schedules().any(|schedule| {
        schedule.deprecate_rule.is_some()
            || schedule
                .cross_region_copy_rules
                .iter()
                .flatten()
                .any(|copy_rule| copy_rule.deprecate_rule.is_some())
    })
}
```

Both refusal families run on the same create — src/ops/create_lifecycle_policy.rs:230-236 (`custom_policy_only_violation`, the qualified names) and src/ops/create_lifecycle_policy.rs:396-408:
```
        let configuration = crate::state::WrittenConfiguration {
            default_policy_resource_type: default_policy_kind.as_deref(),
            body_exclusions: input.exclusions.as_ref(),
            details: input.policy_details.as_ref(),
        };
        if let Some(refusal) = configuration
            .target_resource_type_violation()
            .or_else(|| configuration.policy_type_violation())
```
The update path answers the same names — src/ops/update_lifecycle_policy.rs:338-350.

Test coverage, and that nothing states a reason for the bare spelling: the convention is pinned by tests/all/refused_parameter_element_names.rs:6-21 ("in the parameter names an `InvalidRequestException` reports ... an element of a collection is named by SUBSCRIPTING the collection member it belongs to ... at every depth and whichever layer refused the request ... A member that is not an element of anything — the collection itself included — is named by the model's own member name alone") and line 64-66:
```
/// `PolicyDetails$Schedules`, the list a schedule is an element of. Spelled from
/// the model's member name, as a parameter name is.
const SCHEDULES: &str = "PolicyDetails.Schedules";
```
The admission-table wording is asserted at tests/all/policy_type_configuration_members.rs:229-234 and tests/all/policy_configuration_validation.rs:1224-1229, both of which build the expected message from a caller-supplied bare `members: &[&str]`; neither file's doc header gives any reason for the bare spelling — policy_configuration_validation.rs:40-54 describes the rule only as refusing "naming the target stated and the members refused". Those two expectation tables are what a fix must re-spell.

## Steps to Reproduce

1. Mount service-com-amazonaws-dlm-dlm-20180112 in the emulator and sign requests for dlm.
2. POST /policies with {"ExecutionRoleArn": "arn:aws:iam::<emulator account>:role/AWSDataLifecycleManagerDefaultRole", "Description": "naming A", "State": "ENABLED", "DefaultPolicy": "VOLUME", "PolicyDetails": {"PolicyLanguage": "SIMPLIFIED", "ResourceType": "VOLUME", "Schedules": [{"Name": "daily", "CreateRule": {"Interval": 24, "IntervalUnit": "HOURS"}, "RetainRule": {"Count": 4}}]}} — a default policy stating a custom-only member. Observe the 400 InvalidRequestException message naming the parameter as "PolicyDetails.Schedules" (custom_policy_only_parameters_in_policy_details).
3. POST /policies with the SAME member on an event-based custom policy: {"ExecutionRoleArn": ..., "Description": "naming B", "State": "ENABLED", "PolicyDetails": {"PolicyType": "EVENT_BASED_POLICY", "EventSource": {"Type": "MANAGED_CWE", "Parameters": {"EventType": "shareSnapshot", "SnapshotOwner": ["000000000000"], "DescriptionRegex": "^.*$"}}, "Actions": [{"Name": "copy", "CrossRegionCopy": [{"Target": "us-west-2", "EncryptionConfiguration": {"Encrypted": false}}]}], "Schedules": [{"Name": "daily", "CreateRule": {"Interval": 24, "IntervalUnit": "HOURS"}, "RetainRule": {"Count": 4}}]}}. Observe the 400 message naming the SAME model member as "Schedules" — one member, two spellings, one operation.
4. POST /policies with a VOLUME-targeting custom snapshot policy whose schedule's CreateRule carries Scripts: {..., "PolicyDetails": {"PolicyType": "EBS_SNAPSHOT_MANAGEMENT", "ResourceTypes": ["VOLUME"], "TargetTags": [{"Key": "backup", "Value": "daily"}], "Schedules": [{"Name": "daily", "CreateRule": {"Interval": 24, "IntervalUnit": "HOURS", "Scripts": [{"ExecutionHandler": "AWS_VSS_BACKUP"}]}, "RetainRule": {"Count": 4}}]}}. Observe the 400 message names the parameter "Scripts" with no schedule and no path, while a form refusal in the same schedule (e.g. omitting IntervalUnit) names "PolicyDetails.Schedules[1].CreateRule.IntervalUnit" and reports the schedule label.
5. POST /policies with an EBS_SNAPSHOT_MANAGEMENT policy whose schedule carries only a CrossRegionCopyRule DeprecateRule: "Schedules": [{"Name": "daily", "CreateRule": {"Interval": 24, "IntervalUnit": "HOURS"}, "RetainRule": {"Count": 4}, "CrossRegionCopyRules": [{"TargetRegion": "us-west-2", "Encrypted": false, "RetainRule": {"Interval": 3, "IntervalUnit": "DAYS"}, "DeprecateRule": {"Interval": 3, "IntervalUnit": "DAYS"}}]}]. Observe the 400 message names "DeprecateRule" with no indication that the refused occurrence is the copy rule's rather than the schedule's.
6. Expected in every case: the refused parameter spelled by the one convention the crate states for itself (`PolicyDetails.Schedules`, `PolicyDetails.Schedules[1].CreateRule.Scripts`, `PolicyDetails.Schedules[1].CrossRegionCopyRules[1].DeprecateRule`), so a caller needs one convention to find the field to correct.
